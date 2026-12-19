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

const WACOM_VID: u16 = 0x056A;
const INTUOS_PT_S_PID: u16 = 0x0302;
const TOUCH_INTERFACE: i32 = 1;
/// Rango de las coordenadas táctiles (12 bits en ambos ejes).
const TOUCH_MAX: f32 = 4096.0;
/// X e Y usan el mismo rango, pero la superficie es 1,6 veces más ancha que
/// alta: un paso en Y es físicamente más corto. Se corrige en los gestos.
const TOUCH_ASPECT: f32 = 15200.0 / 9500.0;

pub const STATUS_SEARCHING: u8 = 0;
pub const STATUS_CONNECTED: u8 = 1;
pub const STATUS_RECEIVING: u8 = 2;

/// Un dedo: posición normalizada 0..1.
#[derive(Clone, Copy, Debug)]
pub struct Contact {
    pub x: f32,
    pub y: f32,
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

/// Lo que va pasando desde que se apoya el primer dedo hasta que se levanta el último.
struct Session {
    start: Instant,
    max_fingers: usize,
    starts: BTreeMap<u8, Contact>,
    moved: bool,
    invalid: bool,
    swipe_acc: egui::Vec2,
    swiped: bool,
    spread0: Option<f32>,
    pinched: bool,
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
    /// Gestos terminados en este frame (toques, deslizar, pellizcos).
    pub events: Vec<TouchEvent>,
    /// Arrastre con 3 dedos, en píxeles (para mover la selección).
    pub drag3: egui::Vec2,
}

pub struct TouchPad {
    rx: Receiver<TouchFrame>,
    status: Arc<AtomicU8>,
    prev: BTreeMap<u8, Contact>,
    session: Option<Session>,
    /// Paso de deslizar (fracción de la tableta).
    pub swipe_step: f32,
    pub last_raw: Vec<u8>,
    pub fingers: usize,
    /// Píxeles de pantalla por recorrido completo de la tableta.
    pub sensitivity: f32,
}

impl TouchPad {
    pub fn start(ctx: egui::Context) -> Self {
        let (tx, rx) = mpsc::channel();
        let status = Arc::new(AtomicU8::new(STATUS_SEARCHING));
        let st = status.clone();
        thread::spawn(move || reader_loop(tx, st, ctx));
        Self { rx, status, prev: BTreeMap::new(), session: None, swipe_step: 0.12, last_raw: Vec::new(), fingers: 0, sensitivity: 2400.0 }
    }

    pub fn status(&self) -> u8 {
        self.status.load(Ordering::Relaxed)
    }

    /// Procesa los paquetes pendientes y devuelve el gesto acumulado.
    /// 1 dedo: mover. 2 dedos: mover y pellizcar para el zoom.
    /// 3 o más: no mueven el lienzo; generan toques, deslizamientos y pellizcos.
    /// Con `ignore` (lápiz cerca) se descartan los dedos: rechazo de palma.
    pub fn poll(&mut self, ignore: bool) -> Gesture {
        let mut g = Gesture { zoom: 1.0, ..Default::default() };
        while let Ok(frame) = self.rx.try_recv() {
            if !frame.raw.is_empty() {
                self.last_raw = frame.raw;
            }
            let now = frame.contacts;
            self.fingers = now.len();
            self.track(&now, frame.t, ignore, &mut g);
            if ignore || self.session.as_ref().is_some_and(|s| s.max_fingers >= 3) {
                self.prev = now;
                continue;
            }
            let common: Vec<u8> = now.keys().filter(|k| self.prev.contains_key(k)).copied().take(2).collect();
            if now.len() == 1 && common.len() == 1 {
                let (a0, a1) = (self.prev[&common[0]], now[&common[0]]);
                g.pan += egui::vec2(a1.x - a0.x, (a1.y - a0.y) / TOUCH_ASPECT) * self.sensitivity;
            } else if now.len() >= 2 && common.len() == 2 {
                let (a0, b0) = (self.prev[&common[0]], self.prev[&common[1]]);
                let (a1, b1) = (now[&common[0]], now[&common[1]]);
                let c0 = ((a0.x + b0.x) / 2.0, (a0.y + b0.y) / 2.0);
                let c1 = ((a1.x + b1.x) / 2.0, (a1.y + b1.y) / 2.0);
                g.pan += egui::vec2(c1.0 - c0.0, (c1.1 - c0.1) / TOUCH_ASPECT) * self.sensitivity;
                let (d0, d1) = (dist(a0, b0), dist(a1, b1));
                if d0 > 0.02 && d1 > 0.02 {
                    let ratio = d1 / d0;
                    // Ignorar microvariaciones para que desplazar no haga zoom.
                    if (ratio - 1.0).abs() > 0.004 {
                        g.zoom *= ratio;
                        g.zoom_center = Some(c1);
                    }
                }
            }
            self.prev = now;
        }
        g
    }

    /// Reconocedor de gestos de varios dedos (toques, deslizar, pellizcar).
    fn track(&mut self, now: &BTreeMap<u8, Contact>, t: Instant, ignore: bool, g: &mut Gesture) {
        if now.is_empty() {
            if let Some(s) = self.session.take() {
                let quick = t.duration_since(s.start).as_secs_f32() < TAP_MAX_SECS;
                if !s.invalid && !s.moved && !s.swiped && !s.pinched && quick && s.max_fingers >= 2 {
                    g.events.push(TouchEvent::Tap(s.max_fingers));
                }
            }
            return;
        }
        let s = self.session.get_or_insert_with(|| Session {
            start: t,
            max_fingers: 0,
            starts: BTreeMap::new(),
            moved: false,
            invalid: false,
            swipe_acc: egui::Vec2::ZERO,
            swiped: false,
            spread0: None,
            pinched: false,
        });
        if ignore {
            s.invalid = true;
        }
        s.max_fingers = s.max_fingers.max(now.len());
        for (k, c) in now {
            let c0 = *s.starts.entry(*k).or_insert(*c);
            if dist(c0, *c) > TAP_MAX_MOVE {
                s.moved = true;
            }
        }
        if s.invalid || now.len() < 3 || s.max_fingers < 3 {
            return;
        }
        // Centro y separación de los dedos que siguen desde el paquete anterior.
        let common: Vec<(Contact, Contact)> = now.iter().filter_map(|(k, c)| self.prev.get(k).map(|p| (*p, *c))).collect();
        if common.len() < 3 {
            return;
        }
        let n = common.len() as f32;
        let c0 = common.iter().fold(egui::Vec2::ZERO, |a, (p, _)| a + egui::vec2(p.x, p.y / TOUCH_ASPECT)) / n;
        let c1 = common.iter().fold(egui::Vec2::ZERO, |a, (_, c)| a + egui::vec2(c.x, c.y / TOUCH_ASPECT)) / n;
        let d = c1 - c0;
        if now.len() == 3 {
            g.drag3 += d * self.sensitivity;
        }
        let fingers = now.len().min(4);
        // Pellizco (4+ dedos): separación media respecto al centro.
        if fingers >= 4 && !s.swiped {
            let spread = common.iter().map(|(_, c)| (egui::vec2(c.x, c.y / TOUCH_ASPECT) - c1).length()).sum::<f32>() / n;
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
        // Deslizar: un evento por cada tramo recorrido.
        s.swipe_acc += d;
        let step = self.swipe_step.max(0.03);
        let a = s.swipe_acc;
        if a.length() >= step {
            let dir = if a.x.abs() >= a.y.abs() {
                if a.x < 0.0 { Dir::Left } else { Dir::Right }
            } else if a.y < 0.0 {
                Dir::Up
            } else {
                Dir::Down
            };
            g.events.push(TouchEvent::Swipe(fingers, dir));
            s.swiped = true;
            s.swipe_acc = egui::Vec2::ZERO;
        }
    }
}

/// Distancia física (corrigiendo que Y es más corto que X).
fn dist(a: Contact, b: Contact) -> f32 {
    ((a.x - b.x).powi(2) + ((a.y - b.y) / TOUCH_ASPECT).powi(2)).sqrt()
}

fn reader_loop(tx: Sender<TouchFrame>, status: Arc<AtomicU8>, ctx: egui::Context) {
    loop {
        status.store(STATUS_SEARCHING, Ordering::Relaxed);
        if let Some(dev) = open_touch() {
            status.store(STATUS_CONNECTED, Ordering::Relaxed);
            ctx.request_repaint();
            let mut contacts: BTreeMap<u8, Contact> = BTreeMap::new();
            let mut buf = [0u8; 64];
            loop {
                match dev.read_timeout(&mut buf, 500) {
                    Ok(0) => {
                        // Sin datos en 500 ms: si hubo dedos, se han levantado.
                        if !contacts.is_empty() {
                            contacts.clear();
                            let _ = tx.send(TouchFrame { contacts: contacts.clone(), raw: Vec::new(), t: Instant::now() });
                        }
                    }
                    Ok(n) => {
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
        thread::sleep(Duration::from_secs(2));
    }
}

fn open_touch() -> Option<hidapi::HidDevice> {
    let api = hidapi::HidApi::new().ok()?;
    let info = api
        .device_list()
        .find(|d| d.vendor_id() == WACOM_VID && d.product_id() == INTUOS_PT_S_PID && d.interface_number() == TOUCH_INTERFACE)?
        .clone();
    info.open_device(&api).ok()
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
            contacts.insert(slot, Contact { x: x as f32 / TOUCH_MAX, y: y as f32 / TOUCH_MAX });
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
            prev: BTreeMap::new(),
            session: None,
            swipe_step: 0.12,
            last_raw: Vec::new(),
            fingers: 0,
            sensitivity: 2400.0,
        };
        (p, tx)
    }

    fn frame(pts: &[(f32, f32)], t: Instant) -> TouchFrame {
        let contacts = pts.iter().enumerate().map(|(i, &(x, y))| (i as u8, Contact { x, y })).collect();
        TouchFrame { contacts, raw: Vec::new(), t }
    }

    #[test]
    fn taps_by_finger_count() {
        for n in 2..=4 {
            let (mut p, tx) = pad();
            let t = Instant::now();
            let pts: Vec<(f32, f32)> = (0..n).map(|i| (0.3 + 0.1 * i as f32, 0.5)).collect();
            tx.send(frame(&pts, t)).unwrap();
            tx.send(frame(&[], t + Duration::from_millis(120))).unwrap();
            assert_eq!(p.poll(false).events, vec![TouchEvent::Tap(n)]);
        }
    }

    #[test]
    fn slow_or_moving_or_palm_is_not_a_tap() {
        let (mut p, tx) = pad();
        let t = Instant::now();
        tx.send(frame(&[(0.3, 0.5), (0.5, 0.5)], t)).unwrap();
        tx.send(frame(&[], t + Duration::from_millis(800))).unwrap();
        assert!(p.poll(false).events.is_empty());
        tx.send(frame(&[(0.3, 0.5), (0.5, 0.5)], t)).unwrap();
        tx.send(frame(&[], t + Duration::from_millis(100))).unwrap();
        assert!(p.poll(true).events.is_empty());
    }

    #[test]
    fn three_finger_swipe_repeats_and_does_not_pan() {
        let (mut p, tx) = pad();
        let t = Instant::now();
        for i in 0..=30 {
            let x = 0.8 - i as f32 * 0.01; // hacia la izquierda, 0,30 en total
            tx.send(frame(&[(x, 0.4), (x + 0.05, 0.5), (x + 0.1, 0.4)], t + Duration::from_millis(i * 8))).unwrap();
        }
        let g = p.poll(false);
        assert_eq!(g.pan, egui::Vec2::ZERO);
        assert_eq!(g.events, vec![TouchEvent::Swipe(3, Dir::Left), TouchEvent::Swipe(3, Dir::Left)]);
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
        assert_eq!(p.poll(false).events, vec![TouchEvent::Pinch(true)]);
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
