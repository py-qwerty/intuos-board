//! Superficie táctil de la Wacom Intuos PT S como "trackpad" del lienzo.
//!
//! Un hilo abre la interfaz táctil (interfaz USB 1) con hidapi, descodifica los
//! dedos y los manda a la interfaz. Si la tableta se desconecta, reintenta.
//!
//! Formato verificado con capturas propias de 1 a 5 dedos (ver docs/protocolo.md):
//!   byte 0 = report id 0x02, byte 1 & 0x07 = nº de mensajes de 8 bytes
//!   cada mensaje: [id][estado][x_hi][y_hi][x_lo<<4 | y_lo][…]
//!     id 2..=17 → dedo (slot = id-2), estado & 0x80 → tocando
//!     id 0x81   → máscara de dedos apoyados (bit n = slot n); 0 = ninguno

use eframe::egui;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use crate::gestures::{Dir, TouchEvent};
use crate::tablet::{self, Diag, Role};

/// Rango de las coordenadas táctiles (12 bits en ambos ejes).
const TOUCH_MAX: f32 = 4096.0;
/// X e Y usan el mismo rango, pero la superficie es 1,6 veces más ancha que
/// alta: un paso en Y es físicamente más corto. Se corrige en los gestos.
const TOUCH_ASPECT: f32 = 15200.0 / 9500.0;

pub const STATUS_SEARCHING: u8 = 0;
pub const STATUS_CONNECTED: u8 = 1;
pub const STATUS_RECEIVING: u8 = 2;

/// Un dedo: posición normalizada 0..1 y tamaño del contacto (unidades de la tableta).
#[derive(Clone, Copy, Debug, Default)]
pub struct Contact {
    pub x: f32,
    pub y: f32,
    pub w: u8,
    pub h: u8,
}

/// Lado en el que se apoya la mano al dibujar.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, serde::Serialize, serde::Deserialize)]
pub enum PalmSide {
    #[default]
    Right,
    Left,
    Off,
}

/// Cómo distinguir la palma de un dedo (medido en capturas reales: un dedo
/// mide 4×4 o 5×5; la palma 7×9, 5×8, 9×7…; el canto de la mano y la muñeca
/// aparecen pegados al borde inferior y al del lado de la mano).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct PalmFilter {
    pub side: PalmSide,
    /// Ancho de la franja de borde (fracción de la tableta).
    pub margin: f32,
    /// ancho + alto a partir del cual el contacto es una palma.
    pub size: u8,
}

impl Default for PalmFilter {
    fn default() -> Self {
        Self { side: PalmSide::Right, margin: 0.08, size: 12 }
    }
}

impl PalmFilter {
    fn is_big(&self, c: &Contact) -> bool {
        c.w as u16 + c.h as u16 >= self.size as u16 || c.w >= 7 || c.h >= 8
    }
    /// ¿Empieza en la zona donde se apoya la mano?
    fn in_rest_zone(&self, c: &Contact) -> bool {
        let m = self.margin;
        match self.side {
            PalmSide::Off => false,
            PalmSide::Right => c.y > 1.0 - m || c.x > 1.0 - m,
            PalmSide::Left => c.y > 1.0 - m || c.x < m,
        }
    }
}

pub struct TouchFrame {
    pub contacts: BTreeMap<u8, Contact>,
    pub raw: Vec<u8>,
    pub t: Instant,
}

/// Un toque largo de varios dedos se considera ya un movimiento.
const TAP_MAX_SECS: f32 = 0.35;
/// Cuánto puede moverse un dedo (fracción de la tableta) en un toque.
const TAP_MAX_MOVE: f32 = 0.03;
/// Un dedo cuenta como activo si ha recorrido al menos esta fracción de lo que
/// recorre el que más se mueve (la yema que descansa apenas se mueve).
const ACTIVE_RATIO: f32 = 0.4;

/// Cómo se ha clasificado un contacto (para el modo debug).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// Dedo que manda en el gesto.
    Active,
    /// Dedo que apenas se mueve (yema de la mano apoyada): se ignora.
    Resting,
    /// Palma, canto de la mano o muñeca: se ignora.
    Palm,
}

#[derive(Clone, Copy, Debug)]
pub struct DebugContact {
    pub slot: u8,
    pub c: Contact,
    pub kind: Kind,
    /// Recorrido desde que se apoyó (fracción de la tableta).
    pub path: f32,
}

/// Historia de un contacto desde que se apoya.
struct Track {
    t0: Instant,
    start: Contact,
    /// Recorrido total (fracción de la tableta).
    path: f32,
    moved: bool,
    /// Ha estado cerca de una palma: es la mano apoyada, no cuenta para toques.
    near_palm: bool,
}

/// Un contacto a menos de esto de una palma se considera parte de la mano.
const NEAR_PALM: f32 = 0.18;

/// Lo que va pasando mientras hay algún dedo apoyado.
#[derive(Default)]
struct Session {
    /// None = aún no se sabe; Some(true) = gesto de 3-4 dedos; Some(false) = mover/zoom.
    multi: Option<bool>,
    swipe_acc: egui::Vec2,
    spread0: Option<f32>,
    pinched: bool,
    /// Con «mover y zoom por separado»: qué hace este gesto de dos o más dedos
    /// (se decide al principio y no cambia hasta levantar los dedos).
    lock: Option<Lock>,
    /// Mientras no se ha decidido: dedos que se están midiendo, recorrido del
    /// centro y cambio de separación acumulados desde que se apoyaron.
    lock_keys: Vec<u8>,
    lock_pan: egui::Vec2,
    lock_log_zoom: f32,
}

/// Lo que hace un gesto de dos dedos cuando mover y zoom van por separado.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Lock {
    Pan,
    Zoom,
}

/// Recorrido del centro de los dedos (fracción del ancho de la tableta, unos
/// 3 mm) a partir del cual el gesto se decide como «mover».
const LOCK_PAN: f32 = 0.02;
/// Cambio de separación entre los dedos (un 8 %, en logaritmo) a partir del
/// cual el gesto se decide como «zoom».
const LOCK_ZOOM: f32 = 0.08;

/// Cuánto manda el lápiz sobre el táctil en este momento (rechazo de palma).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum PenGuard {
    /// El lápiz no está cerca: el táctil funciona normal.
    #[default]
    Off,
    /// El lápiz está cerca de la tableta, sin tocar (por ejemplo, la mano que
    /// lo sostiene mientras la otra mueve el lienzo). Mueven el lienzo los
    /// dedos que se apoyan de nuevo, si son dos o más. Lo apoyado mientras se
    /// escribía (la palma) no cuenta, y un solo contacto (un nudillo)
    /// tampoco.
    Hover,
    /// La punta está apoyada (o se acaba de levantar): no se mueve nada, y
    /// lo que esté tocando ahora queda descartado hasta que se levante.
    Writing,
}

/// Lo que la interfaz debe hacer con el lienzo.
#[derive(Default)]
pub struct Gesture {
    /// Desplazamiento en píxeles de pantalla.
    pub pan: egui::Vec2,
    /// Multiplicador de zoom (1 = sin cambio).
    pub zoom: f32,
    /// Centro del pellizco, normalizado 0..1 sobre la tableta.
    pub zoom_center: Option<(f32, f32)>,
    /// Centro de los dedos que mueven o hacen zoom, normalizado 0..1.
    pub center: Option<(f32, f32)>,
    /// Gestos terminados en este frame (toques, deslizar, pellizcos).
    pub events: Vec<TouchEvent>,
    /// Con `one_finger_mouse`: cuánto mover la flecha del sistema, en la misma
    /// escala que `pan` (puntos de pantalla), sin aceleración todavía.
    pub cursor: egui::Vec2,
    /// Con `one_finger_mouse`: un toque con un dedo (clic).
    pub click: bool,
}

pub struct TouchPad {
    rx: Receiver<TouchFrame>,
    status: Arc<AtomicU8>,
    /// Qué encontró el hilo al buscar la tableta y si algo falló.
    diag: Arc<Diag>,
    prev: BTreeMap<u8, Contact>,
    session: Session,
    tracks: BTreeMap<u8, Track>,
    tap_slots: std::collections::BTreeSet<u8>,
    tap_broken: bool,
    /// Hay alguna acción configurada para deslizar/pellizcar/arrastrar con 3-4 dedos.
    pub multi_enabled: bool,
    /// Contactos marcados como palma (hasta que se levantan).
    palms: std::collections::BTreeSet<u8>,
    /// Contactos que ya estaban apoyados mientras la punta del lápiz tocaba
    /// (la mano que escribe): no cuentan hasta que se levantan.
    from_writing: std::collections::BTreeSet<u8>,
    /// Paquetes seguidos en que cada contacto ha medido "grande".
    big_streak: BTreeMap<u8, u8>,
    pub palm: PalmFilter,
    /// Palmas apoyadas ahora mismo (para mostrarlo).
    pub palm_count: usize,
    /// Dedos activos en el último paquete.
    last_active: Vec<u8>,
    /// Todos los contactos del último paquete, ya clasificados (modo debug).
    pub debug: Vec<DebugContact>,
    /// Paquetes que no son de dedos ni la máscara 0x81 (botones de la tableta…).
    pub unknown: std::collections::VecDeque<(Instant, Vec<u8>)>,
    /// Paquetes recibidos.
    pub packets: u64,
    /// Último byte de botones de la tableta (mensaje id 0x80; bit n = botón n).
    pub buttons: u8,
    /// Modo actual: "mover/zoom", "gesto 3-4 dedos" o "—".
    pub mode: &'static str,
    /// Paso de deslizar (fracción de la tableta).
    pub swipe_step: f32,
    pub last_raw: Vec<u8>,
    /// Con el detector de botones abierto: paquetes que no son solo dedos
    /// (botones o desconocidos), con su hora, para analizarlos.
    pub capture: Option<Vec<(Instant, Vec<u8>)>>,
    pub fingers: usize,
    /// Píxeles de pantalla por recorrido completo de la tableta.
    pub sensitivity: f32,
    /// Mover y zoom por separado: cada gesto de dos dedos hace una cosa u
    /// otra (si no, las dos a la vez, como antes).
    pub separate_pan_zoom: bool,
    /// Un dedo mueve la flecha del sistema (como un touchpad) en vez del
    /// lienzo, y un toque con un dedo es un clic. Dos dedos o más, igual que
    /// siempre.
    pub one_finger_mouse: bool,
    /// «Un dedo = ratón»: si el dedo de esta sesión ya mueve la flecha.
    cursor_state: CursorState,
    /// Lo que se ha movido el dedo mientras se esperaba a ver si llega otro.
    cursor_pending: egui::Vec2,
}

/// Al apoyar un dedo con «un dedo = ratón» no se sabe aún si es el primero de
/// un zoom o de un desplazamiento con dos dedos (casi nunca se apoyan a la
/// vez). Se espera un momento: si llega otro dedo, la flecha no se mueve en
/// todo el gesto; si no, el dedo pasa a mover la flecha con lo ya recorrido.
#[derive(Clone, Copy, PartialEq, Default)]
enum CursorState {
    #[default]
    Waiting,
    Armed,
    /// Hubo dos dedos o más: hasta levantarlos todos, la flecha no se mueve.
    Blocked,
}

/// Cuánto se espera a un segundo dedo (segundos)…
const CURSOR_WAIT_SECS: f32 = 0.13;
/// …salvo que el dedo ya se haya movido claramente (fracción de la tableta).
const CURSOR_WAIT_MOVE: f32 = 0.05;

impl TouchPad {
    pub fn start(ctx: egui::Context) -> Self {
        let (tx, rx) = mpsc::channel();
        let status = Arc::new(AtomicU8::new(STATUS_SEARCHING));
        let st = status.clone();
        let diag = Arc::new(Diag::default());
        let dg = diag.clone();
        thread::spawn(move || reader_loop(tx, st, dg, ctx));
        Self { rx, status, diag, prev: BTreeMap::new(), session: Session::default(), tracks: BTreeMap::new(), tap_slots: Default::default(), tap_broken: false, multi_enabled: false, palms: Default::default(), from_writing: Default::default(),
            big_streak: BTreeMap::new(), palm: PalmFilter::default(), palm_count: 0, last_active: Vec::new(), debug: Vec::new(), unknown: Default::default(), packets: 0, buttons: 0, mode: "—", swipe_step: 0.12, last_raw: Vec::new(), capture: None, fingers: 0, sensitivity: 2400.0, separate_pan_zoom: true, one_finger_mouse: false, cursor_state: CursorState::Waiting, cursor_pending: egui::Vec2::ZERO }
    }

    pub fn status(&self) -> u8 {
        self.status.load(Ordering::Relaxed)
    }

    /// Si la tableta está pero el táctil no se deja abrir, una frase corta.
    pub fn problem(&self) -> Option<String> {
        self.diag.problem()
    }

    /// Qué entradas HID se vieron y qué pasó con cada una (panel de debug).
    pub fn device_log(&self) -> Vec<String> {
        self.diag.log()
    }

    /// Procesa los paquetes pendientes y devuelve el gesto acumulado.
    ///
    /// Con la mano apoyada pueden quedar dedos "de más" (la yema de un dedo de
    /// la mano que descansa). Por eso el movimiento lo mandan los dedos que más
    /// se desplazan: 1 activo = mover, 2 activos = mover y zoom; los quietos se
    /// ignoran. Un toque cuenta solo los dedos que se apoyan y levantan rápido.
    /// Rechazo de palma: ver [`PenGuard`].
    pub fn poll(&mut self, guard: PenGuard) -> Gesture {
        let ignore = guard == PenGuard::Writing;
        let hover = guard == PenGuard::Hover;
        let mut g = Gesture { zoom: 1.0, ..Default::default() };
        while let Ok(frame) = self.rx.try_recv() {
            if !frame.raw.is_empty() {
                self.packets += 1;
                if let Some(b) = buttons_of(&frame.raw) {
                    self.buttons = b;
                }
                let unknown = is_unknown(&frame.raw);
                if unknown {
                    self.unknown.push_front((frame.t, frame.raw.clone()));
                    self.unknown.truncate(6);
                }
                if let Some(cap) = &mut self.capture {
                    if unknown || buttons_of(&frame.raw).is_some() {
                        cap.push((frame.t, frame.raw.clone()));
                    }
                }
                self.last_raw = frame.raw;
            }
            let all = frame.contacts;
            // Lo apoyado mientras se escribe queda fuera hasta que se levanta.
            self.from_writing.retain(|k| all.contains_key(k));
            if ignore {
                self.from_writing.extend(all.keys().copied());
            }
            let mut now = self.reject_palms(all.clone());
            now.retain(|k, _| !self.from_writing.contains(k));
            // Que `step` no los tome por dedos que se levantan (serían un toque).
            self.tracks.retain(|k, _| !self.from_writing.contains(k));
            self.fingers = now.len();
            self.last_active = now.keys().copied().collect();
            self.step(&now, &all, frame.t, ignore, hover, &mut g);
            self.mode = match self.session.multi {
                _ if now.is_empty() && ignore && !all.is_empty() => "ignorado (lápiz sobre el papel)",
                _ if now.is_empty() => "—",
                Some(true) => "gesto de 3-4 dedos",
                _ if ignore => "ignorado (lápiz sobre el papel)",
                _ if hover && now.len() < 2 => "lápiz cerca: hacen falta dos dedos",
                _ => "mover / zoom",
            };
            self.debug = all
                .iter()
                .map(|(k, c)| DebugContact {
                    slot: *k,
                    c: *c,
                    kind: if self.palms.contains(k) || self.from_writing.contains(k) {
                        Kind::Palm
                    } else if self.last_active.contains(k) {
                        Kind::Active
                    } else {
                        Kind::Resting
                    },
                    path: self.tracks.get(k).map_or(0.0, |t| t.path),
                })
                .collect();
            self.prev = now;
        }
        g
    }

    fn step(&mut self, now: &BTreeMap<u8, Contact>, all: &BTreeMap<u8, Contact>, t: Instant, ignore: bool, hover: bool, g: &mut Gesture) {
        let age = |tr: &Track| t.duration_since(tr.t0).as_secs_f32();
        // Dedos levantados: ¿formaban parte de un toque?
        let lifted: Vec<u8> = self.tracks.keys().filter(|k| !now.contains_key(k)).copied().collect();
        for k in lifted {
            let tr = self.tracks.remove(&k).unwrap();
            if self.palms.contains(&k) {
                // No se ha levantado: ha pasado a ser palma.
                self.tap_broken = true;
            } else if age(&tr) < TAP_MAX_SECS && !tr.near_palm {
                if tr.moved {
                    self.tap_broken = true;
                } else {
                    // Por dedo distinto: si la tableta pierde y recupera el
                    // mismo dedo un instante, no cuenta dos veces.
                    self.tap_slots.insert(k);
                }
            }
        }
        let palms: Vec<Contact> = self.palms.iter().filter_map(|k| all.get(k)).copied().collect();
        // Dedos nuevos y recorrido de los que siguen.
        for (k, c) in now {
            match self.tracks.get_mut(k) {
                None => {
                    self.tracks.insert(*k, Track { t0: t, start: *c, path: 0.0, moved: false, near_palm: false });
                }
                Some(tr) => {
                    if let Some(p) = self.prev.get(k) {
                        tr.path += dist(*p, *c);
                    }
                    if dist(tr.start, *c) > TAP_MAX_MOVE {
                        tr.moved = true;
                    }
                }
            }
        }
        for (k, c) in now {
            if palms.iter().any(|p| dist(*p, *c) < NEAR_PALM) {
                if let Some(tr) = self.tracks.get_mut(k) {
                    tr.near_palm = true;
                }
            }
        }
        // Con el lápiz cerca, los toques (deshacer…) tampoco cuentan: podrían
        // ser la mano que escribe.
        if ignore || hover {
            self.tap_slots.clear();
            self.tap_broken = true;
        }
        // Toque: cuando ya no queda ningún dedo "joven" sin mover.
        let pending = self.tracks.values().any(|tr| age(tr) < TAP_MAX_SECS && !tr.moved);
        if !pending {
            if self.tap_slots.len() >= 2 && !self.tap_broken {
                g.events.push(TouchEvent::Tap(self.tap_slots.len()));
            } else if self.tap_slots.len() == 1 && !self.tap_broken && self.one_finger_mouse {
                g.click = true;
            }
            self.tap_slots.clear();
            self.tap_broken = false;
        }
        if now.is_empty() {
            self.session = Session::default();
            self.cursor_state = CursorState::Waiting;
            self.cursor_pending = egui::Vec2::ZERO;
            return;
        }
        if now.len() >= 2 && self.cursor_state != CursorState::Blocked {
            self.cursor_state = CursorState::Blocked;
            self.cursor_pending = egui::Vec2::ZERO;
            // El recorrido que llevaba el primer dedo (moviendo la flecha) no
            // cuenta para decidir qué dedos mueven el lienzo: si no, el dedo
            // recién apoyado parecería quieto y no habría zoom.
            if self.one_finger_mouse {
                for tr in self.tracks.values_mut() {
                    tr.path = 0.0;
                }
            }
        }
        if ignore {
            return;
        }

        // Dedos que siguen desde el paquete anterior, del que más se mueve al que menos.
        let mut common: Vec<(u8, f32)> = now.keys().filter(|k| self.prev.contains_key(k)).map(|k| (*k, self.tracks[k].path)).collect();
        if common.is_empty() {
            return;
        }
        common.sort_by(|a, b| b.1.total_cmp(&a.1));
        let maxp = common[0].1;
        // Con «un dedo = ratón», dos dedos apoyados siempre son un gesto de
        // dos dedos (pellizcar con un dedo quieto también hace zoom).
        let mouse_multi = self.one_finger_mouse && common.len() >= 2;
        let active: Vec<u8> = common
            .iter()
            .filter(|(_, p)| mouse_multi || maxp < 0.02 || *p >= ACTIVE_RATIO * maxp)
            .map(|(k, _)| *k)
            .collect();
        self.last_active = active.clone();
        // Con el lápiz cerca, un solo contacto no mueve el lienzo (puede ser un
        // nudillo de la mano que sostiene el lápiz); dos dedos o más, sí.
        if hover && active.len() < 2 {
            return;
        }
        if self.session.multi.is_none() && maxp > 0.04 {
            self.session.multi = Some(self.multi_enabled && active.len() >= 4);
        }

        if self.session.multi == Some(true) {
            self.multi_gesture(now, &active, g);
            return;
        }
        if self.session.multi.is_none() && self.multi_enabled && active.len() >= 4 {
            return; // aún no se sabe si es un gesto de 4 dedos: no mover todavía
        }
        let delta = |k: u8| {
            let (a, b) = (self.prev[&k], now[&k]);
            egui::vec2(b.x - a.x, (b.y - a.y) / TOUCH_ASPECT)
        };
        if (active.len() == 1 || common.len() == 1) && self.one_finger_mouse {
            let d = delta(common[0].0) * self.sensitivity;
            match self.cursor_state {
                CursorState::Armed => g.cursor += d,
                CursorState::Blocked => {}
                CursorState::Waiting => {
                    self.cursor_pending += d;
                    let tr = &self.tracks[&common[0].0];
                    if age(tr) >= CURSOR_WAIT_SECS || tr.path >= CURSOR_WAIT_MOVE {
                        self.cursor_state = CursorState::Armed;
                        g.cursor += std::mem::take(&mut self.cursor_pending);
                    }
                }
            }
        } else if active.len() == 1 || common.len() == 1 {
            g.pan += delta(common[0].0) * self.sensitivity;
            let c = now[&common[0].0];
            g.center = Some((c.x, c.y));
        } else {
            // 2, 3 o más dedos activos: el centro mueve el lienzo y la
            // separación media respecto al centro hace el zoom.
            let n = active.len() as f32;
            let pt = |c: &Contact| egui::vec2(c.x, c.y / TOUCH_ASPECT);
            let c0 = active.iter().fold(egui::Vec2::ZERO, |a, k| a + pt(&self.prev[k])) / n;
            let c1 = active.iter().fold(egui::Vec2::ZERO, |a, k| a + pt(&now[k])) / n;
            g.center = Some((c1.x, c1.y * TOUCH_ASPECT));
            let s0 = active.iter().map(|k| (pt(&self.prev[k]) - c0).length()).sum::<f32>() / n;
            let s1 = active.iter().map(|k| (pt(&now[k]) - c1).length()).sum::<f32>() / n;
            let ratio = if s0 > 0.01 && s1 > 0.01 { s1 / s0 } else { 1.0 };
            let zoom_center = Some((c1.x, c1.y * TOUCH_ASPECT));
            if !self.separate_pan_zoom {
                // Las dos cosas a la vez (ignorando microvariaciones).
                g.pan += (c1 - c0) * self.sensitivity;
                if (ratio - 1.0).abs() > 0.004 {
                    g.zoom *= ratio;
                    g.zoom_center = zoom_center;
                }
                return;
            }
            // Por separado: al principio del gesto se mira qué pasa antes, que
            // el centro de los dedos recorra ~3 mm (mover) o que su separación
            // cambie un 8 % (zoom). Hasta entonces no se mueve nada; luego, el
            // gesto hace solo eso hasta levantar los dedos.
            let s = &mut self.session;
            match s.lock {
                Some(Lock::Pan) => g.pan += (c1 - c0) * self.sensitivity,
                Some(Lock::Zoom) => {
                    if (ratio - 1.0).abs() > 0.002 {
                        g.zoom *= ratio;
                        g.zoom_center = zoom_center;
                    }
                }
                None => {
                    if s.lock_keys != active {
                        // Entra o sale un dedo: se vuelve a medir desde aquí.
                        s.lock_keys = active.clone();
                        s.lock_pan = egui::Vec2::ZERO;
                        s.lock_log_zoom = 0.0;
                        return;
                    }
                    s.lock_pan += c1 - c0;
                    s.lock_log_zoom += ratio.ln();
                    if s.lock_log_zoom.abs() > LOCK_ZOOM {
                        s.lock = Some(Lock::Zoom);
                        g.zoom *= s.lock_log_zoom.exp();
                        g.zoom_center = zoom_center;
                    } else if s.lock_pan.length() > LOCK_PAN {
                        s.lock = Some(Lock::Pan);
                        g.pan += s.lock_pan * self.sensitivity;
                    }
                }
            }
        }
    }

    /// Deslizar / pellizcar con 4 o más dedos activos.
    fn multi_gesture(&mut self, now: &BTreeMap<u8, Contact>, active: &[u8], g: &mut Gesture) {
        let n = active.len() as f32;
        let p = |c: &Contact| egui::vec2(c.x, c.y / TOUCH_ASPECT);
        let c0 = active.iter().fold(egui::Vec2::ZERO, |a, k| a + p(&self.prev[k])) / n;
        let c1 = active.iter().fold(egui::Vec2::ZERO, |a, k| a + p(&now[k])) / n;
        let d = c1 - c0;
        let fingers = active.len().min(4);
        let s = &mut self.session;
        if fingers >= 4 {
            let spread = active.iter().map(|k| (p(&now[k]) - c1).length()).sum::<f32>() / n;
            let s0 = *s.spread0.get_or_insert(spread);
            if !s.pinched && s0 > 0.01 {
                let r = spread / s0;
                if r < 0.65 || r > 1.5 {
                    s.pinched = true;
                    g.events.push(TouchEvent::Pinch(r < 1.0));
                }
            }
        }
        if s.pinched {
            return;
        }
        // Un evento por cada tramo recorrido.
        s.swipe_acc += d;
        let a = s.swipe_acc;
        if a.length() >= self.swipe_step.max(0.03) {
            let dir = if a.x.abs() >= a.y.abs() {
                if a.x < 0.0 { Dir::Left } else { Dir::Right }
            } else if a.y < 0.0 {
                Dir::Up
            } else {
                Dir::Down
            };
            g.events.push(TouchEvent::Swipe(fingers, dir));
            s.swipe_acc = egui::Vec2::ZERO;
        }
    }

    /// Quita las palmas. Un contacto es palma si al apoyarse cae en la franja
    /// del borde donde descansa la mano, o si mide "grande" en 2 paquetes
    /// seguidos (un dedo a veces da un 6×5 suelto; la palma, 7×9 sostenido).
    /// La decisión se mantiene hasta que ese contacto se levanta.
    fn reject_palms(&mut self, all: BTreeMap<u8, Contact>) -> BTreeMap<u8, Contact> {
        self.palms.retain(|k| all.contains_key(k));
        self.big_streak.retain(|k, _| all.contains_key(k));
        let mut fingers = BTreeMap::new();
        for (k, c) in all {
            let new = !self.prev.contains_key(&k) && !self.palms.contains(&k);
            let streak = self.big_streak.entry(k).or_insert(0);
            *streak = if self.palm.is_big(&c) { streak.saturating_add(1) } else { 0 };
            if (new && self.palm.in_rest_zone(&c)) || *streak >= 2 {
                self.palms.insert(k);
            }
            if !self.palms.contains(&k) {
                fingers.insert(k, c);
            }
        }
        self.palm_count = self.palms.len();
        fingers
    }

}

/// Botones de la tableta: mensaje con id 0x80, el byte siguiente es la máscara
/// (formato de linuxwacom; se ve `02 01 80 00` en reposo).
pub fn buttons_of(data: &[u8]) -> Option<u8> {
    if data.first() != Some(&0x02) {
        return None;
    }
    let count = (data.get(1).copied().unwrap_or(0) & 0x07) as usize;
    (0..count).find_map(|i| {
        let o = 2 + 8 * i;
        (data.get(o) == Some(&0x80)).then(|| data.get(o + 1).copied().unwrap_or(0))
    })
}

/// ¿Paquete con algo que no sea un dedo ni la máscara 0x81? (p. ej. botones)
fn is_unknown(data: &[u8]) -> bool {
    if data.first() != Some(&0x02) {
        return true;
    }
    let count = (data.get(1).copied().unwrap_or(0) & 0x07) as usize;
    (0..count).any(|i| {
        let o = 2 + 8 * i;
        data.get(o).is_some_and(|&id| !(2..=17).contains(&id) && id != 0x81 && id != 0x80)
    })
}

/// Distancia física (corrigiendo que Y es más corto que X).
fn dist(a: Contact, b: Contact) -> f32 {
    ((a.x - b.x).powi(2) + ((a.y - b.y) / TOUCH_ASPECT).powi(2)).sqrt()
}

fn reader_loop(tx: Sender<TouchFrame>, status: Arc<AtomicU8>, diag: Arc<Diag>, ctx: egui::Context) {
    loop {
        status.store(STATUS_SEARCHING, Ordering::Relaxed);
        // Qué entrada HID es el táctil depende del sistema: lo decide `tablet.rs`.
        // Sin foco no se toca la tableta (la usa el controlador).
        tablet::wait_for_focus();
        if let Some(mut port) = tablet::open(Role::Touch, &diag) {
            status.store(STATUS_CONNECTED, Ordering::Relaxed);
            ctx.request_repaint();
            let mut contacts: BTreeMap<u8, Contact> = BTreeMap::new();
            let mut buf = [0u8; 64];
            let mut last_data = Instant::now();
            loop {
                if !tablet::has_focus() {
                    // Se ha ido el foco: se levantan los dedos y se suelta la tableta.
                    if !contacts.is_empty() {
                        let _ = tx.send(TouchFrame { contacts: BTreeMap::new(), raw: Vec::new(), t: Instant::now() });
                    }
                    break;
                }
                // Lecturas cortas para notar enseguida si se va el foco.
                match port.read(&mut buf, 100, |d| d.first() == Some(&0x02)) {
                    Ok(0) => {
                        // Sin datos en 500 ms: si hubo dedos, se han levantado.
                        if !contacts.is_empty() && last_data.elapsed() >= Duration::from_millis(500) {
                            contacts.clear();
                            let _ = tx.send(TouchFrame { contacts: contacts.clone(), raw: Vec::new(), t: Instant::now() });
                        }
                    }
                    Ok(n) => {
                        last_data = Instant::now();
                        let data = &buf[..n];
                        parse(data, &mut contacts);
                        status.store(STATUS_RECEIVING, Ordering::Relaxed);
                        if tx.send(TouchFrame { contacts: contacts.clone(), raw: data.to_vec(), t: Instant::now() }).is_err() {
                            return;
                        }
                        ctx.request_repaint();
                    }
                    Err(_) => break, // desconectada
                }
            }
        }
        ctx.request_repaint();
        if tablet::has_focus() {
            thread::sleep(tablet::RETRY);
        }
    }
}

fn parse(data: &[u8], contacts: &mut BTreeMap<u8, Contact>) {
    if data.len() < 2 || data[0] != 0x02 {
        return;
    }
    let count = (data[1] & 0x07) as usize;
    for i in 0..count {
        let o = 2 + 8 * i;
        if o + 5 > data.len() {
            break;
        }
        let id = data[o];
        if id == 0x81 {
            // Máscara de dedos apoyados: quita los que ya no están (más fiable
            // que esperar al mensaje de "levantado").
            let mask = u32::from_le_bytes([data[o + 1], data[o + 2], data[o + 3], 0]);
            contacts.retain(|slot, _| mask & (1 << *slot) != 0);
            continue;
        }
        if !(2..=17).contains(&id) {
            continue;
        }
        let slot = id - 2;
        if data[o + 1] & 0x80 != 0 {
            let x = ((data[o + 2] as u16) << 4) | (data[o + 4] >> 4) as u16;
            let y = ((data[o + 3] as u16) << 4) | (data[o + 4] & 0x0f) as u16;
            let (w, h) = (data.get(o + 5).copied().unwrap_or(0), data.get(o + 6).copied().unwrap_or(0));
            contacts.insert(slot, Contact { x: x as f32 / TOUCH_MAX, y: y as f32 / TOUCH_MAX, w, h });
        } else {
            contacts.remove(&slot);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        let mut v: Vec<u8> = s.split_whitespace().map(|b| u8::from_str_radix(b, 16).unwrap()).collect();
        v.resize(64, 0);
        v
    }

    #[test]
    fn real_capture_three_fingers_and_mask() {
        let mut c = BTreeMap::new();
        // Paquete real con 3 dedos (ids 2, 3, 4).
        parse(&hex("02 03 02 90 af 19 02 04 04 00 03 90 6b 38 ed 05 04 00 04 90 5f e9 96 04 04 00"), &mut c);
        assert_eq!(c.len(), 3);
        assert!((c[&0].x * TOUCH_MAX - 0xaf0 as f32).abs() < 0.5 && (c[&0].y * TOUCH_MAX - 0x192 as f32).abs() < 0.5);
        // Dedo 4 (slot 2) levantado: estado 0x20.
        parse(&hex("02 01 04 20 5f e9 96 04 04 00"), &mut c);
        assert_eq!(c.len(), 2);
        // Máscara 0x81 = 0b01: solo queda el slot 0.
        parse(&hex("02 01 81 01 00 00 00 00 00 00"), &mut c);
        assert_eq!(c.keys().copied().collect::<Vec<_>>(), vec![0]);
        parse(&hex("02 01 81 00 00 00 00 00 00 00"), &mut c);
        assert!(c.is_empty());
    }

    fn pad() -> (TouchPad, Sender<TouchFrame>) {
        let (tx, rx) = mpsc::channel();
        let p = TouchPad {
            rx,
            status: Arc::new(AtomicU8::new(STATUS_CONNECTED)),
            diag: Default::default(),
            prev: BTreeMap::new(),
            session: Session::default(),
            tracks: BTreeMap::new(),
            tap_slots: Default::default(),
            tap_broken: false,
            multi_enabled: true,
            palms: Default::default(),
            from_writing: Default::default(),
            big_streak: BTreeMap::new(),
            palm: PalmFilter { side: PalmSide::Off, ..Default::default() },
            palm_count: 0,
            last_active: Vec::new(),
            debug: Vec::new(),
            unknown: Default::default(),
            packets: 0,
            buttons: 0,
            mode: "—",
            swipe_step: 0.12,
            last_raw: Vec::new(), capture: None,
            fingers: 0,
            sensitivity: 2400.0,
            separate_pan_zoom: true,
            one_finger_mouse: false,
            cursor_state: CursorState::Waiting,
            cursor_pending: egui::Vec2::ZERO,
        };
        (p, tx)
    }

    fn frame(pts: &[(f32, f32)], t: Instant) -> TouchFrame {
        let contacts = pts.iter().enumerate().map(|(i, &(x, y))| (i as u8, Contact { x, y, w: 4, h: 4 })).collect();
        TouchFrame { contacts, raw: Vec::new(), t }
    }

    /// Deslizar con dos dedos (slots 0 y 1), 20 paquetes, sin zoom.
    fn slide(tx: &Sender<TouchFrame>, t: Instant, from: u64) {
        for i in 0..=20 {
            let x = 0.3 + i as f32 * 0.015;
            tx.send(frame(&[(x, 0.45), (x + 0.02, 0.55)], t + Duration::from_millis((from + i) * 8))).unwrap();
        }
    }

    /// Escribir rápido y deslizar con dos dedos mientras la mano aún sostiene
    /// el lápiz cerca de la tableta: el lienzo se mueve a la primera.
    #[test]
    fn two_fingers_pan_while_pen_hovers() {
        let (mut p, tx) = pad();
        slide(&tx, Instant::now(), 0);
        let g = p.poll(PenGuard::Hover);
        assert!(g.pan.x > 300.0, "se mueve: {:?}", g.pan);
    }

    /// Con «un dedo = ratón», un dedo mueve la flecha y no el lienzo; dos
    /// dedos siguen moviendo el lienzo.
    #[test]
    fn one_finger_mouse_moves_cursor_not_canvas() {
        let (mut p, tx) = pad();
        p.one_finger_mouse = true;
        let t = Instant::now();
        for i in 0..=20 {
            tx.send(frame(&[(0.3 + i as f32 * 0.015, 0.5)], t + Duration::from_millis(i * 8))).unwrap();
        }
        let g = p.poll(PenGuard::Off);
        assert_eq!(g.pan, egui::Vec2::ZERO);
        assert!(g.cursor.x > 300.0, "mueve la flecha: {:?}", g.cursor);
        tx.send(frame(&[], t + Duration::from_millis(400))).unwrap();
        p.poll(PenGuard::Off);
        slide(&tx, t + Duration::from_millis(500), 0);
        let g = p.poll(PenGuard::Off);
        assert!(g.pan.x > 300.0 && g.cursor == egui::Vec2::ZERO, "dos dedos: lienzo {:?} flecha {:?}", g.pan, g.cursor);
    }

    /// Con «un dedo = ratón», el primer dedo de un zoom (el segundo llega un
    /// poco después) no mueve la flecha, ni antes ni después de llegar el otro.
    #[test]
    fn first_finger_of_a_pinch_does_not_move_cursor() {
        let (mut p, tx) = pad();
        p.one_finger_mouse = true;
        let t = Instant::now();
        let mut total = egui::Vec2::ZERO;
        for i in 0..=8 {
            tx.send(frame(&[(0.5 + i as f32 * 0.003, 0.5)], t + Duration::from_millis(i * 10))).unwrap();
            total += p.poll(PenGuard::Off).cursor;
        }
        for i in 0..=20 {
            let k = i as f32 * 0.01;
            tx.send(frame(&[(0.524 - k, 0.5), (0.6 + k, 0.5)], t + Duration::from_millis(90 + i * 8))).unwrap();
            total += p.poll(PenGuard::Off).cursor;
        }
        // Se levanta un dedo y el otro sigue: tampoco.
        for i in 0..=10 {
            tx.send(frame(&[(0.3 + i as f32 * 0.02, 0.5)], t + Duration::from_millis(300 + i * 8))).unwrap();
            total += p.poll(PenGuard::Off).cursor;
        }
        assert_eq!(total, egui::Vec2::ZERO);
    }

    /// Con «un dedo = ratón»: un dedo mueve la flecha un buen rato, llega el
    /// segundo mucho después y se separan: es zoom.
    #[test]
    fn late_second_finger_pinches() {
        let (mut p, tx) = pad();
        p.one_finger_mouse = true;
        let t = Instant::now();
        for i in 0..=40 {
            tx.send(frame(&[(0.2 + i as f32 * 0.01, 0.5)], t + Duration::from_millis(i * 10))).unwrap();
        }
        assert!(p.poll(PenGuard::Off).cursor.x > 0.0);
        let mut zoom = 1.0;
        for i in 0..=20 {
            let k = i as f32 * 0.008;
            tx.send(frame(&[(0.6 - k, 0.5), (0.7 + k, 0.5)], t + Duration::from_millis(1500 + i * 8))).unwrap();
            let g = p.poll(PenGuard::Off);
            zoom *= g.zoom;
            assert_eq!(g.cursor, egui::Vec2::ZERO);
        }
        assert!(zoom > 1.2, "hace zoom: {zoom}");
    }

    /// Con «un dedo = ratón», tocar y levantar un dedo es un clic; sin la
    /// opción, no hace nada.
    #[test]
    fn one_finger_tap_clicks_only_in_mouse_mode() {
        for on in [true, false] {
            let (mut p, tx) = pad();
            p.one_finger_mouse = on;
            let t = Instant::now();
            tx.send(frame(&[(0.5, 0.5)], t)).unwrap();
            tx.send(frame(&[(0.5, 0.5)], t + Duration::from_millis(40))).unwrap();
            tx.send(frame(&[], t + Duration::from_millis(80))).unwrap();
            let g = p.poll(PenGuard::Off);
            assert_eq!(g.click, on);
            assert!(g.events.is_empty());
        }
    }

    /// Con el lápiz cerca, un solo contacto (un nudillo) no mueve el lienzo.
    #[test]
    fn one_contact_does_not_pan_while_pen_hovers() {
        let (mut p, tx) = pad();
        let t = Instant::now();
        for i in 0..=20 {
            tx.send(frame(&[(0.3 + i as f32 * 0.015, 0.5)], t + Duration::from_millis(i * 8))).unwrap();
        }
        assert_eq!(p.poll(PenGuard::Hover).pan, egui::Vec2::ZERO);
    }

    /// Lo apoyado mientras la punta toca (la palma) no mueve nada, ni al
    /// levantar el lápiz, hasta que se levanta. Los dedos nuevos sí.
    #[test]
    fn contacts_from_writing_stay_out_until_lifted() {
        let (mut p, tx) = pad();
        let t = Instant::now();
        // Escribiendo: dos contactos apoyados.
        tx.send(frame(&[(0.3, 0.45), (0.32, 0.55)], t)).unwrap();
        assert_eq!(p.poll(PenGuard::Writing).pan, egui::Vec2::ZERO);
        // Se levanta el lápiz y esos mismos contactos se deslizan: nada.
        slide(&tx, t, 1);
        let g = p.poll(PenGuard::Off);
        assert_eq!(g.pan, egui::Vec2::ZERO);
        assert!(g.events.is_empty(), "tampoco es un toque: {:?}", g.events);
        assert_eq!(p.fingers, 0);
        // Se levantan y vuelven a apoyarse: ya cuentan.
        tx.send(frame(&[], t + Duration::from_millis(400))).unwrap();
        p.poll(PenGuard::Off);
        slide(&tx, t + Duration::from_millis(500), 0);
        assert!(p.poll(PenGuard::Off).pan.x > 300.0);
    }

    /// Con la punta apoyada no se mueve nada, aunque sean dos dedos.
    #[test]
    fn nothing_moves_while_writing() {
        let (mut p, tx) = pad();
        slide(&tx, Instant::now(), 0);
        let g = p.poll(PenGuard::Writing);
        assert_eq!(g.pan, egui::Vec2::ZERO);
        assert_eq!(g.zoom, 1.0);
    }

    #[test]
    fn taps_by_finger_count() {
        for n in 2..=4 {
            let (mut p, tx) = pad();
            let t = Instant::now();
            let pts: Vec<(f32, f32)> = (0..n).map(|i| (0.3 + 0.1 * i as f32, 0.5)).collect();
            tx.send(frame(&pts, t)).unwrap();
            tx.send(frame(&[], t + Duration::from_millis(120))).unwrap();
            assert_eq!(p.poll(PenGuard::Off).events, vec![TouchEvent::Tap(n)]);
        }
    }

    #[test]
    fn slow_or_moving_or_palm_is_not_a_tap() {
        let (mut p, tx) = pad();
        let t = Instant::now();
        tx.send(frame(&[(0.3, 0.5), (0.5, 0.5)], t)).unwrap();
        tx.send(frame(&[], t + Duration::from_millis(800))).unwrap();
        assert!(p.poll(PenGuard::Off).events.is_empty());
        tx.send(frame(&[(0.3, 0.5), (0.5, 0.5)], t)).unwrap();
        tx.send(frame(&[], t + Duration::from_millis(100))).unwrap();
        assert!(p.poll(PenGuard::Writing).events.is_empty());
    }

    #[test]
    fn four_finger_swipe_repeats_and_does_not_pan() {
        let (mut p, tx) = pad();
        let t = Instant::now();
        for i in 0..=30 {
            let x = 0.7 - i as f32 * 0.01; // hacia la izquierda, 0,30 en total
            tx.send(frame(&[(x, 0.4), (x + 0.05, 0.5), (x + 0.1, 0.4), (x + 0.15, 0.45)], t + Duration::from_millis(i * 8))).unwrap();
        }
        let g = p.poll(PenGuard::Off);
        assert_eq!(g.pan, egui::Vec2::ZERO);
        assert_eq!(g.events, vec![TouchEvent::Swipe(4, Dir::Left), TouchEvent::Swipe(4, Dir::Left)]);
    }

    /// Deslizar con dos dedos que, sin querer, se abren un poco al moverse:
    /// con mover y zoom por separado, solo se mueve el lienzo.
    #[test]
    fn two_finger_slide_does_not_zoom() {
        let (mut p, tx) = pad();
        let t = Instant::now();
        for i in 0..=20 {
            let x = 0.3 + i as f32 * 0.015;
            let gap = 0.06 + i as f32 * 0.0015; // se separan un 50 % en todo el recorrido
            let pts = [(x, 0.5 - gap), (x + 0.02, 0.5 + gap)];
            tx.send(frame(&pts, t + Duration::from_millis(i * 8))).unwrap();
        }
        let g = p.poll(PenGuard::Off);
        assert_eq!(g.zoom, 1.0, "no hace zoom");
        assert!(g.pan.x > 300.0, "se mueve: {:?}", g.pan);
    }

    /// Pellizcar: solo zoom, el lienzo no se desplaza aunque el centro de
    /// los dedos se mueva un poco.
    #[test]
    fn pinch_does_not_pan() {
        let (mut p, tx) = pad();
        let t = Instant::now();
        for i in 0..=15 {
            let r = 0.05 + i as f32 * 0.01;
            let cx = 0.5 + i as f32 * 0.001; // el centro se desvía un poco
            let pts = [(cx - r, 0.5), (cx + r, 0.5)];
            tx.send(frame(&pts, t + Duration::from_millis(i * 8))).unwrap();
        }
        let g = p.poll(PenGuard::Off);
        assert!(g.zoom > 2.0, "zoom = {}", g.zoom);
        assert_eq!(g.pan, egui::Vec2::ZERO);
    }

    /// Sin la opción, como antes: mover y zoom a la vez.
    #[test]
    fn combined_mode_pans_and_zooms_together() {
        let (mut p, tx) = pad();
        p.separate_pan_zoom = false;
        let t = Instant::now();
        for i in 0..=15 {
            let r = 0.05 + i as f32 * 0.01;
            let cx = 0.3 + i as f32 * 0.004;
            tx.send(frame(&[(cx - r, 0.5), (cx + r, 0.5)], t + Duration::from_millis(i * 8))).unwrap();
        }
        let g = p.poll(PenGuard::Off);
        assert!(g.zoom > 2.0 && g.pan.x > 50.0, "{} {:?}", g.zoom, g.pan);
    }

    #[test]
    fn three_fingers_zoom_and_pan() {
        let (mut p, tx) = pad();
        let t = Instant::now();
        for i in 0..=15 {
            let r = 0.06 + i as f32 * 0.01; // tres dedos separándose
            let pts = [(0.5 - r, 0.5), (0.5 + r, 0.5), (0.5, 0.5 - r)];
            tx.send(frame(&pts, t + Duration::from_millis(i * 8))).unwrap();
        }
        let g = p.poll(PenGuard::Off);
        assert!(g.events.is_empty());
        assert!(g.zoom > 2.0, "zoom = {}", g.zoom);
    }

    #[test]
    fn four_finger_pinch_in() {
        let (mut p, tx) = pad();
        let t = Instant::now();
        for i in 0..=10 {
            let r = 0.2 - i as f32 * 0.012;
            let pts = [(0.5 - r, 0.5), (0.5 + r, 0.5), (0.5, 0.5 - r), (0.5, 0.5 + r)];
            tx.send(frame(&pts, t + Duration::from_millis(i * 8))).unwrap();
        }
        assert_eq!(p.poll(PenGuard::Off).events, vec![TouchEvent::Pinch(true)]);
    }

    #[test]
    fn resting_fingertip_does_not_break_zoom_or_taps() {
        // Caso real: yema de la mano apoyada (4×4) en x≈3400, y≈1000 mientras
        // otros dos dedos hacen zoom. Se mueve un poco, pero mucho menos.
        let (mut p, tx) = pad();
        p.multi_enabled = true;
        let t = Instant::now();
        let mut ms = 0u64;
        let send = |pts: &[(u8, f32, f32)], ms: u64| {
            let contacts = pts.iter().map(|&(k, x, y)| (k, Contact { x, y, w: 4, h: 4 })).collect();
            tx.send(TouchFrame { contacts, raw: Vec::new(), t: t + Duration::from_millis(ms) }).unwrap();
        };
        for i in 0..=15 {
            let r = 0.08 + i as f32 * 0.012;
            let rest = 0.83 + i as f32 * 0.002;
            send(&[(0, 0.35 - r, 0.5), (1, 0.35 + r, 0.45), (2, rest, 0.25)], ms);
            ms += 8;
        }
        let g = p.poll(PenGuard::Off);
        assert!(g.events.is_empty(), "{:?}", g.events);
        assert!(g.zoom > 1.8, "zoom = {}", g.zoom);
        // Levantar los dos dedos del zoom: la yema sigue; no es un toque.
        send(&[(2, 0.86, 0.25)], ms);
        ms += 300;
        // Toque rápido con 2 dedos mientras la yema sigue apoyada → Tap(2), no Tap(3).
        send(&[(2, 0.86, 0.25), (3, 0.3, 0.5), (4, 0.45, 0.5)], ms);
        send(&[(2, 0.86, 0.25)], ms + 120);
        send(&[(2, 0.86, 0.25)], ms + 500);
        assert_eq!(p.poll(PenGuard::Off).events, vec![TouchEvent::Tap(2)]);
    }

    #[test]
    fn finger_with_one_big_reading_is_not_palm() {
        let (mut p, tx) = pad();
        p.palm = PalmFilter::default();
        let t = Instant::now();
        for (i, (w, h)) in [(4, 4), (6, 5), (4, 4), (5, 6), (4, 4)].into_iter().enumerate() {
            let mut c = BTreeMap::new();
            c.insert(0, Contact { x: 0.3, y: 0.5, w, h });
            tx.send(TouchFrame { contacts: c, raw: Vec::new(), t: t + Duration::from_millis(i as u64 * 8) }).unwrap();
        }
        p.poll(PenGuard::Off);
        assert_eq!((p.fingers, p.palm_count), (1, 0));
    }

    #[test]
    fn one_finger_pan_with_resting_fingertip() {
        let (mut p, tx) = pad();
        let t = Instant::now();
        for i in 0..=10u64 {
            let mut c = BTreeMap::new();
            c.insert(0, Contact { x: 0.3 + i as f32 * 0.02, y: 0.5, w: 4, h: 4 });
            c.insert(1, Contact { x: 0.85, y: 0.25, w: 4, h: 4 });
            tx.send(TouchFrame { contacts: c, raw: Vec::new(), t: t + Duration::from_millis(i * 8) }).unwrap();
        }
        let g = p.poll(PenGuard::Off);
        assert!((g.pan.x - 0.2 * 2400.0).abs() < 1.0, "pan = {:?}", g.pan);
        assert_eq!(g.zoom, 1.0);
    }

    #[test]
    fn palm_is_ignored_and_zoom_still_works() {
        let (mut p, tx) = pad();
        p.palm = PalmFilter::default(); // mano derecha
        let t = Instant::now();
        // Paquetes reales: palma grande (7×9) + canto de la mano en la esquina (2×3).
        let palm = Contact { x: 3635.0 / 4096.0, y: 1300.0 / 4096.0, w: 7, h: 9 };
        let edge = Contact { x: 4090.0 / 4096.0, y: 4050.0 / 4096.0, w: 2, h: 3 };
        for i in 0..=10u64 {
            let r = 0.1 + i as f32 * 0.01; // dos dedos separándose: zoom
            let mut c = BTreeMap::new();
            c.insert(0, Contact { x: 0.4 - r, y: 0.5, w: 4, h: 4 });
            c.insert(1, Contact { x: 0.4 + r, y: 0.5, w: 5, h: 5 });
            c.insert(2, palm);
            c.insert(3, edge);
            tx.send(TouchFrame { contacts: c, raw: Vec::new(), t: t + Duration::from_millis(i * 8) }).unwrap();
        }
        let g = p.poll(PenGuard::Off);
        assert_eq!(p.fingers, 2);
        assert_eq!(p.palm_count, 2);
        assert!(g.zoom > 1.5, "zoom = {}", g.zoom);
    }

    #[test]
    fn two_fingers_then_lift_one() {
        let mut c = BTreeMap::new();
        let mut pkt = [0u8; 64];
        pkt[0] = 0x02;
        pkt[1] = 2;
        pkt[2..7].copy_from_slice(&[2, 0x80, 0x40, 0x20, 0x00]); // dedo 0: x=1024 y=512
        pkt[10..15].copy_from_slice(&[3, 0x80, 0x80, 0x80, 0x00]); // dedo 1: x=2048 y=2048
        parse(&pkt, &mut c);
        assert_eq!(c.len(), 2);
        assert!((c[&0].x - 0.25).abs() < 1e-3 && (c[&0].y - 0.125).abs() < 1e-3);
        pkt[1] = 1;
        pkt[2..7].copy_from_slice(&[2, 0x00, 0, 0, 0]);
        parse(&pkt, &mut c);
        assert_eq!(c.len(), 1);
    }
}

#[cfg(test)]
mod replay {
    use super::*;

    /// Reproduce una captura real: `CAPTURA=ruta cargo test -p pizarra replay -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn replay_capture() {
        let Ok(path) = std::env::var("CAPTURA") else { return };
        let (tx, rx) = mpsc::channel();
        let mut p = TouchPad {
            rx,
            status: Arc::new(AtomicU8::new(STATUS_CONNECTED)),
            diag: Default::default(),
            prev: BTreeMap::new(),
            session: Session::default(),
            tracks: BTreeMap::new(),
            tap_slots: Default::default(),
            tap_broken: false,
            multi_enabled: false,
            palms: Default::default(),
            from_writing: Default::default(),
            big_streak: BTreeMap::new(),
            palm: PalmFilter::default(),
            palm_count: 0,
            last_active: Vec::new(),
            debug: Vec::new(),
            unknown: Default::default(),
            packets: 0,
            buttons: 0,
            mode: "—",
            swipe_step: 0.12,
            last_raw: Vec::new(), capture: None,
            fingers: 0,
            sensitivity: 2400.0,
            // SEPARAR=0 reproduce el modo antiguo (mover y zoom a la vez).
            separate_pan_zoom: std::env::var("SEPARAR").map_or(true, |v| v != "0"),
            one_finger_mouse: false,
            cursor_state: CursorState::Waiting,
            cursor_pending: egui::Vec2::ZERO,
        };
        let t0 = Instant::now();
        let mut contacts = BTreeMap::new();
        let (mut zin, mut zout, mut pan, mut events) = (1.0f32, 1.0f32, 0.0f32, Vec::new());
        let (mut z_samples, mut max_f) = (0, Counter::default());
        let mut sess = 1.0f32;
        for line in std::fs::read_to_string(path).unwrap().lines() {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.get(1) != Some(&"if1") {
                continue;
            }
            let ms: u64 = f[0].parse().unwrap();
            let data: Vec<u8> = f[2..].iter().map(|b| u8::from_str_radix(b, 16).unwrap()).collect();
            parse(&data, &mut contacts);
            tx.send(TouchFrame { contacts: contacts.clone(), raw: Vec::new(), t: t0 + Duration::from_millis(ms) }).unwrap();
            let g = p.poll(PenGuard::Off);
            max_f.add(p.fingers);
            if g.zoom != 1.0 {
                z_samples += 1;
                if g.zoom > 1.0 { zout *= g.zoom } else { zin *= g.zoom }
            }
            pan += g.pan.length();
            if g.zoom != 1.0 { sess *= g.zoom; }
            if p.fingers == 0 && sess != 1.0 { println!("  gesto @{:>6} ms → zoom ×{sess:.2}", ms % 100_000); sess = 1.0; }
            events.extend(g.events.iter().map(|e| (ms, *e)));
        }
        println!("dedos (tras quitar palmas): {:?}", max_f.0);
        println!("zoom: {z_samples} paquetes, acumulado acercar ×{zout:.1}, alejar ×{:.1}; desplazamiento total {pan:.0} px", 1.0 / zin);
        println!("eventos: {events:?}");
    }

    #[derive(Default)]
    struct Counter(BTreeMap<usize, usize>);
    impl Counter {
        fn add(&mut self, k: usize) {
            *self.0.entry(k).or_default() += 1;
        }
    }
}
