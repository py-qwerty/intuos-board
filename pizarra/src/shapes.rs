//! Formas: líneas, flechas, rectángulos, elipses… y el reconocimiento de
//! «forma automática» (dibujas a mano, mantienes el lápiz quieto y el trazo
//! se convierte en la figura limpia, como el QuickShape del iPad).
//!
//! Decisión de diseño: una forma NO es un tipo nuevo de elemento. Se guarda
//! como un trazo normal (`Item::Stroke`) con puntos generados, muy juntos y de
//! grosor constante. Así deshacer, la goma, mover, el autoguardado y el PDF
//! funcionan sin tocar nada: para el resto de la app es «un trazo más».
//!
//! El archivo tiene tres partes:
//!
//! ```text
//! 1. Generar figuras   ShapeKind + arrastre (inicio, fin, ⇧, ⌥) → Outline → puntos
//! 2. Reconocer         puntos a mano → Found (recta, elipse, rectángulo…)
//! 3. Detectar la pausa Hold: «el lápiz lleva X segundos quieto»
//! ```
//!
//! Reconocimiento, resumido (ver `recognize`):
//!
//! ```text
//! trazo → remuestrear a 96 puntos equidistantes
//!   ¿casi no se separa de la cuerda inicio-fin?        → recta
//!   ¿acaba cerca de donde empezó?  (cerrado)
//!        esquinas con Douglas-Peucker + rectas ajustadas a cada lado
//!        elipse por mínimos cuadrados (cónica)
//!        gana el que menos error deja                   → elipse / rectángulo /
//!                                                          triángulo / polígono
//!   abierto: ¿asta recta + cabeza a ambos lados?        → flecha
//!            ¿pocos tramos y todos rectos?              → línea quebrada
//!   si nada encaja bien                                 → None (se deja el trazo)
//! ```

use crate::model::{Stroke, StrokePoint};
use eframe::egui::{Pos2, Rect, Vec2, pos2, vec2};
use serde::{Deserialize, Serialize};
use std::f32::consts::{FRAC_PI_2, PI, TAU};

// ===================================================================== 1. generar figuras

/// Figuras de la herramienta «Formas».
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum ShapeKind {
    #[default]
    Line,
    Arrow,
    Rect,
    Ellipse,
    Triangle,
    Diamond,
    Hexagon,
    Star,
}

impl ShapeKind {
    pub const ALL: [ShapeKind; 8] = [
        ShapeKind::Line,
        ShapeKind::Arrow,
        ShapeKind::Rect,
        ShapeKind::Ellipse,
        ShapeKind::Triangle,
        ShapeKind::Diamond,
        ShapeKind::Hexagon,
        ShapeKind::Star,
    ];
    pub fn label(self) -> &'static str {
        match self {
            ShapeKind::Line => "Línea",
            ShapeKind::Arrow => "Flecha",
            ShapeKind::Rect => "Rectángulo",
            ShapeKind::Ellipse => "Elipse",
            ShapeKind::Triangle => "Triángulo",
            ShapeKind::Diamond => "Rombo",
            ShapeKind::Hexagon => "Hexágono",
            ShapeKind::Star => "Estrella",
        }
    }
    /// Línea y flecha van de un punto a otro; el resto se inscribe en una caja.
    fn is_line_like(self) -> bool {
        matches!(self, ShapeKind::Line | ShapeKind::Arrow)
    }
}

/// Teclas que modifican el arrastre.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Mods {
    /// ⇧: figura regular (cuadrado, círculo) o ángulos de 15° en líneas.
    pub shift: bool,
    /// ⌥: el punto donde se empezó es el centro de la figura.
    pub alt: bool,
}

/// Distancia entre los puntos generados, en píxeles de pantalla. Tienen que
/// estar juntos porque la goma y «Mover» buscan los trazos por sus puntos.
pub const SPACING_PX: f32 = 3.0;

/// Las esquinas se marcan con dos puntos pegados a cada lado (a esta distancia,
/// en unidades del mundo). El motor de tinta suaviza la línea entre puntos
/// (Catmull-Rom); con estos «gemelos» la curva no tiene sitio para redondear y
/// la esquina sale viva.
const CORNER_EPS: f32 = 0.03;

/// Contorno de una figura: sus vértices, antes de rellenarlo de puntos.
#[derive(Clone, Debug, PartialEq)]
pub struct Outline {
    pub pts: Vec<Pos2>,
    /// El último punto se une con el primero.
    pub closed: bool,
    /// Curva (elipse): los puntos ya vienen densos y no hay esquinas.
    pub smooth: bool,
}

impl Outline {
    fn open(pts: Vec<Pos2>) -> Self {
        Self { pts, closed: false, smooth: false }
    }
    fn closed(pts: Vec<Pos2>) -> Self {
        Self { pts, closed: true, smooth: false }
    }

    /// Rellena el contorno de puntos separados como mucho `spacing`.
    /// En las figuras cerradas el último punto repite el primero.
    pub fn dense(&self, spacing: f32) -> Vec<Pos2> {
        let mut v = self.pts.clone();
        if self.closed && v.len() > 2 {
            v.push(v[0]);
        }
        if self.smooth || v.len() < 2 {
            return v;
        }
        // Tope de puntos: una figura enorme no debe generar decenas de miles.
        let spacing = spacing.max(path_length(&v) / 1500.0).max(1e-3);
        let mut out = vec![v[0]];
        for w in v.windows(2) {
            let (a, b) = (w[0], w[1]);
            let d = b - a;
            let len = d.length();
            if len < 1e-4 {
                continue;
            }
            let u = d / len;
            let eps = CORNER_EPS.min(len / 4.0);
            out.push(a + u * eps); // gemelo de la esquina de salida
            let n = ((len / spacing).ceil() as usize).max(1);
            for k in 1..n {
                out.push(a + d * (k as f32 / n as f32));
            }
            out.push(b - u * eps); // gemelo de la esquina de llegada
            out.push(b);
        }
        out
    }
}

/// Redondea la dirección de `d` al múltiplo de `step` grados más cercano,
/// sin cambiar su longitud.
fn snap_angle(d: Vec2, step_deg: f32) -> Vec2 {
    let len = d.length();
    if len < 1e-6 {
        return d;
    }
    let step = step_deg.to_radians();
    let a = (d.y.atan2(d.x) / step).round() * step;
    vec2(a.cos(), a.sin()) * len
}

/// Elipse como puntos ya densos. `angle`: giro del eje `rx` (radianes).
fn ellipse_outline(c: Pos2, rx: f32, ry: f32, angle: f32, spacing: f32) -> Outline {
    let n = ((TAU * rx.max(ry) / spacing.max(1e-3)).ceil() as usize).clamp(24, 1500);
    let (s, co) = angle.sin_cos();
    let pts = (0..n)
        .map(|k| {
            let t = TAU * k as f32 / n as f32;
            let (x, y) = (rx * t.cos(), ry * t.sin());
            pos2(c.x + x * co - y * s, c.y + x * s + y * co)
        })
        .collect();
    Outline { pts, closed: true, smooth: true }
}

/// Flecha de `a` a `b` en UN solo trazo: asta hasta la base de la cabeza y
/// luego el triángulo de la cabeza (base → un lado → punta → otro lado → base).
/// Nunca se vuelve sobre los propios pasos, que es lo que le sienta mal al
/// motor de tinta. `px`: cuánto mide un píxel de pantalla en el mundo.
pub fn arrow_outline(a: Pos2, b: Pos2, width: f32, px: f32) -> Outline {
    let d = b - a;
    let len = d.length();
    let head = (10.0 * px + 4.0 * width).min(len * 0.45);
    if len < 1e-3 || head < px {
        return Outline::open(vec![a, b]);
    }
    let u = d / len;
    let n = u.rot90();
    let base = b - u * head;
    let half = head * 0.5;
    Outline::open(vec![a, base, base + n * half, b, base - n * half, base])
}

/// Contorno de la figura `kind` al arrastrar de `a` a `b`.
///
/// - Línea y flecha: de `a` a `b`. Con ⇧, ángulos de 15°. Con ⌥, `a` es el centro.
/// - Resto: inscritas en la caja `a`–`b`. Con ⇧ la caja es cuadrada (cuadrado,
///   círculo…). Con ⌥, `a` es el centro de la caja.
///
/// `width`: grosor del trazo (solo cuenta para el tamaño de la cabeza de la
/// flecha). `px`: tamaño de un píxel de pantalla en unidades del mundo (1/zoom).
pub fn shape_outline(kind: ShapeKind, a: Pos2, b: Pos2, m: Mods, width: f32, px: f32) -> Outline {
    let mut d = b - a;
    if kind.is_line_like() {
        if m.shift {
            d = snap_angle(d, 15.0);
        }
        let (p, q) = if m.alt { (a - d, a + d) } else { (a, a + d) };
        return match kind {
            ShapeKind::Arrow => arrow_outline(p, q, width, px),
            _ => Outline::open(vec![p, q]),
        };
    }
    if m.shift {
        // Caja cuadrada con el lado mayor, respetando hacia dónde se arrastra.
        let s = d.x.abs().max(d.y.abs());
        d = vec2(s.copysign(d.x), s.copysign(d.y));
    }
    let r = if m.alt { Rect::from_two_pos(a - d, a + d) } else { Rect::from_two_pos(a, a + d) };
    // Coordenadas dentro de la caja: (0,0) arriba a la izquierda, (1,1) abajo a la derecha.
    let at = |u: f32, v: f32| pos2(r.min.x + u * r.width(), r.min.y + v * r.height());
    match kind {
        ShapeKind::Ellipse => ellipse_outline(r.center(), r.width() / 2.0, r.height() / 2.0, 0.0, SPACING_PX * px),
        ShapeKind::Triangle => Outline::closed(vec![at(0.5, 0.0), at(1.0, 1.0), at(0.0, 1.0)]),
        ShapeKind::Diamond => Outline::closed(vec![at(0.5, 0.0), at(1.0, 0.5), at(0.5, 1.0), at(0.0, 0.5)]),
        ShapeKind::Hexagon => {
            Outline::closed(vec![at(0.25, 0.0), at(0.75, 0.0), at(1.0, 0.5), at(0.75, 1.0), at(0.25, 1.0), at(0.0, 0.5)])
        }
        ShapeKind::Star => {
            // Diez puntos alternando radio exterior e interior, empezando arriba.
            let raw: Vec<Vec2> = (0..10)
                .map(|k| {
                    let ang = -FRAC_PI_2 + PI / 5.0 * k as f32;
                    let rad = if k % 2 == 0 { 1.0 } else { 0.382 };
                    vec2(ang.cos(), ang.sin()) * rad
                })
                .collect();
            // Se estiran para que toquen los cuatro lados de la caja.
            let (mut lo, mut hi) = (vec2(f32::MAX, f32::MAX), vec2(f32::MIN, f32::MIN));
            for p in &raw {
                lo = lo.min(*p);
                hi = hi.max(*p);
            }
            Outline::closed(raw.iter().map(|p| at((p.x - lo.x) / (hi.x - lo.x), (p.y - lo.y) / (hi.y - lo.y))).collect())
        }
        _ => Outline::closed(vec![at(0.0, 0.0), at(1.0, 0.0), at(1.0, 1.0), at(0.0, 1.0)]),
    }
}

/// Convierte puntos en un trazo de grosor constante (extremos redondos: los
/// pone el motor de tinta al pintar).
pub fn stroke_from(pts: &[Pos2], width: f32, color: [u8; 4], highlighter: bool) -> Stroke {
    Stroke {
        points: pts.iter().map(|p| StrokePoint { x: p.x, y: p.y, w: width }).collect(),
        color,
        highlighter,
        cache: Default::default(),
        parent: None,
    }
}

// ===================================================================== 2. reconocer

/// Lo que se ha reconocido en un trazo hecho a mano.
#[derive(Clone, Debug, PartialEq)]
pub enum Found {
    Line { a: Pos2, b: Pos2 },
    Arrow { a: Pos2, b: Pos2 },
    /// `rx` es el radio a lo largo de `angle` (radianes); `ry`, el perpendicular.
    Ellipse { c: Pos2, rx: f32, ry: f32, angle: f32 },
    Rect { corners: [Pos2; 4] },
    Triangle { corners: [Pos2; 3] },
    /// Línea quebrada (abierta) o polígono cualquiera (cerrado).
    Polyline { pts: Vec<Pos2>, closed: bool },
}

impl Found {
    /// Contorno limpio de la figura reconocida.
    pub fn outline(&self, width: f32, px: f32) -> Outline {
        match self {
            Found::Line { a, b } => Outline::open(vec![*a, *b]),
            Found::Arrow { a, b } => arrow_outline(*a, *b, width, px),
            Found::Ellipse { c, rx, ry, angle } => ellipse_outline(*c, *rx, *ry, *angle, SPACING_PX * px),
            Found::Rect { corners } => Outline::closed(corners.to_vec()),
            Found::Triangle { corners } => Outline::closed(corners.to_vec()),
            Found::Polyline { pts, closed } => Outline { pts: pts.clone(), closed: *closed, smooth: false },
        }
    }
}

/// Nº de puntos a los que se remuestrea el trazo antes de analizarlo.
/// Con un número fijo el coste no depende de lo largo que sea el trazo.
const N: usize = 96;

/// Umbrales del reconocimiento. Casi todos son proporciones (no píxeles), así
/// que da igual el tamaño de la figura o el zoom.
struct Limits {
    /// Recta: desviación máxima respecto a la cuerda / longitud de la cuerda.
    line_dev: f32,
    /// Cerrado: distancia inicio-fin / longitud del trazo.
    closed_gap: f32,
    /// Elipse: error medio (distancia a la elipse) / diagonal de la caja.
    ellipse_err: f32,
    /// Lado de polígono: desviación máxima respecto a su recta / longitud del lado.
    edge_dev: f32,
    /// Lado de polígono: cuánto puede girar por el camino (grados).
    edge_bend: f32,
    /// Esquina: cuánto puede quedar el trazo por dentro de la esquina ideal /
    /// longitud del lado más corto que llega a ella.
    corner_cut: f32,
    /// Polígono entero: error medio / diagonal.
    poly_err: f32,
    /// Rectángulo: cuánto puede apartarse cada ángulo de 90° (grados).
    right_angle: f32,
    /// Tamaños mínimos (unidades del mundo).
    min_len: f32,
    min_line: f32,
    min_closed: f32,
    /// Modo exigente («enderezar al soltar»): solo recta, elipse, rectángulo y triángulo.
    strict: bool,
}

impl Limits {
    /// `tol` 0..1: 0 = muy exigente, 1 = muy permisivo.
    fn new(tol: f32, strict: bool, px: f32) -> Self {
        let t = tol.clamp(0.0, 1.0);
        let mix = |a: f32, b: f32| a + (b - a) * t;
        if strict {
            // Al soltar nadie ha pedido una figura: solo se aplica si el
            // parecido es muy bueno y el trazo es grande (no una letra).
            Self {
                line_dev: mix(0.015, 0.04),
                closed_gap: mix(0.06, 0.14),
                ellipse_err: mix(0.006, 0.016),
                edge_dev: mix(0.02, 0.045),
                edge_bend: mix(5.0, 10.0),
                corner_cut: mix(0.05, 0.10),
                poly_err: 0.02,
                right_angle: mix(6.0, 14.0),
                min_len: 60.0 * px,
                min_line: 80.0 * px,
                min_closed: 60.0 * px,
                strict,
            }
        } else {
            Self {
                line_dev: mix(0.04, 0.12),
                closed_gap: mix(0.12, 0.24),
                ellipse_err: mix(0.012, 0.03),
                edge_dev: mix(0.03, 0.08),
                edge_bend: mix(8.0, 18.0),
                corner_cut: mix(0.08, 0.16),
                poly_err: 0.03,
                right_angle: mix(12.0, 28.0),
                min_len: 24.0 * px,
                min_line: 24.0 * px,
                min_closed: 24.0 * px,
                strict,
            }
        }
    }
}

/// Intenta reconocer una figura en un trazo.
///
/// - `raw`: puntos del trazo (mundo), en el orden en que se dibujaron.
/// - `tol`: tolerancia 0..1 (ajuste del usuario).
/// - `strict`: modo exigente (para «enderezar al soltar»).
/// - `px`: tamaño de un píxel de pantalla en el mundo (1/zoom); solo se usa
///   para los tamaños mínimos.
///
/// Devuelve `None` si nada encaja bien: mejor dejar el trazo como está que
/// inventarse una figura.
pub fn recognize(raw: &[Pos2], tol: f32, strict: bool, px: f32) -> Option<Found> {
    let lim = Limits::new(tol, strict, px);

    // Quitar puntos repetidos (el lápiz quieto manda muchos casi iguales).
    let mut clean: Vec<Pos2> = Vec::with_capacity(raw.len());
    for p in raw {
        if clean.last().is_none_or(|l| (*p - *l).length() > 0.25 * px) {
            clean.push(*p);
        }
    }
    if clean.len() < 2 {
        return None;
    }
    let len = path_length(&clean);
    if len < lim.min_len {
        return None;
    }
    let pts = resample(&clean, N);
    let (a, b) = (pts[0], pts[N - 1]);
    let diag = bbox(&pts).size().length();
    let chord = (b - a).length();

    // --- Recta: el trazo no se separa de la cuerda y no vuelve hacia atrás.
    if chord > 1e-3 {
        let u = (b - a) / chord;
        let max_dev = pts.iter().map(|p| cross(*p - a, u).abs()).fold(0.0, f32::max);
        // «Marcha atrás»: lo que retrocede a lo largo de la cuerda. Un garabato
        // de ida y vuelta sobre una misma línea no se separa de ella, pero
        // retrocede mucho.
        let back: f32 = pts.windows(2).map(|w| (-(w[1] - w[0]).dot(u)).max(0.0)).sum();
        if max_dev <= lim.line_dev * chord && back <= 0.08 * chord {
            if chord < lim.min_line {
                return None;
            }
            return Some(Found::Line { a, b: snap_to_axis(a, b) });
        }
    }

    // --- Cerrado: acaba cerca de donde empezó.
    if chord <= lim.closed_gap * len {
        if diag < lim.min_closed {
            return None;
        }
        return closed_shape(&pts, diag, &lim);
    }
    if lim.strict {
        return None;
    }
    open_shape(&pts, diag, &lim)
}

/// Recta casi horizontal o casi vertical (menos de 3°): se deja exacta.
fn snap_to_axis(a: Pos2, b: Pos2) -> Pos2 {
    const DEG: f32 = 3.0;
    let d = b - a;
    let ang = d.y.atan2(d.x).to_degrees();
    let near = |target: f32| (ang - target).abs() < DEG || (ang - target).abs() > 360.0 - DEG;
    if near(0.0) || near(180.0) || near(-180.0) {
        pos2(b.x, a.y)
    } else if near(90.0) || near(-90.0) {
        pos2(a.x, b.y)
    } else {
        b
    }
}

/// Figuras cerradas: se prueban la elipse y el polígono y gana el mejor.
fn closed_shape(pts: &[Pos2], diag: f32, lim: &Limits) -> Option<Found> {
    let ell = fit_ellipse(pts).filter(|e| e.mean <= lim.ellipse_err * diag && e.max <= 4.0 * lim.ellipse_err * diag);
    let ell_err = ell.as_ref().map_or(f32::MAX, |e| e.mean);

    // El polígono solo gana si explica el trazo mejor que la elipse.
    let poly = polygon_candidate(pts, diag, lim).filter(|(_, err)| *err <= ell_err);
    poly.and_then(|(corners, _)| classify_polygon(corners, lim)).or_else(|| ell.map(|e| e.regularized()))
}

/// Esquinas de un trazo cerrado + error medio del polígono que forman.
/// `None` si no parece un polígono de 3 a 8 lados rectos.
fn polygon_candidate(pts: &[Pos2], diag: f32, lim: &Limits) -> Option<(Vec<Pos2>, f32)> {
    let n = pts.len();
    // Se empieza a recorrer por el punto más alejado del centro: seguro que es
    // una esquina (el trazo a mano suele empezar a mitad de un lado).
    let c = centroid(pts);
    let start = (0..n).max_by(|&i, &j| (pts[i] - c).length_sq().total_cmp(&(pts[j] - c).length_sq()))?;
    let mut lp: Vec<Pos2> = (0..n).map(|i| pts[(start + i) % n]).collect();
    lp.push(lp[0]);

    // Douglas-Peucker: se queda con los puntos que más se salen de la línea.
    let idx = rdp(&lp, 0.06 * diag);
    let mut v: Vec<usize> = idx[..idx.len() - 1].to_vec();
    clean_corners(&lp[..n], &mut v, diag, true);
    let m = v.len();
    if !(3..=8).contains(&m) {
        return None;
    }

    // Recta ajustada a cada lado (sin los extremos, donde la mano redondea).
    // Cuánto gira el trazo en cada esquina (180° − ángulo interior).
    let turn: Vec<f32> = (0..m).map(|i| 180.0 - angle_at(lp[v[(i + m - 1) % m]], lp[v[i]], lp[v[(i + 1) % m]])).collect();
    let mut lines = Vec::with_capacity(m);
    for i in 0..m {
        let (from, to) = (v[i], v[(i + 1) % m]);
        let count = (to + n - from) % n;
        let edge: Vec<Pos2> = (0..=count).map(|k| lp[(from + k) % n]).collect();
        let fit = fit_edge(&edge);
        let edge_len = (lp[to] - lp[from]).length();
        if !fit.is_straight(edge_len, turn[i].min(turn[(i + 1) % m]), lim) {
            return None; // un lado curvo: no es un polígono
        }
        lines.push(fit.line);
    }

    // Cada esquina, donde se cortan las rectas de sus dos lados: así la
    // esquina sale en su sitio aunque a mano se haya redondeado.
    let corners: Vec<Pos2> = (0..m)
        .map(|i| {
            let drawn = lp[v[i]];
            let (p1, d1) = lines[(i + m - 1) % m];
            let (p2, d2) = lines[i];
            intersect(p1, d1, p2, d2).filter(|q| (*q - drawn).length() < 0.2 * diag).unwrap_or(drawn)
        })
        .collect();

    if !corners_are_sharp(pts, &corners, true, lim) {
        return None;
    }
    let err = pts.iter().map(|p| dist_to_polygon(*p, &corners, true)).sum::<f32>() / n as f32;
    (err <= lim.poly_err * diag).then_some((corners, err))
}

/// ¿Las esquinas son esquinas de verdad? En cada una se mira cuánto «ataja» el
/// trazo por dentro. A mano una esquina se redondea un poco; en una curva
/// amplia (el lomo de una «S») el trazo pasa muy lejos de donde se cortarían
/// las dos rectas, y entonces no es una quebrada sino una curva.
fn corners_are_sharp(pts: &[Pos2], corners: &[Pos2], closed: bool, lim: &Limits) -> bool {
    let m = corners.len();
    let range = if closed { 0..m } else { 1..m - 1 };
    range.into_iter().all(|i| {
        let (prev, c, next) = (corners[(i + m - 1) % m], corners[i], corners[(i + 1) % m]);
        let cut = pts.iter().map(|p| (*p - c).length()).fold(f32::MAX, f32::min);
        cut <= lim.corner_cut * (c - prev).length().min((next - c).length())
    })
}

/// Decide qué polígono es según el nº de esquinas y sus ángulos.
fn classify_polygon(corners: Vec<Pos2>, lim: &Limits) -> Option<Found> {
    let m = corners.len();
    match m {
        3 => Some(Found::Triangle { corners: [corners[0], corners[1], corners[2]] }),
        4 => {
            let right = (0..4).all(|i| (angle_at(corners[(i + 3) % 4], corners[i], corners[(i + 1) % 4]) - 90.0).abs() <= lim.right_angle);
            if right {
                Some(Found::Rect { corners: regular_rect(&corners) })
            } else if lim.strict {
                None
            } else {
                Some(Found::Polyline { pts: corners, closed: true })
            }
        }
        _ if lim.strict => None,
        _ => Some(Found::Polyline { pts: corners, closed: true }),
    }
}

/// Rectángulo perfecto (cuatro ángulos de 90°) a partir de cuatro esquinas
/// aproximadas. Si está casi derecho (menos de 8°) se alinea con los ejes.
fn regular_rect(q: &[Pos2]) -> [Pos2; 4] {
    // Giro medio de los lados. Los cuatro lados apuntan a direcciones que
    // difieren en 90°, así que se promedia el ángulo multiplicado por 4.
    let (mut s, mut c) = (0.0, 0.0);
    for i in 0..4 {
        let e = q[(i + 1) % 4] - q[i];
        let a = 4.0 * e.y.atan2(e.x);
        s += e.length() * a.sin();
        c += e.length() * a.cos();
    }
    let mut phi = s.atan2(c) / 4.0;
    if phi.abs() < 8.0_f32.to_radians() {
        phi = 0.0;
    }
    let u = vec2(phi.cos(), phi.sin());
    let v = u.rot90();
    let center = centroid(q);
    let mut hw = q.iter().map(|p| (*p - center).dot(u).abs()).sum::<f32>() / 4.0;
    let mut hh = q.iter().map(|p| (*p - center).dot(v).abs()).sum::<f32>() / 4.0;
    // Casi cuadrado → cuadrado.
    if hw.min(hh) / hw.max(hh).max(1e-6) > 0.93 {
        hw = (hw + hh) / 2.0;
        hh = hw;
    }
    [center - u * hw - v * hh, center + u * hw - v * hh, center + u * hw + v * hh, center - u * hw + v * hh]
}

/// Figuras abiertas: flecha o línea quebrada.
fn open_shape(pts: &[Pos2], diag: f32, lim: &Limits) -> Option<Found> {
    if let Some(arrow) = try_arrow(pts, lim) {
        return Some(arrow);
    }
    let mut v = rdp(pts, 0.05 * diag);
    clean_corners(pts, &mut v, diag, false);
    let m = v.len();
    // 2 vértices = una sola curva suave (ya se descartó que fuera recta).
    if !(3..=8).contains(&m) {
        return None;
    }
    // Giro en cada esquina interior; los extremos no tienen (no limitan).
    let turn = |i: usize| if i == 0 || i == m - 1 { f32::MAX } else { 180.0 - angle_at(pts[v[i - 1]], pts[v[i]], pts[v[i + 1]]) };
    let mut lines = Vec::with_capacity(m - 1);
    for i in 0..m - 1 {
        let fit = fit_edge(&pts[v[i]..=v[i + 1]]);
        let edge_len = (pts[v[i + 1]] - pts[v[i]]).length();
        if !fit.is_straight(edge_len, turn(i).min(turn(i + 1)), lim) {
            return None; // tramo curvo
        }
        lines.push(fit.line);
    }
    let mut out = vec![pts[v[0]]];
    for i in 1..m - 1 {
        let drawn = pts[v[i]];
        let (p1, d1) = lines[i - 1];
        let (p2, d2) = lines[i];
        out.push(intersect(p1, d1, p2, d2).filter(|q| (*q - drawn).length() < 0.2 * diag).unwrap_or(drawn));
    }
    out.push(pts[v[m - 1]]);
    corners_are_sharp(pts, &out, false, lim).then_some(Found::Polyline { pts: out, closed: false })
}

/// Flecha dibujada de un tirón: asta recta hasta la punta y luego la cabeza
/// (un trocito hacia atrás a cada lado del asta).
fn try_arrow(pts: &[Pos2], lim: &Limits) -> Option<Found> {
    let a = pts[0];
    // La punta es el punto más alejado del inicio. Al dibujar la cabeza se
    // vuelve a pasar por ella, así que se toma la PRIMERA vez que se llega
    // (el máximo del primer tramo que está a menos de un 3 % del récord).
    let far = pts.iter().map(|p| (*p - a).length()).fold(0.0, f32::max);
    let first = pts.iter().position(|p| (*p - a).length() >= 0.97 * far)?;
    let run = pts[first..].iter().take_while(|p| (**p - a).length() >= 0.97 * far).count();
    let tip_i = (first..first + run).max_by(|&i, &j| (pts[i] - a).length_sq().total_cmp(&(pts[j] - a).length_sq()))?;
    let tip = pts[tip_i];
    let shaft = (tip - a).length();
    if shaft < lim.min_line || tip_i + 4 > pts.len() {
        return None;
    }
    let u = (tip - a) / shaft;
    // Asta recta y sin retrocesos.
    let dev = pts[..=tip_i].iter().map(|p| cross(*p - a, u).abs()).fold(0.0, f32::max);
    let back: f32 = pts[..=tip_i].windows(2).map(|w| (-(w[1] - w[0]).dot(u)).max(0.0)).sum();
    if dev > lim.line_dev * shaft || back > 0.08 * shaft {
        return None;
    }
    // Cabeza: corta, pegada a la punta y con algo a cada lado del asta.
    let head = &pts[tip_i..];
    let head_len = path_length(head);
    if !(0.12 * shaft..=0.9 * shaft).contains(&head_len) {
        return None;
    }
    if head.iter().any(|p| (*p - tip).length() > 0.45 * shaft) {
        return None;
    }
    let side = |p: &Pos2| cross(*p - a, u);
    let left = head.iter().map(side).fold(0.0, f32::max);
    let right = head.iter().map(side).fold(0.0, f32::min);
    (left > 0.04 * shaft && right < -0.04 * shaft).then_some(Found::Arrow { a, b: tip })
}

// --------------------------------------------------------------------- elipse

struct EllipseFit {
    c: Pos2,
    /// Radio a lo largo de `angle` y radio perpendicular.
    rx: f32,
    ry: f32,
    angle: f32,
    /// Distancia media y máxima de los puntos a la elipse.
    mean: f32,
    max: f32,
}

impl EllipseFit {
    /// Casi redonda → círculo; casi derecha (menos de 8°) → ejes rectos.
    fn regularized(self) -> Found {
        let (mut rx, mut ry, mut angle) = (self.rx, self.ry, self.angle);
        if rx.min(ry) / rx.max(ry) >= 0.88 {
            rx = (rx + ry) / 2.0;
            ry = rx;
            angle = 0.0;
        } else {
            let quarter = (angle / FRAC_PI_2).round() * FRAC_PI_2;
            if (angle - quarter).abs() < 8.0_f32.to_radians() {
                angle = quarter;
            }
        }
        Found::Ellipse { c: self.c, rx, ry, angle }
    }
}

/// Ajusta una elipse por mínimos cuadrados.
///
/// Toda cónica se escribe `A·x² + B·xy + C·y² + D·x + E·y = 1`. Cada punto del
/// trazo da una ecuación con 5 incógnitas (A…E); con 96 puntos sobran
/// ecuaciones, así que se busca la solución que menos error deja (ecuaciones
/// normales, un sistema de 5×5). Si lo que sale no es una elipse (B² − 4AC ≥ 0
/// sería una hipérbola o una parábola) se devuelve `None`.
fn fit_ellipse(pts: &[Pos2]) -> Option<EllipseFit> {
    // Se centra y se escala a tamaño ~1 para que los números sean manejables.
    let c0 = centroid(pts);
    let scale = (bbox(pts).size().length() / 2.0).max(1e-6);
    let mut m = [[0.0f64; 6]; 5]; // matriz aumentada [M | y]
    for p in pts {
        let (x, y) = (((p.x - c0.x) / scale) as f64, ((p.y - c0.y) / scale) as f64);
        let f = [x * x, x * y, y * y, x, y];
        for i in 0..5 {
            for j in 0..5 {
                m[i][j] += f[i] * f[j];
            }
            m[i][5] += f[i];
        }
    }
    let [a, b, c, d, e] = solve5(m)?;
    if b * b - 4.0 * a * c >= 0.0 {
        return None;
    }
    // Centro: donde se anula el gradiente de la cónica.
    let det = 4.0 * a * c - b * b;
    let (x0, y0) = ((b * e - 2.0 * c * d) / det, (b * d - 2.0 * a * e) / det);
    // Con el origen en el centro queda A·x² + B·xy + C·y² = k.
    let k = 1.0 - (a * x0 * x0 + b * x0 * y0 + c * y0 * y0 + d * x0 + e * y0);
    // Ejes: autovalores de [[A, B/2], [B/2, C]]. El radio es √(k/λ).
    let mid = (a + c) / 2.0;
    let half = (((a - c) / 2.0).powi(2) + (b / 2.0).powi(2)).sqrt();
    let (l_big, l_small) = (mid + half, mid - half);
    if k <= 0.0 || l_small <= 0.0 {
        return None;
    }
    // El autovalor grande corresponde al eje CORTO, que apunta hacia `angle`.
    let angle = 0.5 * b.atan2(a - c);
    let rx = (k / l_big).sqrt() as f32 * scale;
    let ry = (k / l_small).sqrt() as f32 * scale;
    let center = pos2(c0.x + x0 as f32 * scale, c0.y + y0 as f32 * scale);
    let angle = angle as f32;
    if !rx.is_finite() || !ry.is_finite() || rx.min(ry) / rx.max(ry) < 0.12 {
        return None; // degenerada o tan aplastada que es casi una raya
    }

    // Error: distancia (aproximada, a lo largo del radio) de cada punto a la elipse.
    let (s, co) = angle.sin_cos();
    let (mut sum, mut max) = (0.0, 0.0f32);
    for p in pts {
        let d = *p - center;
        let (x, y) = (d.x * co + d.y * s, -d.x * s + d.y * co);
        let rho = ((x / rx).powi(2) + (y / ry).powi(2)).sqrt();
        let err = if rho > 1e-6 { (1.0 - 1.0 / rho).abs() * d.length() } else { rx.min(ry) };
        sum += err;
        max = max.max(err);
    }
    Some(EllipseFit { c: center, rx, ry, angle, mean: sum / pts.len() as f32, max })
}

/// Resuelve un sistema lineal de 5×5 por eliminación de Gauss con pivote.
fn solve5(mut m: [[f64; 6]; 5]) -> Option<[f64; 5]> {
    for col in 0..5 {
        let piv = (col..5).max_by(|&i, &j| m[i][col].abs().total_cmp(&m[j][col].abs()))?;
        if m[piv][col].abs() < 1e-12 {
            return None;
        }
        m.swap(col, piv);
        for row in 0..5 {
            if row != col {
                let f = m[row][col] / m[col][col];
                for k in col..6 {
                    m[row][k] -= f * m[col][k];
                }
            }
        }
    }
    Some([0, 1, 2, 3, 4].map(|i| m[i][5] / m[i][i]))
}

// --------------------------------------------------------------------- utilidades de geometría

fn cross(a: Vec2, b: Vec2) -> f32 {
    a.x * b.y - a.y * b.x
}

fn path_length(pts: &[Pos2]) -> f32 {
    pts.windows(2).map(|w| (w[1] - w[0]).length()).sum()
}

fn centroid(pts: &[Pos2]) -> Pos2 {
    let s = pts.iter().fold(Vec2::ZERO, |acc, p| acc + p.to_vec2());
    (s / pts.len().max(1) as f32).to_pos2()
}

fn bbox(pts: &[Pos2]) -> Rect {
    let mut r = Rect::NOTHING;
    for p in pts {
        r.extend_with(*p);
    }
    r
}

/// `n` puntos repartidos a distancias iguales a lo largo del trazo. Así un
/// tramo dibujado despacio (muchas muestras) no pesa más que uno rápido.
fn resample(pts: &[Pos2], n: usize) -> Vec<Pos2> {
    let total = path_length(pts);
    let step = total / (n - 1) as f32;
    let mut out = Vec::with_capacity(n);
    out.push(pts[0]);
    let mut walked = 0.0; // distancia recorrida hasta pts[i]
    let mut next = step; // distancia a la que toca el siguiente punto
    for w in pts.windows(2) {
        let seg = (w[1] - w[0]).length();
        while out.len() < n - 1 && seg > 0.0 && next <= walked + seg {
            out.push(w[0] + (w[1] - w[0]) * ((next - walked) / seg));
            next += step;
        }
        walked += seg;
    }
    while out.len() < n {
        out.push(*pts.last().unwrap());
    }
    out
}

fn dist_to_segment(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let d = b - a;
    let l2 = d.length_sq();
    if l2 < 1e-12 {
        return (p - a).length();
    }
    let t = ((p - a).dot(d) / l2).clamp(0.0, 1.0);
    (p - (a + d * t)).length()
}

fn dist_to_polygon(p: Pos2, v: &[Pos2], closed: bool) -> f32 {
    let m = v.len();
    let edges = if closed { m } else { m - 1 };
    (0..edges).map(|i| dist_to_segment(p, v[i], v[(i + 1) % m])).fold(f32::MAX, f32::min)
}

/// Douglas-Peucker: simplifica una línea quedándose con los puntos que se
/// apartan más de `eps` de la línea simplificada. Lo que queda son las
/// «esquinas» del trazo. Devuelve los índices (siempre incluye los extremos).
fn rdp(pts: &[Pos2], eps: f32) -> Vec<usize> {
    let n = pts.len();
    let mut keep = vec![false; n];
    keep[0] = true;
    keep[n - 1] = true;
    let mut stack = vec![(0usize, n - 1)];
    while let Some((i, j)) = stack.pop() {
        if j <= i + 1 {
            continue;
        }
        let (mut best, mut far) = (i, 0.0);
        for k in i + 1..j {
            let d = dist_to_segment(pts[k], pts[i], pts[j]);
            if d > far {
                far = d;
                best = k;
            }
        }
        if far > eps {
            keep[best] = true;
            stack.push((i, best));
            stack.push((best, j));
        }
    }
    (0..n).filter(|&k| keep[k]).collect()
}

/// Ángulo interior en el vértice `v` (grados, 0..180). 180 = sigue recto.
fn angle_at(prev: Pos2, v: Pos2, next: Pos2) -> f32 {
    let (a, b) = (prev - v, next - v);
    let den = a.length() * b.length();
    if den < 1e-9 {
        return 180.0;
    }
    (a.dot(b) / den).clamp(-1.0, 1.0).acos().to_degrees()
}

/// Limpia la lista de esquinas: junta las que están pegadas (una esquina
/// redondeada a mano da dos) y quita las que apenas giran (no son esquinas).
/// En un trazo abierto los dos extremos no se tocan nunca.
fn clean_corners(pts: &[Pos2], v: &mut Vec<usize>, diag: f32, closed: bool) {
    const FLAT: f32 = 150.0;
    let near = if closed { 0.1 } else { 0.08 } * diag;
    loop {
        let m = v.len();
        if m < 3 {
            return;
        }
        let at = |i: usize| pts[v[i % m]];
        // En abierto, los extremos (0 y m-1) no tienen ángulo: valen 0 para que
        // nunca sean «el más plano» ni se quiten.
        let angle = |i: usize| -> f32 {
            if !closed && (i == 0 || i == m - 1) { 0.0 } else { angle_at(at(i + m - 1), at(i), at(i + 1)) }
        };
        let pairs = if closed { m } else { m - 1 };
        let mut remove = None;
        for i in 0..pairs {
            let j = (i + 1) % m;
            if (at(i) - at(j)).length() < near {
                // De las dos, sobra la que menos gira.
                remove = Some(if angle(i) > angle(j) { i } else { j });
                break;
            }
        }
        if remove.is_none() {
            remove = (0..m).find(|&i| angle(i) > FLAT);
        }
        match remove {
            Some(i) => {
                v.remove(i);
            }
            None => return,
        }
    }
}

/// Recta que mejor pasa por unos puntos (mínimos cuadrados «totales»: mide la
/// distancia perpendicular, vale igual para rectas verticales).
/// Devuelve (un punto de la recta, su dirección).
fn fit_line(pts: &[Pos2]) -> (Pos2, Vec2) {
    let c = centroid(pts);
    let (mut sxx, mut syy, mut sxy) = (0.0, 0.0, 0.0);
    for p in pts {
        let d = *p - c;
        sxx += d.x * d.x;
        syy += d.y * d.y;
        sxy += d.x * d.y;
    }
    let a = 0.5 * (2.0 * sxy).atan2(sxx - syy);
    (c, vec2(a.cos(), a.sin()))
}

/// Un lado de polígono: su recta y cuánto se parece el trazo a ella.
struct EdgeFit {
    /// Recta ajustada (punto + dirección).
    line: (Pos2, Vec2),
    /// Separación máxima de los puntos respecto a la recta.
    dev: f32,
    /// Cuánto gira el trazo entre la primera y la segunda mitad del lado (grados).
    bend: f32,
}

impl EdgeFit {
    /// ¿Es un lado recto? Dos pruebas:
    /// 1. No se separa de su recta (barriga).
    /// 2. No va girando por el camino. `turn` es lo que gira el trazo en la
    ///    esquina más suave de sus dos extremos: en un polígono de verdad el
    ///    giro está en las esquinas; en un arco está repartido, y los «lados»
    ///    giran una buena parte de lo que giran las «esquinas» (medido, entre
    ///    un 25 y un 35 %). Por eso al lado se le permite girar, como mucho,
    ///    un 15 % de lo que gira su esquina (con un mínimo de 5° para el pulso).
    fn is_straight(&self, edge_len: f32, turn: f32, lim: &Limits) -> bool {
        self.dev <= lim.edge_dev * edge_len && self.bend <= lim.edge_bend.min(0.15 * turn).max(5.0)
    }
}

/// Ajusta una recta a un lado. Se ignora el 15 % de cada extremo: ahí la mano
/// redondea la esquina y no cuenta como «curvo».
fn fit_edge(edge: &[Pos2]) -> EdgeFit {
    let skip = (edge.len() as f32 * 0.15).ceil() as usize;
    let mid = if edge.len() >= 2 * skip + 3 { &edge[skip..edge.len() - skip] } else { edge };
    if mid.len() < 3 {
        let d = *edge.last().unwrap() - edge[0];
        let dir = if d.length() > 1e-6 { d.normalized() } else { Vec2::X };
        return EdgeFit { line: (edge[0], dir), dev: 0.0, bend: 0.0 };
    }
    let (c, dir) = fit_line(mid);
    let dev = mid.iter().map(|p| cross(*p - c, dir).abs()).fold(0.0, f32::max);
    // Giro: dirección de la primera mitad contra la de la segunda. Con pocos
    // puntos la medida es puro ruido y no se usa.
    let bend = if mid.len() >= 8 {
        let (_, d1) = fit_line(&mid[..mid.len() / 2]);
        let (_, d2) = fit_line(&mid[mid.len() / 2..]);
        // Las direcciones no tienen sentido (da igual ±): ángulo entre rectas.
        cross(d1, d2).abs().clamp(0.0, 1.0).asin().to_degrees()
    } else {
        0.0
    };
    EdgeFit { line: (c, dir), dev, bend }
}

/// Punto donde se cortan dos rectas (punto + dirección). `None` si son paralelas.
fn intersect(p1: Pos2, d1: Vec2, p2: Pos2, d2: Vec2) -> Option<Pos2> {
    let den = cross(d1, d2);
    if den.abs() < 1e-4 {
        return None;
    }
    let t = cross(p2 - p1, d2) / den;
    Some(p1 + d1 * t)
}

/// Reconoce el trazo y, si encaja, devuelve la figura y sus puntos nuevos.
/// El grosor es la media del trazo original (constante: extremos redondos).
pub fn snap_stroke(points: &[StrokePoint], zoom: f32, tol: f32, strict: bool) -> Option<(Found, Vec<StrokePoint>)> {
    if points.is_empty() {
        return None;
    }
    let px = 1.0 / zoom.max(1e-4);
    let raw: Vec<Pos2> = points.iter().map(|p| pos2(p.x, p.y)).collect();
    let found = recognize(&raw, tol, strict, px)?;
    let w = points.iter().map(|p| p.w).sum::<f32>() / points.len() as f32;
    let pts = found.outline(w, px).dense(SPACING_PX * px);
    Some((found, pts.into_iter().map(|p| StrokePoint { x: p.x, y: p.y, w }).collect()))
}

// ===================================================================== 3. detectar la pausa

/// Cuánto puede temblar el lápiz (píxeles de pantalla) y seguir contando como «quieto».
pub const HOLD_RADIUS: f32 = 5.0;

/// Detecta que el lápiz lleva un rato quieto.
///
/// Guarda un «ancla» (posición + hora). Mientras el lápiz no se aleje del
/// ancla más de un radio, el reloj corre; si se aleja, el ancla se mueve allí y
/// el reloj vuelve a cero.
#[derive(Default)]
pub struct Hold {
    anchor: Option<(Pos2, f64)>,
    /// Ya avisó en esta pausa (para no repetir en cada frame).
    fired: bool,
}

impl Hold {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Llamar una vez por frame con la posición actual (pantalla) y la hora.
    /// Devuelve `true` UNA sola vez, cuando la pausa llega a `secs`.
    pub fn update(&mut self, p: Pos2, t: f64, secs: f32, radius: f32) -> bool {
        match self.anchor {
            Some((a, t0)) if (p - a).length() <= radius => {
                if !self.fired && t - t0 >= secs as f64 {
                    self.fired = true;
                    return true;
                }
                false
            }
            _ => {
                self.anchor = Some((p, t));
                self.fired = false;
                false
            }
        }
    }
}

// ===================================================================== tests

#[cfg(test)]
mod tests {
    use super::*;

    // ----------------------------------------------------------------- «mano» sintética

    /// Puntos cada ~2 px a lo largo de una línea quebrada.
    fn walk(v: &[Pos2]) -> Vec<Pos2> {
        let mut out = vec![v[0]];
        for w in v.windows(2) {
            let n = ((w[1] - w[0]).length() / 2.0).ceil().max(1.0) as usize;
            for k in 1..=n {
                out.push(w[0] + (w[1] - w[0]) * (k as f32 / n as f32));
            }
        }
        out
    }

    /// Redondea las esquinas como hace la mano: media móvil de ±`r` puntos.
    fn round_corners(p: &[Pos2], r: usize) -> Vec<Pos2> {
        (0..p.len())
            .map(|i| {
                let (lo, hi) = (i.saturating_sub(r), (i + r).min(p.len() - 1));
                centroid(&p[lo..=hi])
            })
            .collect()
    }

    /// Pulso: una ondulación lenta de `amp` píxeles + un temblor fino (siempre
    /// el mismo: generador congruencial, sin azar de verdad).
    fn shaky(p: &[Pos2], amp: f32) -> Vec<Pos2> {
        let mut k: u32 = 12345;
        p.iter()
            .enumerate()
            .map(|(i, q)| {
                k = k.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                let jx = ((k >> 16) % 100) as f32 / 100.0 - 0.5;
                k = k.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                let jy = ((k >> 16) % 100) as f32 / 100.0 - 0.5;
                let t = i as f32;
                pos2(q.x + amp * (t * 0.07).sin() + jx * 0.8, q.y + amp * (t * 0.05 + 1.0).cos() + jy * 0.8)
            })
            .collect()
    }

    fn circle_pts(c: Pos2, rx: f32, ry: f32, rot: f32, from: f32, to: f32) -> Vec<Pos2> {
        let n = 200;
        (0..=n)
            .map(|k| {
                let t = from + (to - from) * k as f32 / n as f32;
                let (x, y) = (rx * t.cos(), ry * t.sin());
                pos2(c.x + x * rot.cos() - y * rot.sin(), c.y + x * rot.sin() + y * rot.cos())
            })
            .collect()
    }

    fn near(a: Pos2, b: Pos2, tol: f32) -> bool {
        (a - b).length() <= tol
    }

    // ----------------------------------------------------------------- reconocimiento

    #[test]
    fn noisy_line_is_a_line() {
        let hand = shaky(&walk(&[pos2(100.0, 100.0), pos2(420.0, 190.0)]), 3.0);
        let Some(Found::Line { a, b }) = recognize(&hand, 0.5, false, 1.0) else { panic!("no es recta") };
        assert!(near(a, pos2(100.0, 100.0), 6.0), "{a:?}");
        assert!(near(b, pos2(420.0, 190.0), 6.0), "{b:?}");
    }

    #[test]
    fn almost_horizontal_line_becomes_horizontal() {
        let hand = shaky(&walk(&[pos2(50.0, 200.0), pos2(450.0, 206.0)]), 2.0);
        let Some(Found::Line { a, b }) = recognize(&hand, 0.5, false, 1.0) else { panic!("no es recta") };
        assert_eq!(a.y, b.y);
    }

    #[test]
    fn noisy_circle_is_a_circle_with_right_center_and_radius() {
        // Círculo a mano: tembloroso, y se pasa un poco del punto de partida.
        let hand = shaky(&circle_pts(pos2(300.0, 200.0), 80.0, 80.0, 0.0, 0.3, 0.3 + TAU * 1.04), 2.0);
        let Some(Found::Ellipse { c, rx, ry, .. }) = recognize(&hand, 0.5, false, 1.0) else { panic!("no es elipse") };
        assert!(near(c, pos2(300.0, 200.0), 4.0), "centro {c:?}");
        assert!((rx - 80.0).abs() < 4.0 && (ry - 80.0).abs() < 4.0, "radios {rx} {ry}");
        assert_eq!(rx, ry, "casi redondo → círculo exacto");
    }

    #[test]
    fn tilted_ellipse_keeps_axes_and_angle() {
        let rot = 30.0_f32.to_radians();
        let hand = shaky(&circle_pts(pos2(0.0, 0.0), 140.0, 60.0, rot, 1.0, 1.0 + TAU * 0.97), 1.5);
        let Some(Found::Ellipse { c, rx, ry, angle }) = recognize(&hand, 0.5, false, 1.0) else { panic!("no es elipse") };
        assert!(near(c, pos2(0.0, 0.0), 5.0), "centro {c:?}");
        let (long, short) = (rx.max(ry), rx.min(ry));
        assert!((long - 140.0).abs() < 6.0 && (short - 60.0).abs() < 5.0, "radios {rx} {ry}");
        // Dirección del eje largo, módulo 180°.
        let long_axis = if rx > ry { angle } else { angle + FRAC_PI_2 };
        let diff = (long_axis - rot).rem_euclid(PI);
        assert!(diff.min(PI - diff) < 5.0_f32.to_radians(), "ángulo {}", long_axis.to_degrees());
    }

    /// Rectángulo como se hace a mano: empieza a mitad del lado de arriba,
    /// esquinas redondeadas, algo torcido, y se pasa un poco al cerrar.
    fn hand_rect() -> Vec<Pos2> {
        let ideal = walk(&[
            pos2(220.0, 100.0),
            pos2(340.0, 104.0),
            pos2(336.0, 244.0),
            pos2(98.0, 240.0),
            pos2(100.0, 98.0),
            pos2(240.0, 101.0),
        ]);
        shaky(&round_corners(&ideal, 6), 1.5)
    }

    #[test]
    fn hand_drawn_rectangle_is_a_rectangle() {
        let Some(Found::Rect { corners }) = recognize(&hand_rect(), 0.5, false, 1.0) else { panic!("no es rectángulo") };
        let b = bbox(&corners);
        assert!((b.width() - 240.0).abs() < 8.0 && (b.height() - 142.0).abs() < 8.0, "{b:?}");
        assert!(near(b.center(), pos2(219.0, 171.0), 6.0), "{:?}", b.center());
        // Ángulos de 90° exactos y, al estar casi derecho, lados horizontales/verticales.
        for i in 0..4 {
            let ang = angle_at(corners[(i + 3) % 4], corners[i], corners[(i + 1) % 4]);
            assert!((ang - 90.0).abs() < 0.01, "ángulo {ang}");
        }
        let e = corners[1] - corners[0];
        assert!(e.x.abs() < 1e-3 || e.y.abs() < 1e-3, "alineado con los ejes: {e:?}");
    }

    #[test]
    fn hand_drawn_triangle_is_a_triangle() {
        let want = [pos2(200.0, 80.0), pos2(330.0, 280.0), pos2(60.0, 260.0)];
        let ideal = walk(&[pos2(150.0, 147.0), want[0], want[1], want[2], pos2(160.0, 133.0)]);
        let hand = shaky(&round_corners(&ideal, 5), 1.5);
        let Some(Found::Triangle { corners }) = recognize(&hand, 0.5, false, 1.0) else { panic!("no es triángulo") };
        for w in want {
            assert!(corners.iter().any(|c| near(*c, w, 10.0)), "falta la esquina {w:?} en {corners:?}");
        }
    }

    #[test]
    fn one_stroke_arrow_is_an_arrow() {
        let (a, tip) = (pos2(100.0, 300.0), pos2(400.0, 300.0));
        let ideal = walk(&[a, tip, pos2(372.0, 280.0), tip, pos2(372.0, 320.0)]);
        let hand = shaky(&ideal, 1.5);
        let r = recognize(&hand, 0.5, false, 1.0);
        let Some(Found::Arrow { a: fa, b: fb }) = r else { panic!("no es flecha: {r:?}") };
        assert!(near(fa, a, 5.0) && near(fb, tip, 6.0), "{fa:?} → {fb:?}");
    }

    #[test]
    fn zigzag_is_a_polyline_with_sharp_corners() {
        let v = [pos2(100.0, 100.0), pos2(300.0, 100.0), pos2(120.0, 260.0), pos2(320.0, 260.0)];
        let hand = shaky(&round_corners(&walk(&v), 5), 1.5);
        let Some(Found::Polyline { pts, closed }) = recognize(&hand, 0.5, false, 1.0) else { panic!("no es quebrada") };
        assert!(!closed);
        assert_eq!(pts.len(), 4);
        for (p, w) in pts.iter().zip(v) {
            assert!(near(*p, w, 10.0), "{p:?} vs {w:?}");
        }
    }

    #[test]
    fn scribble_is_nothing() {
        // Garabato: espiral que se ensancha, con sacudidas.
        let scribble: Vec<Pos2> = (0..400)
            .map(|i| {
                let t = i as f32 * 0.09;
                pos2(300.0 + (20.0 + t * 6.0) * (t * 1.3).cos() + 25.0 * (t * 4.1).sin(), 300.0 + (20.0 + t * 4.0) * (t * 1.7).sin())
            })
            .collect();
        assert_eq!(recognize(&scribble, 0.5, false, 1.0), None);
        assert_eq!(recognize(&scribble, 1.0, false, 1.0), None);
        assert_eq!(recognize(&scribble, 0.5, true, 1.0), None);
        // Tachón de ida y vuelta sobre una misma línea: no es una recta.
        let back_and_forth = walk(&[pos2(0.0, 0.0), pos2(200.0, 4.0), pos2(20.0, 6.0), pos2(210.0, 9.0), pos2(30.0, 12.0), pos2(215.0, 14.0)]);
        assert!(!matches!(recognize(&back_and_forth, 0.5, false, 1.0), Some(Found::Line { .. })));
    }

    #[test]
    fn smooth_curves_are_left_alone() {
        // Media circunferencia (una «C») y una onda: ni rectas ni quebradas.
        let c_shape = circle_pts(pos2(0.0, 0.0), 100.0, 100.0, 0.0, 0.5, 0.5 + PI);
        assert_eq!(recognize(&c_shape, 0.5, false, 1.0), None);
        for tol in [0.0, 0.5, 1.0] {
            // Arcos de distintos tamaños (un cuarto, media, tres cuartos de vuelta).
            for sweep in [0.25, 0.5, 0.75] {
                let arc = shaky(&circle_pts(pos2(0.0, 0.0), 120.0, 90.0, 0.4, 0.2, 0.2 + TAU * sweep), 1.0);
                let r = recognize(&arc, tol, false, 1.0);
                assert!(r.is_none() || (sweep == 0.25 && matches!(r, Some(Found::Line { .. })) && tol == 1.0), "arco {sweep} tol {tol}: {r:?}");
            }
        }
        let wave: Vec<Pos2> = (0..200).map(|i| pos2(i as f32 * 2.0, 40.0 * (i as f32 * 0.0314).sin())).collect();
        assert_eq!(recognize(&wave, 0.5, false, 1.0), None);
        assert_eq!(recognize(&wave, 0.5, true, 1.0), None);
    }

    #[test]
    fn strict_mode_only_accepts_very_good_fits() {
        // Recta limpia y larga: sí.
        let clean = shaky(&walk(&[pos2(0.0, 0.0), pos2(300.0, 120.0)]), 1.0);
        assert!(matches!(recognize(&clean, 0.5, true, 1.0), Some(Found::Line { .. })));
        // Recta con barriga (un 5 % de la longitud): vale manteniendo, no al soltar.
        let bowed: Vec<Pos2> = (0..=150).map(|i| pos2(i as f32 * 2.0, 15.0 * (i as f32 / 150.0 * PI).sin())).collect();
        assert!(matches!(recognize(&bowed, 0.5, false, 1.0), Some(Found::Line { .. })));
        assert_eq!(recognize(&bowed, 0.5, true, 1.0), None);
        // Trazos pequeños (una letra: «l», «o»): al soltar no se tocan.
        let small_line = walk(&[pos2(0.0, 0.0), pos2(3.0, 40.0)]);
        assert_eq!(recognize(&small_line, 0.5, true, 1.0), None);
        let small_o = circle_pts(pos2(0.0, 0.0), 14.0, 18.0, 0.0, 0.0, TAU);
        assert_eq!(recognize(&small_o, 0.5, true, 1.0), None);
        // La quebrada y la flecha solo salen manteniendo el lápiz.
        let zigzag = walk(&[pos2(100.0, 100.0), pos2(300.0, 100.0), pos2(120.0, 260.0)]);
        assert!(recognize(&zigzag, 0.5, false, 1.0).is_some());
        assert_eq!(recognize(&zigzag, 0.5, true, 1.0), None);
        // Un rectángulo a mano razonable sí pasa.
        assert!(matches!(recognize(&hand_rect(), 0.5, true, 1.0), Some(Found::Rect { .. })));
    }

    /// Gira y desplaza un dibujo.
    fn moved(p: &[Pos2], deg: f32, by: Vec2) -> Vec<Pos2> {
        let (s, c) = deg.to_radians().sin_cos();
        p.iter().map(|q| pos2(q.x * c - q.y * s, q.x * s + q.y * c) + by).collect()
    }

    #[test]
    fn shapes_are_recognized_at_any_rotation_and_size() {
        let tri = shaky(&round_corners(&walk(&[pos2(150.0, 147.0), pos2(200.0, 80.0), pos2(330.0, 280.0), pos2(60.0, 260.0), pos2(160.0, 133.0)]), 5), 1.5);
        let circle = shaky(&circle_pts(pos2(0.0, 0.0), 90.0, 90.0, 0.0, 2.0, 2.0 + TAU * 0.98), 2.0);
        let oval = shaky(&circle_pts(pos2(0.0, 0.0), 150.0, 70.0, 0.0, 4.0, 4.0 + TAU * 1.03), 2.0);
        let line = shaky(&walk(&[pos2(0.0, 0.0), pos2(350.0, 0.0)]), 3.0);
        for deg in (0..180).step_by(10) {
            for scale in [0.5, 1.0, 2.5] {
                let t = |p: &[Pos2]| -> Vec<Pos2> { moved(p, deg as f32, vec2(500.0, -300.0)).iter().map(|q| (q.to_vec2() * scale).to_pos2()).collect() };
                let ctx = format!("giro {deg}°, escala {scale}");
                assert!(matches!(recognize(&t(&hand_rect()), 0.5, false, 1.0), Some(Found::Rect { .. })), "rectángulo, {ctx}");
                assert!(matches!(recognize(&t(&tri), 0.5, false, 1.0), Some(Found::Triangle { .. })), "triángulo, {ctx}");
                assert!(matches!(recognize(&t(&circle), 0.5, false, 1.0), Some(Found::Ellipse { .. })), "círculo, {ctx}");
                assert!(matches!(recognize(&t(&oval), 0.5, false, 1.0), Some(Found::Ellipse { .. })), "óvalo, {ctx}");
                assert!(matches!(recognize(&t(&line), 0.5, false, 1.0), Some(Found::Line { .. })), "recta, {ctx}");
            }
        }
    }

    #[test]
    fn handwriting_like_strokes_are_left_alone() {
        // Un «8», una «S» y una «U»: cerrados o abiertos, pero no son figuras.
        let eight: Vec<Pos2> = (0..=200).map(|i| {
            let t = TAU * i as f32 / 200.0;
            pos2(60.0 * (2.0 * t).sin(), 120.0 * t.cos())
        }).collect();
        let s_shape: Vec<Pos2> = (0..=200).map(|i| {
            let t = i as f32 / 200.0;
            pos2(70.0 * (t * TAU).sin(), 240.0 * t)
        }).collect();
        let u_shape = circle_pts(pos2(0.0, 0.0), 80.0, 160.0, 0.0, 0.0, PI);
        for (name, p) in [("8", &eight), ("S", &s_shape), ("U", &u_shape)] {
            for tol in [0.0, 0.5, 1.0] {
                for strict in [false, true] {
                    let r = recognize(&shaky(p, 1.5), tol, strict, 1.0);
                    assert_eq!(r, None, "«{name}» con tolerancia {tol}, exigente={strict}");
                }
            }
        }
    }

    #[test]
    fn recognition_does_not_depend_on_zoom() {
        // El mismo dibujo con zoom 8 (en el mundo mide la octava parte).
        let small: Vec<Pos2> = hand_rect().iter().map(|p| (p.to_vec2() / 8.0).to_pos2()).collect();
        assert!(matches!(recognize(&small, 0.5, false, 0.125), Some(Found::Rect { .. })));
        assert!(matches!(recognize(&small, 0.5, true, 0.125), Some(Found::Rect { .. })));
        // Con zoom 1, ese mismo tamaño es demasiado pequeño para «al soltar».
        assert_eq!(recognize(&small, 0.5, true, 1.0), None);
    }

    #[test]
    fn tiny_strokes_and_dots_are_ignored() {
        assert_eq!(recognize(&[pos2(5.0, 5.0)], 0.5, false, 1.0), None);
        assert_eq!(recognize(&[pos2(5.0, 5.0), pos2(9.0, 6.0)], 0.5, false, 1.0), None);
        assert_eq!(recognize(&[], 0.5, false, 1.0), None);
    }

    #[test]
    fn snapped_stroke_keeps_average_width_and_is_constant() {
        let pts: Vec<StrokePoint> = walk(&[pos2(0.0, 0.0), pos2(300.0, 100.0)])
            .iter()
            .enumerate()
            .map(|(i, p)| StrokePoint { x: p.x, y: p.y, w: if i % 2 == 0 { 3.0 } else { 5.0 } })
            .collect();
        let (found, out) = snap_stroke(&pts, 1.0, 0.5, false).expect("recta");
        assert!(matches!(found, Found::Line { .. }));
        assert!(out.iter().all(|p| (p.w - 4.0).abs() < 0.05), "grosor medio");
        assert!(near(pos2(out[0].x, out[0].y), pos2(0.0, 0.0), 0.01));
        let last = out.last().unwrap();
        assert!(near(pos2(last.x, last.y), pos2(300.0, 100.0), 0.01));
    }

    // ----------------------------------------------------------------- generación de figuras

    const NONE: Mods = Mods { shift: false, alt: false };
    const SHIFT: Mods = Mods { shift: true, alt: false };
    const ALT: Mods = Mods { shift: false, alt: true };

    #[test]
    fn shift_makes_squares_and_circles() {
        let (a, b) = (pos2(10.0, 20.0), pos2(110.0, 60.0));
        let r = bbox(&shape_outline(ShapeKind::Rect, a, b, SHIFT, 2.0, 1.0).pts);
        assert!((r.width() - 100.0).abs() < 1e-3 && (r.height() - 100.0).abs() < 1e-3);
        assert_eq!(r.min, a, "la esquina de inicio no se mueve");
        // Arrastrando hacia arriba a la izquierda, el cuadrado crece hacia allí.
        let r = bbox(&shape_outline(ShapeKind::Rect, a, pos2(-30.0, 0.0), SHIFT, 2.0, 1.0).pts);
        assert!(near(r.max, a, 1e-3) && (r.width() - 40.0).abs() < 1e-3 && (r.height() - 40.0).abs() < 1e-3);
        // Círculo: todos los puntos a la misma distancia del centro.
        let o = shape_outline(ShapeKind::Ellipse, a, b, SHIFT, 2.0, 1.0);
        let c = pos2(60.0, 70.0);
        assert!(o.pts.iter().all(|p| ((*p - c).length() - 50.0).abs() < 1e-2));
    }

    #[test]
    fn shift_snaps_lines_to_15_degrees() {
        let a = pos2(0.0, 0.0);
        // 3° → horizontal exacta, misma longitud.
        let b = pos2(100.0 * 3.0_f32.to_radians().cos(), 100.0 * 3.0_f32.to_radians().sin());
        let o = shape_outline(ShapeKind::Line, a, b, SHIFT, 2.0, 1.0);
        assert!(o.pts[1].y.abs() < 1e-3 && (o.pts[1].x - 100.0).abs() < 1e-3, "{:?}", o.pts);
        // 40° → 45°.
        let b = pos2(100.0 * 40.0_f32.to_radians().cos(), 100.0 * 40.0_f32.to_radians().sin());
        let o = shape_outline(ShapeKind::Line, a, b, SHIFT, 2.0, 1.0);
        assert!((o.pts[1].x - o.pts[1].y).abs() < 1e-3);
        // Sin ⇧ no se toca.
        assert_eq!(shape_outline(ShapeKind::Line, a, b, NONE, 2.0, 1.0).pts, vec![a, b]);
    }

    #[test]
    fn alt_draws_from_the_center() {
        let (a, b) = (pos2(100.0, 100.0), pos2(130.0, 150.0));
        let r = bbox(&shape_outline(ShapeKind::Rect, a, b, ALT, 2.0, 1.0).pts);
        assert!(near(r.center(), a, 1e-3) && (r.width() - 60.0).abs() < 1e-3 && (r.height() - 100.0).abs() < 1e-3);
        let o = shape_outline(ShapeKind::Line, a, b, ALT, 2.0, 1.0);
        assert!(near(o.pts[0], pos2(70.0, 50.0), 1e-3) && near(o.pts[1], b, 1e-3));
    }

    #[test]
    fn closed_shapes_close_and_points_are_evenly_spaced() {
        for kind in ShapeKind::ALL {
            let o = shape_outline(kind, pos2(0.0, 0.0), pos2(200.0, 120.0), NONE, 3.0, 1.0);
            let d = o.dense(SPACING_PX);
            let gap = d.windows(2).map(|w| (w[1] - w[0]).length()).fold(0.0, f32::max);
            assert!(gap <= SPACING_PX + 1e-3, "{kind:?}: hueco de {gap}");
            assert_eq!(o.closed, !matches!(kind, ShapeKind::Line | ShapeKind::Arrow), "{kind:?}");
            if o.closed {
                assert_eq!(d.first(), d.last(), "{kind:?} se cierra");
            }
            // Todas caben en la caja del arrastre.
            let r = bbox(&d).expand(-1e-3);
            assert!(r.min.x >= 0.0 && r.min.y >= 0.0 && r.max.x <= 200.0 && r.max.y <= 120.0, "{kind:?}: {r:?}");
        }
    }

    #[test]
    fn arrow_is_one_stroke_ending_in_a_head_at_the_tip() {
        let (a, b) = (pos2(0.0, 0.0), pos2(200.0, 0.0));
        let o = arrow_outline(a, b, 3.0, 1.0);
        assert_eq!(o.pts.len(), 6);
        assert_eq!(o.pts[0], a);
        assert_eq!(o.pts[3], b, "la punta");
        // Cabeza simétrica respecto al asta y por detrás de la punta.
        assert!((o.pts[2].y + o.pts[4].y).abs() < 1e-3 && o.pts[2].x < 200.0);
        // Flecha minúscula: la cabeza no pasa de ~la mitad.
        let tiny = arrow_outline(a, pos2(10.0, 0.0), 3.0, 1.0);
        assert!(tiny.pts[1].x >= 5.0);
    }

    #[test]
    fn corners_stay_sharp_after_the_ink_engine_smooths_them() {
        // El motor de tinta pasa una curva por los puntos. Con los «gemelos» de
        // cada esquina, la curva no se sale del rectángulo ideal.
        let o = shape_outline(ShapeKind::Rect, pos2(0.0, 0.0), pos2(200.0, 120.0), NONE, 3.0, 1.0);
        let st = stroke_from(&o.dense(SPACING_PX), 3.0, [0, 0, 0, 255], false);
        let g = crate::ink::build_geometry(&st.points, 0.5, 1.0);
        let worst = g.samples.iter().map(|s| dist_to_polygon(s.p, &o.pts, true)).fold(0.0, f32::max);
        assert!(worst < 0.05, "la curva se separa {worst} del rectángulo");
        // Y pasa por las cuatro esquinas.
        for c in &o.pts {
            assert!(g.samples.iter().any(|s| near(s.p, *c, 1e-3)));
        }
    }

    #[test]
    fn huge_shapes_do_not_explode_in_points() {
        let o = shape_outline(ShapeKind::Rect, pos2(0.0, 0.0), pos2(50_000.0, 50_000.0), NONE, 3.0, 1.0);
        assert!(o.dense(SPACING_PX).len() < 2000);
        let e = shape_outline(ShapeKind::Ellipse, pos2(0.0, 0.0), pos2(50_000.0, 50_000.0), NONE, 3.0, 1.0);
        assert!(e.dense(SPACING_PX).len() < 2000);
    }

    // ----------------------------------------------------------------- pausa

    #[test]
    fn hold_fires_once_after_staying_still() {
        let mut h = Hold::default();
        let p = pos2(100.0, 100.0);
        assert!(!h.update(p, 0.0, 0.5, HOLD_RADIUS));
        // Tiembla un par de píxeles: sigue contando.
        assert!(!h.update(p + vec2(2.0, -1.0), 0.3, 0.5, HOLD_RADIUS));
        assert!(h.update(p + vec2(-1.0, 2.0), 0.51, 0.5, HOLD_RADIUS));
        // Solo avisa una vez.
        assert!(!h.update(p, 0.9, 0.5, HOLD_RADIUS));
        // Se mueve: el reloj vuelve a cero y puede avisar otra vez.
        assert!(!h.update(p + vec2(40.0, 0.0), 1.0, 0.5, HOLD_RADIUS));
        assert!(!h.update(p + vec2(40.0, 0.0), 1.4, 0.5, HOLD_RADIUS));
        assert!(h.update(p + vec2(40.0, 0.0), 1.5, 0.5, HOLD_RADIUS));
    }

    #[test]
    fn hold_does_not_fire_while_moving() {
        let mut h = Hold::default();
        for k in 0..200 {
            // 300 px/s a 100 frames por segundo.
            assert!(!h.update(pos2(k as f32 * 3.0, 0.0), k as f64 * 0.01, 0.5, HOLD_RADIUS));
        }
    }
}
