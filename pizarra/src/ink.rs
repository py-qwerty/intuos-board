//! Motor de tinta: convierte las muestras del lápiz en un trazo suave y
//! de grosor variable, y lo dibuja como una malla de triángulos.
//!
//! Tubería (pipeline):
//!
//! ```text
//! muestra (x, y, presión?, t)            ← pen_sample()
//!   → filtro 1€ (quita el temblor sin añadir retraso al ir rápido)
//!   → estabilizador de cuerda (opcional, "lazy brush")
//!   → presión real o simulada por velocidad → curva de presión → grosor
//!   → puntos guardados (mundo)
//!   → forma automática (opcional): si el trazo parece una recta, un círculo…
//!     se cambia por la figura limpia (ver `shapes.rs`)
//!   → Catmull-Rom centrípeta (curva suave entre puntos)
//!   → muestras con normal y semigrosor (Geometry, se guarda en caché)
//!   → malla con bordes suavizados de 1 px (emit, cada frame, muy barato)
//! ```
//!
//! Ver `docs/trazo-estado-del-arte.md` para las fuentes de cada técnica.

use crate::model::{Stroke, StrokePoint};
use eframe::egui::{Color32, Pos2, Rect, Vec2, epaint::Mesh, pos2, vec2};
use serde::{Deserialize, Serialize};
use std::f32::consts::{PI, TAU};
use std::path::PathBuf;

// ===================================================================== ajustes

/// Tipo de punta: cómo cambia el grosor con la presión y cómo acaba el trazo.
/// Los extremos son siempre redondos; lo que cambia es si se afilan.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Tip {
    /// Grosor constante, extremos redondos, nunca se afila (como un rotulador).
    Round,
    /// El grosor sigue la presión, pero el principio y el final no se afilan:
    /// acaban redondos con el grosor que llevabas.
    RoundPressure,
    /// Pluma: el grosor sigue la presión y el final se afila según
    /// «afinado al final».
    #[default]
    Pen,
    /// Pincel: mucha diferencia de grosor con la presión y final largo y fino.
    Brush,
}

impl Tip {
    pub const ALL: [Tip; 4] = [Tip::Round, Tip::RoundPressure, Tip::Pen, Tip::Brush];
    pub fn label(self) -> &'static str {
        match self {
            Tip::Round => "Redonda",
            Tip::RoundPressure => "Redonda con presión",
            Tip::Pen => "Pluma",
            Tip::Brush => "Pincel",
        }
    }
    pub fn help(self) -> &'static str {
        match self {
            Tip::Round => "Grosor siempre igual y extremos redondos, sin afilar (como un rotulador).",
            Tip::RoundPressure => "El grosor cambia con la presión, pero el trazo empieza y acaba redondo, sin afilar.",
            Tip::Pen => "El grosor cambia con la presión y el final se afila (ajustable en «afinado al final»).",
            Tip::Brush => "Mucha diferencia de grosor con la presión y final largo y fino.",
        }
    }
}

/// Qué hace un botón lateral del lápiz mientras se mantiene pulsado.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum PenAction {
    /// Nada: el lápiz dibuja como siempre.
    Nothing,
    /// Mover el lienzo acercando el lápiz (sin apoyar).
    Pan,
    /// Borrar con la punta.
    Eraser,
    /// Rodear con la punta lo que se quiere seleccionar (varias cosas).
    Lasso,
    /// Rodear con la punta la parte del dibujo que pasará a limpio la IA.
    Cleanup,
}

impl PenAction {
    pub const ALL: [PenAction; 5] = [PenAction::Lasso, PenAction::Eraser, PenAction::Pan, PenAction::Cleanup, PenAction::Nothing];

    pub fn label(self) -> &'static str {
        match self {
            PenAction::Nothing => "Nada",
            PenAction::Pan => "Mover el lienzo",
            PenAction::Eraser => "Goma",
            PenAction::Lasso => "Lazo: seleccionar",
            PenAction::Cleanup => "Lazo: pasar a limpio con IA",
        }
    }

    /// ¿Rodea con la punta (en vez de pintar o hacer clic)?
    pub fn is_lasso(self) -> bool {
        matches!(self, PenAction::Lasso | PenAction::Cleanup)
    }

    /// ¿La punta deja de hacer clic mientras el botón está pulsado?
    pub fn blocks_tip(self) -> bool {
        matches!(self, PenAction::Pan | PenAction::Lasso | PenAction::Cleanup)
    }
}

/// Ajustes del trazo, configurables desde el panel "Trazo".
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct InkSettings {
    /// 0 = sin suavizado, 1 = máximo (filtro 1€: frecuencia de corte mínima).
    pub smoothing: f32,
    /// 0..1: cuánto se abre el filtro al ir rápido (filtro 1€: beta).
    pub responsiveness: f32,
    /// Longitud de la "cuerda" del estabilizador, en píxeles. 0 = apagado.
    pub stabilizer: f32,
    /// Exponente de la curva de presión: <1 más blando, >1 más duro.
    pub pressure_gamma: f32,
    /// Sin presión real: más rápido = más fino.
    pub simulate_pressure: bool,
    /// 0..1: cuánto afecta la velocidad a la presión simulada.
    pub speed_sensitivity: f32,
    /// Grosor mínimo y máximo, como factor del grosor elegido.
    pub min_width: f32,
    pub max_width: f32,
    /// Dibuja un poco por delante del lápiz para esconder la latencia.
    pub prediction: bool,
    pub prediction_ms: f32,
    /// Al levantar el lápiz, completar el trazo hasta donde está de verdad la
    /// punta (el suavizado va un poco por detrás y se comería el final).
    pub finish_to_pen: bool,
    /// Afinado del final del trazo (como el «Taper» de Procreate): 0 = sin
    /// afinar, 1 = punta larga (~90 px de pantalla).
    pub end_taper: f32,
    /// Tipo de punta.
    pub tip: Tip,
    /// Botones de la tableta detectados: bit (máscara) de cada botón, en el
    /// orden en que se pulsaron en el detector (0 = sin detectar).
    pub tablet_buttons: [u8; 4],
    /// Qué hace cada botón de la tableta (en el mismo orden).
    pub tablet_button_actions: [crate::gestures::Action; 4],
    /// Botón de abajo del lápiz (el más cercano a la punta).
    pub pen_lower: PenAction,
    /// Botón de arriba del lápiz.
    pub pen_upper: PenAction,
    /// Distancia entre muestras de la curva, en píxeles de pantalla.
    pub curve_spacing: f32,
    /// Sin sincronía vertical: menos latencia (se aplica al reiniciar). Con
    /// vsync, egui lee el lápiz al empezar el frame y después espera a la
    /// pantalla, así que el trazo sale hasta un frame más tarde.
    pub low_latency: bool,
    /// Muestra tiempos de dibujo en pantalla.
    pub show_perf: bool,

    // --- Tableta
    /// La tableta entera = la ventana (si no, = la pantalla completa).
    pub map_to_window: bool,
    /// Recorta la tableta para que un círculo salga redondo.
    pub keep_aspect: bool,
    /// Presión mínima que cuenta (0..0,3): evita trazos al rozar.
    pub pressure_threshold: f32,
    /// Píxeles por recorrido completo del táctil.
    pub touch_sensitivity: f32,
    /// Ignorar el táctil mientras el lápiz está cerca (la palma).
    pub palm_rejection: bool,
    /// Lado donde apoyas la mano (para ignorar la palma en el táctil).
    pub palm_side: crate::touch::PalmSide,
    /// Ancho de la franja del borde donde se ignora la mano.
    pub palm_margin: f32,
    /// Tamaño (ancho + alto) a partir del cual un contacto es palma.
    pub palm_size: u8,
    /// El zoom con los dedos se hace hacia el centro de la pantalla (si no, hacia los dedos).
    pub zoom_to_screen_center: bool,
    /// Con dos dedos, mover y zoom por separado: cada gesto hace una sola cosa.
    pub separate_pan_zoom: bool,
    /// Marca con una cruz el punto hacia el que se hace el zoom mientras se usa el táctil.
    pub show_touch_cross: bool,
    /// Un dedo mueve la flecha del sistema (y un toque hace clic) en vez de
    /// mover el lienzo; el lienzo se mueve con dos dedos o más. Sirve para ir
    /// a otra ventana o pantalla con el táctil y volver.
    pub one_finger_mouse: bool,
    /// Inercia al soltar los dedos (0 = se para en seco; 1 = desliza mucho).
    pub inertia: f32,
    /// Qué hace cada gesto de varios dedos.
    pub gestures: crate::gestures::GestureMap,

    // --- Formas
    /// Forma automática: mantener el lápiz quieto al final del trazo lo
    /// convierte en la figura que parece (recta, círculo, rectángulo…).
    pub auto_shape_hold: bool,
    /// Cuánto hay que quedarse quieto (segundos).
    pub auto_shape_hold_secs: f32,
    /// 0 = solo figuras muy bien hechas, 1 = muy permisivo.
    pub auto_shape_tolerance: f32,
    /// Enderezar al soltar: sin esperar, pero solo si el parecido es muy bueno.
    pub straighten_on_lift: bool,
    /// Figura elegida en la herramienta «Formas».
    pub shape_kind: crate::shapes::ShapeKind,

    // --- IA
    /// Proveedor de IA activo. El token NO se guarda aquí sino en `tokens.json`
    /// (ver `ai.rs`).
    pub ai_provider: crate::ai::Provider,
    /// Modelo de Claude para las funciones de IA (uno de `ai::CLAUDE_MODELS`).
    pub ai_claude_model: String,
    pub ai_auto: bool,
    pub ai_svg: bool,
}

impl Default for InkSettings {
    fn default() -> Self {
        Self {
            smoothing: 0.1,
            responsiveness: 0.5,
            stabilizer: 0.0,
            pressure_gamma: 1.0,
            simulate_pressure: true,
            speed_sensitivity: 0.5,
            min_width: 0.35,
            max_width: 1.4,
            prediction: true,
            prediction_ms: 12.0,
            finish_to_pen: true,
            end_taper: 0.25,
            tip: Tip::Pen,
            tablet_buttons: [0; 4],
            // El tercero suprime lo seleccionado: las imágenes y los SVG no
            // se borran con la goma.
            tablet_button_actions: {
                use crate::gestures::Action::*;
                [Nothing, Nothing, Delete, Nothing]
            },
            pen_lower: PenAction::Lasso,
            pen_upper: PenAction::Eraser,
            curve_spacing: 1.5,
            low_latency: true,
            show_perf: false,
            map_to_window: true,
            keep_aspect: true,
            pressure_threshold: 0.02,
            touch_sensitivity: 2400.0,
            separate_pan_zoom: true,
            palm_rejection: true,
            palm_side: crate::touch::PalmSide::Right,
            palm_margin: 0.08,
            palm_size: 12,
            zoom_to_screen_center: true,
            show_touch_cross: true,
            one_finger_mouse: false,
            inertia: 0.0,
            gestures: Default::default(),
            auto_shape_hold: true,
            auto_shape_hold_secs: 0.5,
            auto_shape_tolerance: 0.5,
            straighten_on_lift: false,
            shape_kind: Default::default(),
            ai_provider: Default::default(),
            ai_auto: false,
            ai_svg: true,
            ai_claude_model: crate::ai::CLAUDE_MODELS[0].id.to_owned(),
        }
    }
}

impl InkSettings {
    /// Acción del botón del lápiz que esté pulsado (el de abajo manda), o
    /// `Nothing` si no hay ninguno.
    pub fn pen_action(&self, s: &crate::pen::PenSample) -> PenAction {
        if !s.in_range {
            PenAction::Nothing
        } else if s.button1 {
            self.pen_lower
        } else if s.button2 {
            self.pen_upper
        } else {
            PenAction::Nothing
        }
    }

    /// Preajuste «como iPad»: en vez de suavizar mucho (que retrasa el trazo),
    /// poco suavizado + predicción provisional; al levantar, el trazo acaba en
    /// el último punto real, con un final afinado. Solo toca el trazo.
    pub fn apply_ipad_preset(&mut self) {
        self.smoothing = 0.1;
        self.responsiveness = 0.7;
        self.stabilizer = 0.0;
        self.prediction = true;
        self.prediction_ms = 14.0;
        self.finish_to_pen = true;
        self.end_taper = 0.45;
        self.tip = Tip::Pen;
        self.pressure_gamma = 1.0;
        self.min_width = 0.3;
        self.max_width = 1.4;
    }

    /// Frecuencia de corte mínima del filtro 1€ (Hz). Más baja = más suave.
    /// Escala exponencial: 0,1 → ~18 Hz (casi nada), 0,5 → 5 Hz, 1 → 1 Hz.
    /// Con 0 el filtro se apaga del todo (ver `filter_off`).
    pub fn min_cutoff(&self) -> f32 {
        25.0 * (1.0f32 / 25.0).powf(self.smoothing.clamp(0.0, 1.0))
    }
    /// Beta del filtro 1€: cuánto se abre el filtro por cada px/s de velocidad.
    /// A 200 px/s con «respuesta rápida» al máximo suma ~20 Hz.
    pub fn beta(&self) -> f32 {
        0.002 + 0.1 * self.responsiveness.clamp(0.0, 1.0)
    }
    /// Suavizado a 0: la línea va exactamente por donde pasa la punta. La
    /// Wacom ya da datos muy limpios (cada unidad ≈ 0,1 px de pantalla).
    pub fn filter_off(&self) -> bool {
        self.smoothing <= 0.001
    }

    pub fn path() -> Option<PathBuf> {
        dirs::document_dir().map(|d| d.join("Pizarra").join("ajustes.json"))
    }
    pub fn load() -> Self {
        Self::path()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| serde_json::from_slice::<Self>(&b).ok())
            .map(|mut s| {
                // 11 era el valor por defecto antiguo: confundía dedos 6×5 con palmas.
                if s.palm_size <= 11 {
                    s.palm_size = 12;
                }
                s
            })
            .unwrap_or_default()
    }
    pub fn save(&self) {
        if let Some(p) = Self::path() {
            if let Some(d) = p.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            if let Ok(b) = serde_json::to_vec_pretty(self) {
                let _ = std::fs::write(p, b);
            }
        }
    }
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

// ===================================================================== filtro 1€

/// Filtro 1€ (Casiez, Roussel y Vogel, CHI 2012): paso bajo con frecuencia de
/// corte que sube con la velocidad. Lento → mucho suavizado (sin temblor);
/// rápido → poco suavizado (sin retraso).
#[derive(Clone)]
pub struct OneEuro {
    min_cutoff: f32,
    beta: f32,
    d_cutoff: f32,
    prev: Option<(f32, f32, f64)>, // (x filtrado, derivada filtrada, t)
}

impl OneEuro {
    pub fn new(min_cutoff: f32, beta: f32) -> Self {
        Self { min_cutoff, beta, d_cutoff: 1.5, prev: None }
    }

    fn alpha(cutoff: f32, dt: f32) -> f32 {
        let tau = 1.0 / (TAU * cutoff);
        1.0 / (1.0 + tau / dt)
    }

    pub fn filter(&mut self, x: f32, t: f64) -> f32 {
        let Some((xp, dxp, tp)) = self.prev else {
            self.prev = Some((x, 0.0, t));
            return x;
        };
        let dt = ((t - tp) as f32).max(1e-4);
        let dx = (x - xp) / dt;
        let edx = dxp + Self::alpha(self.d_cutoff, dt) * (dx - dxp);
        let cutoff = self.min_cutoff + self.beta * edx.abs();
        let xf = xp + Self::alpha(cutoff, dt) * (x - xp);
        self.prev = Some((xf, edx, t));
        xf
    }
}

// ===================================================================== constructor del trazo en vivo

/// Construye un trazo a partir de muestras del lápiz. Las coordenadas de
/// entrada son de pantalla (así el suavizado no depende del zoom); los
/// puntos se guardan en coordenadas del mundo.
pub struct InkBuilder {
    s: InkSettings,
    fx: OneEuro,
    fy: OneEuro,
    anchor: Option<Pos2>,
    last: Option<(Pos2, f64)>,
    /// Última posición real (sin filtrar) de la punta.
    raw_last: Option<Pos2>,
    /// Hora de cada punto del trazo (para la punta redonda con presión).
    times: Vec<f64>,
    sim_pressure: f32,
    velocity: Vec2, // px/s, suavizada
    base_width: f32,
    view_origin: Vec2,
    zoom: f32,
    /// El trazo ya se convirtió en una figura: no admite más muestras y se
    /// entrega tal cual al terminar.
    frozen: bool,
    pub stroke: Stroke,
}

impl InkBuilder {
    /// `width`: grosor en pantalla. `view_origin`/`zoom`: transformación
    /// pantalla = view_origin + mundo * zoom.
    pub fn new(s: &InkSettings, color: Color32, highlighter: bool, width: f32, view_origin: Vec2, zoom: f32) -> Self {
        Self {
            fx: OneEuro::new(s.min_cutoff(), s.beta()),
            fy: OneEuro::new(s.min_cutoff(), s.beta()),
            s: s.clone(),
            anchor: None,
            last: None,
            raw_last: None,
            times: Vec::new(),
            sim_pressure: 0.6,
            velocity: Vec2::ZERO,
            base_width: width / zoom,
            view_origin,
            zoom,
            frozen: false,
            stroke: Stroke { points: Vec::new(), color: color.to_array(), highlighter, cache: Default::default(), parent: None },
        }
    }

    /// Si el lienzo se mueve mientras se dibuja (gestos táctiles).
    pub fn set_view(&mut self, view_origin: Vec2, zoom: f32) {
        self.view_origin = view_origin;
        self.zoom = zoom;
    }

    fn to_world(&self, p: Pos2) -> Pos2 {
        ((p.to_vec2() - self.view_origin) / self.zoom).to_pos2()
    }

    /// Última posición real de la punta (pantalla), sin filtrar. La usa la
    /// forma automática para saber si el lápiz está quieto.
    pub fn raw_pos(&self) -> Option<Pos2> {
        self.raw_last
    }

    pub fn is_frozen(&self) -> bool {
        self.frozen
    }

    /// Forma automática: si el trazo se parece a una figura, lo sustituye por
    /// ella y lo congela. `strict`: modo exigente (al soltar). Devuelve si
    /// encontró algo; si no, el trazo queda intacto.
    pub fn try_snap(&mut self, strict: bool) -> bool {
        if self.frozen {
            return false;
        }
        let Some((_, pts)) = crate::shapes::snap_stroke(&self.stroke.points, self.zoom, self.s.auto_shape_tolerance, strict) else {
            return false;
        };
        self.stroke.points = pts;
        self.stroke.cache = Default::default();
        self.frozen = true;
        true
    }

    /// Punto de entrada de cada muestra del lápiz.
    ///
    /// `x, y`: pantalla (puntos). `pressure`: 0..1 si el driver la da (la
    /// tableta tiene 1024 niveles), `None` si viene como ratón. `t`: segundos.
    pub fn pen_sample(&mut self, x: f32, y: f32, pressure: Option<f32>, t: f64) {
        self.raw_last = Some(pos2(x, y));
        if self.frozen {
            return; // ya es una figura: lo que se mueva el lápiz no la cambia
        }
        // 1. Filtro 1€ (apagado con suavizado 0: se usa la punta tal cual)
        let f = if self.s.filter_off() { pos2(x, y) } else { pos2(self.fx.filter(x, t), self.fy.filter(y, t)) };

        // 2. Estabilizador de cuerda: el pincel solo avanza cuando la cuerda se tensa.
        let p = match (self.anchor, self.s.stabilizer) {
            (Some(a), l) if l > 0.0 => {
                let d = f - a;
                let len = d.length();
                if len > l { a + d * (1.0 - l / len) } else { a }
            }
            _ => f,
        };
        self.anchor = Some(p);

        // 3. Descartar movimientos de menos de medio píxel (salvo el primero).
        let (dist, dt) = match self.last {
            Some((lp, lt)) => ((p - lp).length(), ((t - lt) as f32).max(1e-4)),
            None => (0.0, 1.0),
        };
        if self.last.is_some() && dist < 0.5 {
            return;
        }

        // 4. Presión → grosor
        let speed = dist / dt; // px/s
        if self.last.is_some() {
            let v = (p - self.last.unwrap().0) / dt;
            self.velocity = self.velocity * 0.6 + v * 0.4;
        }
        let pr = match pressure {
            Some(pr) => pr.clamp(0.0, 1.0),
            None if self.s.simulate_pressure && !self.stroke.highlighter => {
                let vmax = lerp(6000.0, 800.0, self.s.speed_sensitivity.clamp(0.0, 1.0));
                let target = 1.0 - (speed / vmax).min(1.0);
                if self.last.is_some() {
                    self.sim_pressure += (target - self.sim_pressure) * 0.25;
                }
                self.sim_pressure
            }
            None => 0.6,
        };
        let curve = pr.powf(self.s.pressure_gamma.max(0.05));
        let factor = if self.stroke.highlighter {
            1.0
        } else {
            match self.s.tip {
                Tip::Round => 1.0,
                Tip::Brush => lerp(0.12, 1.9, curve),
                Tip::RoundPressure | Tip::Pen => lerp(self.s.min_width, self.s.max_width, curve),
            }
        };

        let w = self.to_world(p);
        self.stroke.points.push(StrokePoint { x: w.x, y: w.y, w: self.base_width * factor });
        self.times.push(t);
        self.stroke.cache = Default::default();
        self.last = Some((p, t));
    }

    /// Puntos provisionales por delante del lápiz (no se guardan).
    pub fn predicted(&self) -> Vec<StrokePoint> {
        if self.frozen || !self.s.prediction || self.stroke.points.len() < 3 || self.velocity.length() < 60.0 {
            return Vec::new();
        }
        let (lp, _) = self.last.unwrap();
        let w = self.stroke.points.last().unwrap().w;
        // En las curvas cerradas (letra pequeña) la predicción se pasaría de
        // largo: se reduce según lo que gira el trazo y nunca adelanta más de
        // 6 px de pantalla.
        let pts = &self.stroke.points;
        let n = pts.len();
        let seg = |i: usize| vec2(pts[i].x - pts[i - 1].x, pts[i].y - pts[i - 1].y);
        let (a, b) = (seg(n - 1), seg(n - 2));
        let straight = if a.length() > 1e-4 && b.length() > 1e-4 {
            (a.normalized().dot(b.normalized())).clamp(0.0, 1.0)
        } else {
            0.0
        };
        // cos 1 = recto → predicción completa; cos ≤ 0,8 (≥ 37°) → ninguna.
        let k = ((straight - 0.8) / 0.2).clamp(0.0, 1.0);
        let mut ahead = self.velocity * (self.s.prediction_ms / 1000.0) * k;
        if ahead.length() > 6.0 {
            ahead = ahead.normalized() * 6.0;
        }
        if ahead.length() < 0.5 {
            return Vec::new();
        }
        (1..=3)
            .map(|k| {
                let q = self.to_world(lp + ahead * (k as f32 / 3.0));
                StrokePoint { x: q.x, y: q.y, w }
            })
            .collect()
    }

    pub fn finish(mut self) -> Option<Stroke> {
        if self.frozen {
            return Some(self.stroke); // figura ya reconocida: ni completar ni afinar
        }
        if self.s.finish_to_pen {
            self.catch_up();
        }
        // «Enderezar al soltar»: solo si el parecido es muy bueno.
        if self.s.straighten_on_lift && self.try_snap(true) {
            return Some(self.stroke);
        }
        if !self.stroke.highlighter {
            match self.s.tip {
                Tip::Round => {}
                Tip::RoundPressure => self.blunt_ends(),
                Tip::Pen => self.taper_end(self.s.end_taper),
                Tip::Brush => self.taper_end(self.s.end_taper.max(0.7)),
            }
        }
        (!self.stroke.points.is_empty()).then_some(self.stroke)
    }

    /// Punta redonda con presión: al apoyar y al levantar, la presión sube o
    /// baja en unos milisegundos y eso afila los extremos. Aquí se quita: en
    /// los primeros y los últimos 70 ms el grosor no baja del que había justo
    /// después (o justo antes).
    fn blunt_ends(&mut self) {
        const HOLD: f64 = 0.07;
        let n = self.times.len().min(self.stroke.points.len());
        if n < 3 {
            return;
        }
        let (t0, t1) = (self.times[0], self.times[n - 1]);
        let pts = &mut self.stroke.points;
        if let Some(i0) = (0..n).find(|&i| self.times[i] - t0 >= HOLD) {
            let w0 = pts[i0].w;
            for p in pts[..i0].iter_mut() {
                p.w = p.w.max(w0);
            }
        }
        if let Some(i1) = (0..n).rev().find(|&i| t1 - self.times[i] >= HOLD) {
            let w1 = pts[i1].w;
            for p in pts[i1 + 1..].iter_mut() {
                p.w = p.w.max(w1);
            }
        }
        self.stroke.cache = Default::default();
    }

    /// Estrecha el final del trazo a lo largo de una distancia fija (medida en
    /// pantalla, así se ve igual con cualquier zoom), con una curva suave.
    fn taper_end(&mut self, amount: f32) {
        let amount = amount.clamp(0.0, 1.0);
        if amount <= 0.0 || self.stroke.highlighter || self.stroke.points.len() < 3 {
            return;
        }
        let len_world = 90.0 * amount / self.zoom;
        // No más de la mitad del trazo: los trazos cortos no se quedan en nada.
        let total: f32 = self.stroke.points.windows(2).map(|w| ((w[1].x - w[0].x).powi(2) + (w[1].y - w[0].y).powi(2)).sqrt()).sum();
        let len_world = len_world.min(total * 0.5);
        if len_world <= 0.0 {
            return;
        }
        const TIP: f32 = 0.15; // grosor que queda en la punta
        let mut d = 0.0;
        let n = self.stroke.points.len();
        for i in (0..n).rev() {
            if i + 1 < n {
                let (a, b) = (self.stroke.points[i], self.stroke.points[i + 1]);
                d += ((b.x - a.x).powi(2) + (b.y - a.y).powi(2)).sqrt();
            }
            if d >= len_world {
                break;
            }
            let t = d / len_world;
            let smooth = t * t * (3.0 - 2.0 * t);
            self.stroke.points[i].w *= TIP + (1.0 - TIP) * smooth;
        }
        self.stroke.cache = Default::default();
    }

    /// Lleva el final del trazo desde la última posición suavizada hasta la
    /// posición real de la punta, afinando el grosor como al levantar.
    fn catch_up(&mut self) {
        let (Some(raw), Some((lp, _)), Some(last)) = (self.raw_last, self.last, self.stroke.points.last().copied()) else {
            return;
        };
        // Con estabilizador el pincel va a propósito una "cuerda" por detrás:
        // se respeta, solo se recupera lo que se quedó atrás el filtro.
        let full = raw - lp;
        let l = self.s.stabilizer.max(0.0);
        let d = if full.length() > l { full * (1.0 - l / full.length()) } else { Vec2::ZERO };
        let len = d.length();
        if len < 0.5 {
            return;
        }
        let steps = ((len / 2.0).ceil() as usize).clamp(1, 40);
        for k in 1..=steps {
            let a = k as f32 / steps as f32;
            let w = self.to_world(lp + d * a);
            self.stroke.points.push(StrokePoint { x: w.x, y: w.y, w: last.w });
        }
        self.stroke.cache = Default::default();
    }
}

// ===================================================================== geometría

#[derive(Clone, Copy, Debug)]
pub struct Sample {
    pub p: Pos2,
    /// Normal unitaria (a la izquierda del avance).
    pub n: Vec2,
    /// Mitad del grosor (mundo).
    pub hw: f32,
}

/// Curva ya calculada de un trazo, en coordenadas del mundo.
#[derive(Debug)]
pub struct Geometry {
    pub samples: Vec<Sample>,
    pub bounds: Rect,
    /// Zoom para el que se eligió la densidad de muestras.
    pub built_zoom: f32,
}

/// Catmull-Rom centrípeta (α = 0,5) entre p1 y p2, algoritmo de Barry-Goldman.
/// La variante centrípeta no hace bucles ni picos en curvas cerradas.
fn catmull_rom(p0: Pos2, p1: Pos2, p2: Pos2, p3: Pos2, t: f32) -> Pos2 {
    let knot = |a: Pos2, b: Pos2| (b - a).length().sqrt().max(1e-4);
    let t0 = 0.0;
    let t1 = t0 + knot(p0, p1);
    let t2 = t1 + knot(p1, p2);
    let t3 = t2 + knot(p2, p3);
    let t = lerp(t1, t2, t);
    let mix = |a: Pos2, b: Pos2, ta: f32, tb: f32| a + (b - a) * ((t - ta) / (tb - ta));
    let a1 = mix(p0, p1, t0, t1);
    let a2 = mix(p1, p2, t1, t2);
    let a3 = mix(p2, p3, t2, t3);
    let b1 = mix(a1, a2, t0, t2);
    let b2 = mix(a2, a3, t1, t3);
    mix(b1, b2, t1, t2)
}

/// Calcula la curva suave de un trazo. `spacing`: distancia entre muestras (mundo).
pub fn build_geometry(points: &[StrokePoint], spacing: f32, zoom: f32) -> Geometry {
    // Puntos útiles (sin duplicados)
    let mut pts: Vec<StrokePoint> = Vec::with_capacity(points.len());
    for q in points {
        if pts.last().is_none_or(|l: &StrokePoint| (pos2(q.x, q.y) - pos2(l.x, l.y)).length() > 1e-3) {
            pts.push(*q);
        }
    }
    let mut centers: Vec<(Pos2, f32)> = Vec::new();
    match pts.len() {
        0 => {}
        1 => centers.push((pos2(pts[0].x, pts[0].y), pts[0].w / 2.0)),
        n => {
            let at = |i: isize| -> Pos2 {
                // Extremos reflejados para que la curva empiece y acabe en los puntos reales.
                if i < 0 {
                    let (a, b) = (pos2(pts[0].x, pts[0].y), pos2(pts[1].x, pts[1].y));
                    a + (a - b)
                } else if i as usize >= n {
                    let (a, b) = (pos2(pts[n - 1].x, pts[n - 1].y), pos2(pts[n - 2].x, pts[n - 2].y));
                    a + (a - b)
                } else {
                    pos2(pts[i as usize].x, pts[i as usize].y)
                }
            };
            for i in 0..n - 1 {
                let (p0, p1, p2, p3) = (at(i as isize - 1), at(i as isize), at(i as isize + 1), at(i as isize + 2));
                let len = (p2 - p1).length();
                let steps = ((len / spacing).ceil() as usize).clamp(1, 96);
                for k in 0..steps {
                    let t = k as f32 / steps as f32;
                    // Suavizado del grosor (smoothstep) para que no haya escalones.
                    let ts = t * t * (3.0 - 2.0 * t);
                    centers.push((catmull_rom(p0, p1, p2, p3, t), lerp(pts[i].w, pts[i + 1].w, ts) / 2.0));
                }
            }
            centers.push((pos2(pts[n - 1].x, pts[n - 1].y), pts[n - 1].w / 2.0));
        }
    }

    // Normales por diferencias centradas
    let mut samples = Vec::with_capacity(centers.len());
    let mut bounds = Rect::NOTHING;
    let mut last_n = vec2(0.0, -1.0);
    for i in 0..centers.len() {
        let a = centers[i.saturating_sub(1)].0;
        let b = centers[(i + 1).min(centers.len() - 1)].0;
        let tng = b - a;
        let n = if tng.length_sq() > 1e-12 { tng.normalized().rot90() } else { last_n };
        last_n = n;
        let (p, hw) = centers[i];
        bounds = bounds.union(Rect::from_center_size(p, Vec2::splat(hw * 2.0)));
        samples.push(Sample { p, n, hw });
    }
    Geometry { samples, bounds, built_zoom: zoom }
}

// ===================================================================== malla

pub struct Transform {
    pub origin: Vec2,
    pub zoom: f32,
}

impl Transform {
    #[inline]
    fn apply(&self, p: Pos2) -> Pos2 {
        (self.origin + p.to_vec2() * self.zoom).to_pos2()
    }
}

/// Anchura del borde suavizado (antialiasing), en píxeles de pantalla.
const FEATHER: f32 = 1.0;

/// Grosor interior/exterior y color de un punto, con el borde suavizado.
/// Las líneas de menos de 1 px se pintan transparentes en proporción.
#[inline]
fn profile(hw_screen: f32, color: Color32) -> (f32, f32, Color32) {
    if hw_screen * 2.0 < FEATHER {
        (0.0, hw_screen + FEATHER * 0.5, color.gamma_multiply((hw_screen * 2.0 / FEATHER).max(0.15)))
    } else {
        (hw_screen - FEATHER * 0.5, hw_screen + FEATHER * 0.5, color)
    }
}

/// Abanico circular (remate redondo o unión) con borde suavizado.
fn fan(mesh: &mut Mesh, c: Pos2, start: Vec2, sweep: f32, inner: f32, outer: f32, col: Color32) {
    let segs = ((outer * sweep / 2.5).ceil() as usize).clamp(4, 48);
    let base = mesh.vertices.len() as u32;
    mesh.colored_vertex(c, col);
    let a0 = start.y.atan2(start.x);
    for k in 0..=segs {
        let a = a0 + sweep * k as f32 / segs as f32;
        let d = vec2(a.cos(), a.sin());
        mesh.colored_vertex(c + d * inner, col);
        mesh.colored_vertex(c + d * outer, Color32::TRANSPARENT);
    }
    for k in 0..segs as u32 {
        let i = base + 1 + 2 * k;
        mesh.add_triangle(base, i, i + 2);
        mesh.add_triangle(i, i + 1, i + 3);
        mesh.add_triangle(i, i + 3, i + 2);
    }
}

/// Añade el trazo a `mesh` en coordenadas de pantalla.
/// Coste lineal en el nº de muestras visibles; nada se recalcula aquí.
pub fn emit(geom: &Geometry, mesh: &mut Mesh, xf: &Transform, color: Color32, round_joins: bool) {
    let s = &geom.samples;
    if s.is_empty() {
        return;
    }
    if s.len() == 1 {
        let (inner, outer, col) = profile(s[0].hw * xf.zoom, color);
        fan(mesh, xf.apply(s[0].p), vec2(1.0, 0.0), TAU, inner, outer, col);
        return;
    }

    // Nivel de detalle: con poco zoom, saltar muestras a menos de 1 px.
    let min_step = 1.0 / xf.zoom;
    mesh.reserve_vertices(s.len() * 4);
    mesh.reserve_triangles(s.len() * 6);

    let mut prev: Option<(u32, Vec2)> = None;
    let mut last_kept = s[0].p;
    for (i, smp) in s.iter().enumerate() {
        let is_end = i == 0 || i + 1 == s.len();
        if !is_end && (smp.p - last_kept).length() < min_step {
            continue;
        }
        last_kept = smp.p;
        let c = xf.apply(smp.p);
        let (inner, outer, col) = profile(smp.hw * xf.zoom, color);
        let base = mesh.vertices.len() as u32;
        mesh.colored_vertex(c + smp.n * outer, Color32::TRANSPARENT);
        mesh.colored_vertex(c + smp.n * inner, col);
        mesh.colored_vertex(c - smp.n * inner, col);
        mesh.colored_vertex(c - smp.n * outer, Color32::TRANSPARENT);
        if let Some((pb, pn)) = prev {
            for k in 0..3 {
                mesh.add_triangle(pb + k, pb + k + 1, base + k);
                mesh.add_triangle(pb + k + 1, base + k + 1, base + k);
            }
            // Giro brusco con trazo grueso: unión redonda para tapar el pliegue.
            if round_joins && outer > 2.0 && pn.dot(smp.n) < 0.8 {
                fan(mesh, c, smp.n, TAU, inner, outer, col);
            }
        }
        prev = Some((base, smp.n));
    }

    // Remates redondos en los extremos.
    let (first, last) = (s[0], s[s.len() - 1]);
    let (i0, o0, c0) = profile(first.hw * xf.zoom, color);
    // Remates redondos: medio círculo hacia FUERA del trazo (detrás del
    // principio y delante del final). Desde -n girando 180° se pasa por
    // detrás; desde +n, por delante.
    fan(mesh, xf.apply(first.p), -first.n, PI, i0, o0, c0);
    let (i1, o1, c1) = profile(last.hw * xf.zoom, color);
    fan(mesh, xf.apply(last.p), last.n, PI, i1, o1, c1);
}

// ===================================================================== tests

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stroke_ends_where_the_pen_lifts() {
        // Línea recta rápida de 0 a 300 px con mucho suavizado: el filtro se
        // queda atrás, pero al terminar el trazo llega a la punta.
        let s = InkSettings { smoothing: 1.0, responsiveness: 0.0, ..Default::default() };
        let run = |finish_to_pen: bool| {
            let mut b = InkBuilder::new(&InkSettings { finish_to_pen, ..s.clone() }, Color32::BLACK, false, 4.0, Vec2::ZERO, 1.0);
            for k in 0..=30 {
                b.pen_sample(k as f32 * 10.0, 50.0, Some(0.6), k as f64 * 0.005);
            }
            b.finish().unwrap().points.last().unwrap().x
        };
        assert!(run(false) < 280.0, "sin completar, el final se queda corto");
        assert!((run(true) - 300.0).abs() < 0.01);
    }

    #[test]
    fn round_tips_do_not_sharpen() {
        // Presión que cae a casi 0 al final (como al levantar el lápiz).
        let run = |tip: Tip| {
            let s = InkSettings { tip, ..Default::default() };
            let mut b = InkBuilder::new(&s, Color32::BLACK, false, 4.0, Vec2::ZERO, 1.0);
            for k in 0..=60 {
                let pr = if k > 55 { 0.6 * (60 - k) as f32 / 5.0 } else { 0.6 };
                b.pen_sample(k as f32 * 5.0, 50.0, Some(pr), k as f64 * 0.008);
            }
            b.finish().unwrap().points
        };
        let mid = |p: &[StrokePoint]| p[p.len() / 2].w;
        for tip in [Tip::Round, Tip::RoundPressure] {
            let p = run(tip);
            assert!((p.last().unwrap().w - mid(&p)).abs() < 1e-3, "{tip:?} acaba con el mismo grosor");
        }
        let pen = run(Tip::Pen);
        assert!(pen.last().unwrap().w < mid(&pen) * 0.5, "la pluma se afila");
    }

    #[test]
    fn end_taper_thins_only_the_end() {
        let run = |end_taper: f32| {
            let s = InkSettings { end_taper, ..Default::default() };
            let mut b = InkBuilder::new(&s, Color32::BLACK, false, 4.0, Vec2::ZERO, 1.0);
            for k in 0..=60 {
                b.pen_sample(k as f32 * 5.0, 50.0, Some(0.6), k as f64 * 0.008);
            }
            b.finish().unwrap().points
        };
        let flat = run(0.0);
        let tapered = run(1.0);
        let (f_end, t_end) = (flat.last().unwrap().w, tapered.last().unwrap().w);
        assert!(t_end < f_end * 0.2, "la punta se afina: {t_end} vs {f_end}");
        // El principio no cambia.
        assert!((flat[2].w - tapered[2].w).abs() < 1e-4);
    }

    #[test]
    fn one_euro_removes_jitter_when_still() {
        let mut f = OneEuro::new(1.0, 0.007);
        let mut out = 0.0;
        for k in 0..200 {
            let noise = if k % 2 == 0 { 2.0 } else { -2.0 };
            out = f.filter(100.0 + noise, k as f64 / 133.0);
        }
        assert!((out - 100.0).abs() < 0.6, "salida {out}");
    }

    #[test]
    fn one_euro_follows_fast_motion() {
        // Movimiento rápido: con beta alta el retraso debe ser pequeño.
        let mut f = OneEuro::new(1.0, 0.02);
        let mut out = 0.0;
        for k in 0..133 {
            out = f.filter(k as f32 * 15.0, k as f64 / 133.0); // 2000 px/s
        }
        let lag = 132.0 * 15.0 - out;
        assert!(lag < 25.0, "retraso {lag} px");
    }

    #[test]
    fn catmull_rom_passes_through_control_points() {
        let (p0, p1, p2, p3) = (pos2(0.0, 0.0), pos2(10.0, 0.0), pos2(20.0, 5.0), pos2(30.0, 5.0));
        assert!((catmull_rom(p0, p1, p2, p3, 0.0) - p1).length() < 1e-3);
        assert!((catmull_rom(p0, p1, p2, p3, 1.0) - p2).length() < 1e-3);
    }

    #[test]
    fn geometry_is_dense_and_normals_are_unit() {
        let pts: Vec<StrokePoint> = (0..10).map(|i| StrokePoint { x: i as f32 * 10.0, y: (i as f32).sin() * 10.0, w: 4.0 }).collect();
        let g = build_geometry(&pts, 1.0, 1.0);
        assert!(g.samples.len() >= 90);
        assert!(g.samples.iter().all(|s| (s.n.length() - 1.0).abs() < 1e-3));
        let first = g.samples.first().unwrap().p;
        let last = g.samples.last().unwrap().p;
        assert!((first - pos2(0.0, 0.0)).length() < 1e-3);
        assert!((last - pos2(90.0, 9.0_f32.sin() * 10.0)).length() < 1e-3);
    }

    #[test]
    fn outline_width_matches_stroke() {
        let pts = [StrokePoint { x: 0.0, y: 0.0, w: 10.0 }, StrokePoint { x: 100.0, y: 0.0, w: 10.0 }];
        let g = build_geometry(&pts, 2.0, 1.0);
        let mut m = Mesh::default();
        emit(&g, &mut m, &Transform { origin: Vec2::ZERO, zoom: 1.0 }, Color32::BLACK, true);
        assert!(m.is_valid());
        // Los vértices opacos quedan a 5 - 0,5 px del eje; los del borde, a 5,5.
        let max_y = m.vertices.iter().map(|v| v.pos.y.abs()).fold(0.0, f32::max);
        assert!((max_y - 5.5).abs() < 1e-3, "{max_y}");
        let opaque_max = m.vertices.iter().filter(|v| v.color.a() == 255).map(|v| v.pos.y.abs()).fold(0.0, f32::max);
        assert!((opaque_max - 4.5).abs() < 1e-3, "{opaque_max}");
    }

    #[test]
    fn ends_are_round_and_stick_out() {
        // Trazo horizontal de x=10 a x=110, semigrosor 5: los remates redondos
        // tienen que sobresalir 5 px por cada lado.
        let pts: Vec<StrokePoint> = (0..=20).map(|k| StrokePoint { x: 10.0 + k as f32 * 5.0, y: 50.0, w: 10.0 }).collect();
        let g = build_geometry(&pts, 1.0, 1.0);
        let mut m = Mesh::default();
        emit(&g, &mut m, &Transform { origin: Vec2::ZERO, zoom: 1.0 }, Color32::BLACK, true);
        let opaque = |v: &&eframe::egui::epaint::Vertex| v.color.a() == 255;
        let max_x = m.vertices.iter().filter(opaque).map(|v| v.pos.x).fold(f32::MIN, f32::max);
        let min_x = m.vertices.iter().filter(opaque).map(|v| v.pos.x).fold(f32::MAX, f32::min);
        assert!(max_x > 110.0 + 4.0, "el final es redondo: {max_x}");
        assert!(min_x < 10.0 - 4.0, "el principio es redondo: {min_x}");
    }

    #[test]
    fn single_point_is_a_dot() {
        let g = build_geometry(&[StrokePoint { x: 5.0, y: 5.0, w: 6.0 }], 1.0, 1.0);
        let mut m = Mesh::default();
        emit(&g, &mut m, &Transform { origin: Vec2::ZERO, zoom: 2.0 }, Color32::RED, true);
        assert!(m.is_valid() && !m.indices.is_empty());
    }

    #[test]
    fn builder_simulates_pressure_and_stabilizes() {
        let s = InkSettings { stabilizer: 20.0, ..Default::default() };
        let mut b = InkBuilder::new(&s, Color32::BLACK, false, 4.0, Vec2::ZERO, 1.0);
        for k in 0..100 {
            b.pen_sample(k as f32 * 3.0, 0.0, None, k as f64 / 133.0);
        }
        let st = b.finish().unwrap();
        // La cuerda hace que el trazo termine ~20 px por detrás del lápiz.
        let end = st.points.last().unwrap().x;
        assert!(end < 297.0 - 15.0, "fin {end}");
        assert!(st.points.iter().all(|p| p.w > 0.0));
    }

    #[test]
    fn holding_still_snaps_the_stroke_to_a_line() {
        // Recta a mano (con algo de barriga). `try_snap` es lo que llama la app
        // cuando el lápiz lleva un rato quieto.
        let mut b = InkBuilder::new(&InkSettings::default(), Color32::BLACK, false, 4.0, Vec2::ZERO, 1.0);
        for k in 0..=80 {
            let u = k as f32 / 80.0;
            b.pen_sample(100.0 + 300.0 * u, 100.0 + 90.0 * u + 6.0 * (u * PI).sin(), Some(0.6), k as f64 * 0.008);
        }
        assert!(b.try_snap(false) && b.is_frozen());
        // Congelado: moverse después no añade nada, ni hay predicción.
        let n = b.stroke.points.len();
        b.pen_sample(900.0, 900.0, Some(0.6), 2.0);
        assert_eq!(b.stroke.points.len(), n);
        assert!(b.predicted().is_empty());
        let st = b.finish().unwrap();
        // Recta perfecta entre los extremos, grosor constante (extremos redondos).
        let (p0, p1) = (st.points[0], *st.points.last().unwrap());
        let (dx, dy) = (p1.x - p0.x, p1.y - p0.y);
        let len = (dx * dx + dy * dy).sqrt();
        assert!(len > 290.0);
        for p in &st.points {
            let off = ((p.x - p0.x) * dy - (p.y - p0.y) * dx).abs() / len;
            assert!(off < 0.01, "punto fuera de la recta: {off}");
            assert!((p.w - p0.w).abs() < 1e-4);
        }
    }

    #[test]
    fn straighten_on_lift_only_when_enabled_and_very_straight() {
        let run = |straighten_on_lift: bool, bow: f32| {
            let s = InkSettings { straighten_on_lift, ..Default::default() };
            let mut b = InkBuilder::new(&s, Color32::BLACK, false, 4.0, Vec2::ZERO, 1.0);
            for k in 0..=80 {
                let u = k as f32 / 80.0;
                b.pen_sample(100.0 + 300.0 * u, 200.0 + bow * (u * PI).sin(), Some(0.6), k as f64 * 0.008);
            }
            let pts = b.finish().unwrap().points;
            pts.iter().map(|p| (p.y - 200.0).abs()).fold(0.0, f32::max)
        };
        assert!(run(false, 3.0) > 1.0, "apagado: el trazo se queda como se dibujó");
        assert!(run(true, 3.0) < 0.01, "casi recto: se endereza");
        assert!(run(true, 25.0) > 10.0, "curva clara: no se toca");
    }

    #[test]
    fn old_settings_files_still_load() {
        // Un ajustes.json de antes de las formas: los campos nuevos toman su valor por defecto.
        let s: InkSettings = serde_json::from_str(r#"{"smoothing":0.3,"tip":"Round"}"#).unwrap();
        assert_eq!(s.smoothing, 0.3);
        assert!(s.auto_shape_hold && !s.straighten_on_lift);
        assert_eq!(s.auto_shape_hold_secs, 0.5);
        assert_eq!(s.shape_kind, crate::shapes::ShapeKind::Line);
    }

    #[test]
    fn real_pressure_changes_width() {
        // Solo la presión: sin afinado ni completar el final.
        let s = InkSettings { end_taper: 0.0, finish_to_pen: false, ..Default::default() };
        let mut b = InkBuilder::new(&s, Color32::BLACK, false, 10.0, Vec2::ZERO, 1.0);
        b.pen_sample(0.0, 0.0, Some(0.0), 0.0);
        b.pen_sample(10.0, 0.0, Some(1.0), 0.01);
        let st = b.finish().unwrap();
        assert!((st.points[0].w - 10.0 * s.min_width).abs() < 1e-3);
        assert!((st.points[1].w - 10.0 * s.max_width).abs() < 1e-3);
    }

    /// Comparación de rendimiento con el método anterior (segmentos + círculos
    /// teselados por egui). Ejecutar con:
    /// `cargo test --release -p pizarra bench -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn bench_old_vs_new() {
        use eframe::egui::epaint::{Shape, Stroke as EStroke, TessellationOptions, Tessellator};
        use std::time::Instant;

        // 1500 trazos de 250 puntos (≈ una página muy llena).
        let strokes: Vec<Vec<StrokePoint>> = (0..1500)
            .map(|s| {
                let (ox, oy) = ((s % 40) as f32 * 30.0, (s / 40) as f32 * 25.0);
                (0..250)
                    .map(|i| {
                        let t = i as f32 * 0.08;
                        StrokePoint { x: ox + t * 4.0, y: oy + (t * 1.7 + s as f32).sin() * 8.0, w: 2.0 + (t * 0.9).sin().abs() * 2.0 }
                    })
                    .collect()
            })
            .collect();
        let frames = 10;

        // Antes: un segmento y un círculo por punto, teselado por egui cada frame.
        let mut tess = Tessellator::new(2.0, TessellationOptions::default(), [1, 1], vec![]);
        let t = Instant::now();
        let mut old_tris = 0;
        for _ in 0..frames {
            let mut mesh = Mesh::default();
            for st in &strokes {
                for w in st.windows(2) {
                    let (a, b) = (pos2(w[0].x, w[0].y), pos2(w[1].x, w[1].y));
                    tess.tessellate_shape(Shape::line_segment([a, b], EStroke::new(w[1].w, Color32::BLACK)), &mut mesh);
                    tess.tessellate_shape(Shape::circle_filled(b, w[1].w / 2.0, Color32::BLACK), &mut mesh);
                }
            }
            old_tris = mesh.indices.len() / 3;
        }
        let old_ms = t.elapsed().as_secs_f64() * 1000.0 / frames as f64;

        // Ahora: curva calculada una vez (caché) + malla por frame.
        let t = Instant::now();
        let geoms: Vec<Geometry> = strokes.iter().map(|p| build_geometry(p, 1.5, 1.0)).collect();
        let build_ms = t.elapsed().as_secs_f64() * 1000.0;
        let xf = Transform { origin: vec2(3.0, 7.0), zoom: 1.0 };
        let t = Instant::now();
        let mut new_tris = 0;
        for _ in 0..frames {
            let mut mesh = Mesh::default();
            for g in &geoms {
                emit(g, &mut mesh, &xf, Color32::BLACK, true);
            }
            new_tris = mesh.indices.len() / 3;
        }
        let new_ms = t.elapsed().as_secs_f64() * 1000.0 / frames as f64;

        println!("\n== 1500 trazos × 250 puntos ==");
        println!("antes: {old_ms:7.2} ms/frame  ({old_tris} triángulos)");
        println!("ahora: {new_ms:7.2} ms/frame  ({new_tris} triángulos) + {build_ms:.1} ms una sola vez para la caché");
        println!("mejora: ×{:.1}", old_ms / new_ms);
    }
}

#[cfg(test)]
mod medida_letra_pequena {
    use super::*;

    /// Letra pequeña sintética: bucles de 5 px de radio (como una «e» de
    /// 10 px) a ~120 px/s, muestreados a 133 Hz como la tableta.
    pub fn bucles() -> Vec<(f32, f32, f64)> {
        let mut v = Vec::new();
        for k in 0..400 {
            let t = k as f64 / 133.0;
            let a = t as f32 * 2.0 * std::f32::consts::PI * 3.5; // 3,5 bucles/s
            let x = 100.0 + t as f32 * 40.0 + a.cos() * 5.0;
            let y = 100.0 + a.sin() * 5.0;
            v.push((x, y, t));
        }
        v
    }

    /// Desvío máximo y medio (px) de los puntos del trazo respecto a la punta real.
    pub fn desvio(s: &InkSettings) -> (f32, f32) {
        let raw = bucles();
        let mut b = InkBuilder::new(s, Color32::BLACK, false, 2.0, Vec2::ZERO, 1.0);
        let mut max: f32 = 0.0;
        let mut sum = 0.0;
        let mut n = 0;
        for &(x, y, t) in &raw {
            b.pen_sample(x, y, Some(0.6), t);
            if let Some(p) = b.stroke.points.last() {
                let d = ((p.x - x).powi(2) + (p.y - y).powi(2)).sqrt();
                max = max.max(d);
                sum += d;
                n += 1;
            }
        }
        (max, sum / n as f32)
    }

    #[test]
    #[ignore]
    fn medir() {
        for (name, s) in [
            ("tus ajustes (suavizado 0)", InkSettings { smoothing: 0.0, responsiveness: 0.0, ..Default::default() }),
            ("por defecto (0,1)", InkSettings::default()),
            ("suavizado 0,5", InkSettings { smoothing: 0.5, ..Default::default() }),
        ] {
            let (m, a) = desvio(&s);
            eprintln!("{name}: desvío máx {m:.2} px, medio {a:.2} px");
        }
    }
}

#[cfg(test)]
mod pen_button_tests {
    use super::*;
    use crate::pen::PenSample;

    fn sample(b1: bool, b2: bool) -> PenSample {
        PenSample { x: 0.5, y: 0.5, pressure: 0.5, in_range: true, tip: true, eraser: false, button1: b1, button2: b2, t: 0.0 }
    }

    #[test]
    fn botones_del_lapiz_por_defecto_y_configurables() {
        // Ajustes de antes (sin los botones): abajo = lazo, arriba = goma.
        let mut s: InkSettings = serde_json::from_str("{}").unwrap();
        assert_eq!((s.pen_lower, s.pen_upper), (PenAction::Lasso, PenAction::Eraser));
        assert_eq!(s.pen_action(&sample(false, false)), PenAction::Nothing);
        assert_eq!(s.pen_action(&sample(true, false)), PenAction::Lasso);
        assert_eq!(s.pen_action(&sample(false, true)), PenAction::Eraser);
        // Lejos de la tableta no hay acción.
        assert_eq!(s.pen_action(&PenSample { in_range: false, ..sample(true, false) }), PenAction::Nothing);
        // Se cambian y se guardan.
        s.pen_lower = PenAction::Pan;
        s.pen_upper = PenAction::Cleanup;
        let back: InkSettings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.pen_action(&sample(true, false)), PenAction::Pan);
        assert_eq!(back.pen_action(&sample(false, true)), PenAction::Cleanup);
        assert!(PenAction::Cleanup.is_lasso() && PenAction::Lasso.blocks_tip() && !PenAction::Eraser.blocks_tip());
    }
}
