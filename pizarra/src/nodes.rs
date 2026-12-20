//! Figuras "vivas" para diagramas (como en draw.io): cajas, elipses, rombos,
//! zonas (DMZ, LAN…) e iconos (servidor, cortafuegos…) que se pueden mover,
//! redimensionar y rotular después de creadas.
//!
//! Aquí solo hay datos y matemáticas (sin interfaz, con tests):
//!
//! - `Node`: la figura tal como se guarda en el proyecto.
//! - `node_paths`: su dibujo como lista de polilíneas en coordenadas del
//!   mundo. La pantalla (`app/nodes_ui.rs`) y el PDF (`pdf.rs`) pintan esa
//!   misma lista, así que se ven igual en los dos sitios.
//! - Dónde va el texto (`Node::text_area`) y cómo se parte en líneas.
//! - Selección (`Node::hit`), tiradores para redimensionar (`Handle`,
//!   `resize`) y guías de alineación (`snap_move`, `snap_resize`).
//! - Puntos de anclaje (`Node::anchor`), donde se enganchan los conectores
//!   (`edges.rs`).

use crate::icons::{self, IconKind, Prim};
use crate::model::Item;
use eframe::egui::{pos2, vec2, Pos2, Rect, Vec2};
use serde::{Deserialize, Serialize};
use std::f32::consts::{PI, TAU};

/// Qué figura es.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum NodeKind {
    Rect,
    RoundRect,
    Ellipse,
    Diamond,
    /// Cilindro: la base de datos de toda la vida.
    Cylinder,
    Document,
    /// Nota adhesiva (esquina doblada).
    Note,
    Cloud,
    /// Contenedor con título (DMZ, LAN, VLAN, subred…): se pinta DETRÁS de
    /// todo lo demás y solo se selecciona por el borde o por el título.
    Zone,
    /// Icono de la biblioteca (`icons.rs`) con su etiqueta debajo.
    Icon(IconKind),
    /// Icono de un paquete importado (AWS, Azure…; ver `iconpacks.rs`). Cuál
    /// es lo dice `Node::pack`: aquí no cabe un texto porque `NodeKind` se
    /// copia tal cual (`Copy`) por todo el programa.
    PackIcon,
}

/// Una figura del diagrama.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Node {
    /// Identificador estable (de `Doc::new_id`): los conectores apuntarán a él.
    pub id: u64,
    pub kind: NodeKind,
    /// Caja en el mundo: `[x, y, ancho, alto]`.
    pub rect: [f32; 4],
    #[serde(default)]
    pub text: String,
    #[serde(default = "default_text_size")]
    pub text_size: f32,
    /// Color del borde, del texto y del icono.
    #[serde(default = "default_stroke")]
    pub stroke: [u8; 4],
    /// Relleno (con su transparencia) o `None` si va hueca.
    #[serde(default)]
    pub fill: Option<[u8; 4]>,
    /// Borde a rayas.
    #[serde(default)]
    pub dashed: bool,
    #[serde(default = "default_line_width")]
    pub line_width: f32,
    /// Inclinación en grados (solo las notas adhesivas: nacen un pelín
    /// torcidas, ±2°, como pegadas a mano). Se guarda para que no "baile".
    #[serde(default)]
    pub tilt: f32,
    /// Solo en `NodeKind::PackIcon`: el identificador del icono importado
    /// (`PackIcon::id`, p. ej. `"AWS/…/Arch_Amazon-EKS_64.svg"`). Si ese
    /// fichero ya no existe (paquete borrado, proyecto abierto en otro
    /// equipo) se pinta un recuadro con un «?» y la etiqueta se conserva.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pack: Option<String>,
}

fn default_text_size() -> f32 {
    16.0
}
fn default_stroke() -> [u8; 4] {
    [28, 28, 30, 255]
}
fn default_line_width() -> f32 {
    2.0
}

/// Opacidad del relleno "tinte suave" (sobre 255): un 15 %.
pub const TINT_ALPHA: u8 = 38;

/// Colores clásicos de las notas adhesivas: amarillo, rosa, azul, verde y naranja.
pub const NOTE_PAPERS: [[u8; 3]; 5] = [[255, 236, 130], [255, 176, 205], [165, 216, 255], [186, 236, 158], [255, 196, 120]];

/// Parte de la caja de un trazo que tiene que caer dentro de una nota (o de
/// una zona) para que cuente como "escrito encima".
pub const ATTACH_COVERAGE: f32 = 0.7;

/// Inclinación con la que nace la nota `id`: entre -2° y +2°, "al azar" pero
/// siempre la misma para el mismo identificador (sale de revolver sus bits).
pub fn note_tilt(id: u64) -> f32 {
    let h = id.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 40;
    (h % 401) as f32 / 100.0 - 2.0
}

/// El color `c` como relleno suave (muy transparente).
pub fn tint(c: [u8; 4]) -> [u8; 4] {
    [c[0], c[1], c[2], TINT_ALPHA]
}

/// Lado de una figura donde se engancha un conector (ver `edges.rs`).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Side {
    Top,
    Right,
    Bottom,
    Left,
    Center,
}

impl Side {
    pub const ALL: [Side; 5] = [Side::Top, Side::Right, Side::Bottom, Side::Left, Side::Center];
}

/// Dónde va el texto de una figura.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextArea {
    /// Caja disponible (mundo). El texto se parte en líneas a su ancho.
    pub rect: Rect,
    /// Centrado en horizontal (si no, pegado a la izquierda).
    pub center_h: bool,
    /// Centrado en vertical (si no, pegado arriba).
    pub center_v: bool,
}

impl NodeKind {
    /// Tamaño con el que nace la figura.
    pub fn default_size(self) -> Vec2 {
        match self {
            NodeKind::Rect | NodeKind::RoundRect => vec2(160.0, 90.0),
            NodeKind::Ellipse => vec2(150.0, 90.0),
            NodeKind::Diamond => vec2(140.0, 100.0),
            NodeKind::Cylinder => vec2(100.0, 120.0),
            NodeKind::Document => vec2(140.0, 100.0),
            NodeKind::Note => vec2(150.0, 150.0),
            NodeKind::Cloud => vec2(180.0, 110.0),
            NodeKind::Zone => vec2(480.0, 300.0),
            NodeKind::Icon(_) | NodeKind::PackIcon => vec2(72.0, 72.0),
        }
    }

    /// ¿Se comporta como un icono? (Los de la biblioteca propia y los
    /// importados: dibujo cuadrado con el nombre DEBAJO, que también sirve
    /// para seleccionarlo y por debajo del cual salen los conectores.)
    pub fn is_icon_like(self) -> bool {
        matches!(self, NodeKind::Icon(_) | NodeKind::PackIcon)
    }

    pub fn is_zone(self) -> bool {
        self == NodeKind::Zone
    }
}

impl Node {
    /// Figura nueva de tamaño estándar centrada en `center`.
    pub fn new(id: u64, kind: NodeKind, center: Pos2, color: [u8; 4]) -> Self {
        let size = kind.default_size();
        let mut n = Node {
            id,
            kind,
            rect: [center.x - size.x / 2.0, center.y - size.y / 2.0, size.x, size.y],
            text: String::new(),
            text_size: default_text_size(),
            stroke: color,
            fill: None,
            dashed: false,
            line_width: default_line_width(),
            tilt: 0.0,
            pack: None,
        };
        match kind {
            NodeKind::Zone => {
                n.dashed = true;
                n.fill = Some(tint(color));
                n.text_size = 15.0;
                n.line_width = 1.5;
            }
            NodeKind::Note => {
                // Papel amarillo de nota adhesiva, con tinta oscura para que
                // se lea también sobre un lienzo negro. La letra, algo mayor,
                // como cuando se escribe a mano.
                let [r, g, b] = NOTE_PAPERS[0];
                n.stroke = [26, 26, 26, 255];
                n.fill = Some([r, g, b, 255]);
                n.line_width = 1.5;
                n.text_size = 18.0;
                n.tilt = note_tilt(id);
            }
            NodeKind::Icon(k) => {
                n.text_size = 13.0;
                n.text = icons::catalog().iter().find(|i| i.kind == k).map(|i| i.name.to_owned()).unwrap_or_default();
            }
            NodeKind::PackIcon => n.text_size = 13.0,
            _ => {}
        }
        n
    }

    /// Icono de un paquete importado: `pack_id` es su `PackIcon::id` y `name`
    /// su nombre oficial completo, que queda de etiqueta (si es largo se
    /// parte en dos o tres renglones bajo el icono; se puede editar después).
    pub fn new_pack(id: u64, pack_id: &str, name: &str, center: Pos2, color: [u8; 4]) -> Self {
        let mut n = Node::new(id, NodeKind::PackIcon, center, color);
        n.pack = Some(pack_id.to_owned());
        n.text = name.to_owned();
        n
    }

    /// El mayor cuadrado centrado que cabe en la caja: ahí se dibuja un
    /// icono, para no deformarlo aunque la caja se estire.
    pub fn icon_square(&self) -> Rect {
        let r = self.rect();
        Rect::from_center_size(r.center(), Vec2::splat(r.width().min(r.height())))
    }

    pub fn rect(&self) -> Rect {
        Rect::from_min_size(pos2(self.rect[0], self.rect[1]), vec2(self.rect[2], self.rect[3]))
    }

    pub fn set_rect(&mut self, r: Rect) {
        self.rect = [r.min.x, r.min.y, r.width(), r.height()];
    }

    /// La misma figura `k` veces más grande (o más pequeña), con el mismo
    /// centro: caja, grosor de línea y tamaño del texto.
    pub fn scale_by(&mut self, k: f32) {
        let r = self.rect();
        self.set_rect(Rect::from_center_size(r.center(), r.size() * k));
        self.line_width *= k;
        self.text_size *= k;
    }

    pub fn is_zone(&self) -> bool {
        self.kind.is_zone()
    }

    pub fn is_note(&self) -> bool {
        self.kind == NodeKind::Note
    }

    /// Giro con el que se pinta, en radianes y en el sentido de las agujas
    /// del reloj (solo las notas se inclinan).
    pub fn rotation(&self) -> f32 {
        if self.is_note() { self.tilt.clamp(-10.0, 10.0).to_radians() } else { 0.0 }
    }

    /// Color del texto: el del borde, pero siempre opaco (un borde
    /// translúcido no debe dejar el texto ilegible).
    pub fn text_color(&self) -> [u8; 4] {
        [self.stroke[0], self.stroke[1], self.stroke[2], 255]
    }

    // ------------------------------------------------------------ anclajes

    /// Punto de anclaje de un lado (el centro de ese lado de la caja) o el
    /// centro de la figura. Es donde se enganchan los conectores.
    ///
    /// En elipses y rombos el centro de cada lado de la caja cae justo sobre
    /// la figura; en la nube y el documento, casi.
    pub fn anchor(&self, side: Side) -> Pos2 {
        let r = self.rect();
        match side {
            Side::Top => r.center_top(),
            Side::Right => r.right_center(),
            Side::Bottom => r.center_bottom(),
            Side::Left => r.left_center(),
            Side::Center => r.center(),
        }
    }

    /// Los cinco anclajes: arriba, derecha, abajo, izquierda y centro.
    pub fn anchor_points(&self) -> [(Side, Pos2); 5] {
        Side::ALL.map(|s| (s, self.anchor(s)))
    }

    /// El lado cuyo anclaje queda más cerca de `p` (sin contar el centro).
    pub fn nearest_side(&self, p: Pos2) -> Side {
        let mut best = (Side::Top, f32::MAX);
        for s in [Side::Top, Side::Right, Side::Bottom, Side::Left] {
            let d = (self.anchor(s) - p).length_sq();
            if d < best.1 {
                best = (s, d);
            }
        }
        best.0
    }

    // ------------------------------------------------------------ texto

    /// Alto de la franja del título de una zona (por ahí se la agarra).
    pub fn zone_title_h(&self) -> f32 {
        self.text_size * 1.3 + 12.0
    }

    /// Dónde se escribe el texto: dentro de la figura y centrado; en los
    /// iconos, debajo; en las zonas, el título arriba a la izquierda.
    pub fn text_area(&self) -> TextArea {
        let r = self.rect();
        let pad = 8.0_f32.min(r.width() / 4.0).min(r.height() / 4.0);
        match self.kind {
            NodeKind::Icon(_) | NodeKind::PackIcon => {
                let w = (r.width() * 2.4).max(130.0);
                let top = r.max.y + 4.0;
                TextArea { rect: Rect::from_min_size(pos2(r.center().x - w / 2.0, top), vec2(w, self.text_size * 1.3)), center_h: true, center_v: false }
            }
            NodeKind::Zone => TextArea {
                rect: Rect::from_min_max(pos2(r.min.x + 10.0, r.min.y + 6.0), pos2((r.max.x - 10.0).max(r.min.x + 11.0), r.min.y + self.zone_title_h())),
                center_h: false,
                center_v: false,
            },
            // Figuras con las esquinas "comidas": el texto usa la parte central.
            NodeKind::Ellipse | NodeKind::Cloud => TextArea { rect: Rect::from_center_size(r.center(), r.size() * 0.7), center_h: true, center_v: true },
            NodeKind::Diamond => TextArea { rect: Rect::from_center_size(r.center(), r.size() * 0.55), center_h: true, center_v: true },
            NodeKind::Cylinder => {
                let ry = cylinder_ry(r);
                TextArea { rect: Rect::from_min_max(pos2(r.min.x + pad, r.min.y + 2.0 * ry), pos2(r.max.x - pad, r.max.y - ry)), center_h: true, center_v: true }
            }
            NodeKind::Document => {
                let a = document_wave(r);
                TextArea { rect: Rect::from_min_max(r.min + vec2(pad, pad), pos2(r.max.x - pad, r.max.y - 2.0 * a)), center_h: true, center_v: true }
            }
            // En la nota, por debajo de la franja del adhesivo.
            NodeKind::Note => TextArea { rect: r.shrink(pad.max(10.0_f32.min(r.width() / 6.0))), center_h: true, center_v: true },
            _ => TextArea { rect: r.shrink(pad), center_h: true, center_v: true },
        }
    }

    /// Caja aproximada de la etiqueta de un icono (para seleccionarlo también
    /// por el nombre y para calcular lo que ocupa el dibujo).
    pub fn label_bounds(&self) -> Option<Rect> {
        if !self.kind.is_icon_like() || self.text.trim().is_empty() {
            return None;
        }
        let area = self.text_area().rect;
        let lines = wrap_text(&self.text, area.width(), |s| s.chars().count() as f32 * self.text_size * 0.55);
        let w = lines.iter().map(|l| l.chars().count()).max().unwrap_or(0) as f32 * self.text_size * 0.55;
        let h = lines.len() as f32 * self.text_size * 1.25;
        Some(Rect::from_min_size(pos2(area.center().x - w / 2.0, area.min.y), vec2(w, h)))
    }

    /// Caja que envuelve todo lo que se pinta de la figura (con su etiqueta).
    pub fn bounds(&self) -> Rect {
        // La nota además proyecta sombra y puede estar algo girada.
        let extra = if self.is_note() { 12.0 } else { 0.0 };
        let r = self.rect().expand(self.line_width / 2.0 + extra);
        match self.label_bounds() {
            Some(l) => r.union(l),
            None => r,
        }
    }

    // ------------------------------------------------------------ selección

    /// ¿El punto `p` (mundo) toca la figura? `tol` es el margen de error, en
    /// unidades del mundo.
    ///
    /// Las zonas son especiales: solo cuentan su borde y su franja de título.
    /// Así un clic DENTRO de la zona llega a las figuras que contiene.
    pub fn hit(&self, p: Pos2, tol: f32) -> bool {
        let r = self.rect();
        if !r.expand(tol).contains(p) {
            return self.label_bounds().is_some_and(|l| l.expand(tol).contains(p));
        }
        let c = r.center();
        let (rx, ry) = (r.width() / 2.0 + tol, r.height() / 2.0 + tol);
        let (dx, dy) = ((p.x - c.x) / rx.max(1e-3), (p.y - c.y) / ry.max(1e-3));
        match self.kind {
            NodeKind::Zone => {
                let band = tol.max(self.line_width);
                let title = p.y <= r.min.y + self.zone_title_h();
                let inside = r.shrink(band).contains(p);
                title || !inside
            }
            NodeKind::Ellipse => dx * dx + dy * dy <= 1.0,
            NodeKind::Diamond => dx.abs() + dy.abs() <= 1.0,
            _ => true,
        }
    }
}

fn cylinder_ry(r: Rect) -> f32 {
    (r.height() * 0.14).min(r.width() * 0.3)
}

fn document_wave(r: Rect) -> f32 {
    (r.height() * 0.1).min(14.0)
}

/// El color `c` oscurecido: `k` = 1 lo deja igual, 0 lo deja negro.
fn shade(c: [u8; 4], k: f32) -> [u8; 4] {
    let f = |v: u8| (v as f32 * k).round().clamp(0.0, 255.0) as u8;
    [f(c[0]), f(c[1]), f(c[2]), c[3]]
}

/// Gira `p` alrededor de `c` un ángulo `a` (radianes, sentido horario en
/// pantalla, donde la Y crece hacia abajo).
pub fn rotate_about(p: Pos2, c: Pos2, a: f32) -> Pos2 {
    let (s, k) = a.sin_cos();
    let d = p - c;
    pos2(c.x + k * d.x - s * d.y, c.y + s * d.x + k * d.y)
}

/// Nota adhesiva "de verdad", como un pósit pegado en la pared:
/// - el papel es algo más claro arriba (le da la luz) y más intenso abajo,
///   donde se separa un poco de la pared;
/// - la sombra cae sobre todo por debajo, y algo más en la esquina de abajo a
///   la derecha, que está levantada;
/// - sin borde oscuro: el papel se distingue por el color y la sombra.
///
/// El degradado se hace con capas casi transparentes que se solapan (cada
/// una empieza un poco más abajo y llega hasta el borde inferior). Así no se
/// ven costuras entre franjas y sale igual en pantalla que en el PDF.
fn note_paths(n: &Node, paper: [u8; 4]) -> Vec<PathDraw> {
    let r = n.rect();
    let c = r.center();
    let flat = |pts: Vec<Pos2>, fill: [u8; 4], hub: Option<Pos2>| PathDraw { pts, closed: true, fill: Some(fill), stroke: None, width: 0.0, dashed: false, hub };
    let mut out = Vec::new();
    let (w, h) = (r.width(), r.height());
    // La esquina de abajo a la derecha sube un poco (levantada) y el borde
    // de abajo se curva hacia ella.
    let lift = (h * 0.035).clamp(1.5, 6.0);
    let bottom: Vec<Pos2> = (0..=16)
        .map(|k| {
            let t = k as f32 / 16.0; // 0 = derecha, 1 = izquierda
            let x = r.max.x - t * w;
            // Sube hacia la derecha con una curva suave (cuadrática).
            let y = r.max.y - lift * (1.0 - t) * (1.0 - t);
            pos2(x, y)
        })
        .collect();
    let opaque = paper[3] > 200;
    // Sombra: varias capas muy transparentes, cada una algo más ancha y más
    // baja, que solo asoman por debajo del papel.
    if opaque {
        for k in 0..7 {
            let k = k as f32;
            let top = r.min.y + h * 0.45;
            let pts = vec![
                pos2(r.min.x + 3.0 - k * 0.3, top),
                pos2(r.max.x - 3.0 + k * 0.5, top),
                pos2(r.max.x + 1.0 + k * 0.9, r.max.y + 1.0 + k * 1.3),
                pos2(r.min.x + 1.0 - k * 0.4, r.max.y + 2.0 + k * 0.9),
            ];
            out.push(flat(pts, [0, 0, 0, 13], Some(pos2(c.x, r.min.y + h * 0.7))));
        }
    }
    // Papel, aclarado hacia el blanco: es el color de la parte de arriba.
    let mix = |a: [u8; 4], b: [u8; 3], t: f32| -> [u8; 4] {
        let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
        [f(a[0], b[0]), f(a[1], b[1]), f(a[2], b[2]), a[3]]
    };
    let mut body = vec![r.left_top(), r.right_top()];
    body.extend(bottom.iter().copied());
    out.push(flat(body, mix(paper, [255, 255, 255], 0.22), Some(c)));
    // Degradado: capas del color del papel algo más oscuro, cada vez más abajo.
    let deep = shade(paper, 0.9);
    let layers = 10;
    for k in 0..layers {
        let y = r.min.y + h * (0.08 + 0.9 * k as f32 / layers as f32);
        if y >= r.max.y - lift - 1.0 {
            break;
        }
        let mut pts = vec![pos2(r.min.x, y), pos2(r.max.x, y)];
        pts.extend(bottom.iter().copied());
        out.push(flat(pts, [deep[0], deep[1], deep[2], if opaque { 30 } else { deep[3] / 8 }], Some(pos2(c.x, (y + r.max.y) / 2.0))));
    }
    // Un filo muy suave, solo para que el papel no se funda con un fondo claro.
    let mut edge = vec![r.left_top(), r.right_top()];
    edge.extend(bottom.iter().copied());
    let e = shade(paper, 0.8);
    out.push(PathDraw { pts: edge, closed: true, fill: None, stroke: Some([e[0], e[1], e[2], 70]), width: 0.5, dashed: false, hub: None });
    // Todo girado lo que diga la nota.
    let ang = n.rotation();
    if ang != 0.0 {
        for p in &mut out {
            p.pts.iter_mut().for_each(|q| *q = rotate_about(*q, c, ang));
            p.hub = p.hub.map(|h| rotate_about(h, c, ang));
        }
    }
    out
}

// ---------------------------------------------------------------- dibujo

/// Una polilínea lista para pintar, en coordenadas del mundo.
#[derive(Clone, Debug)]
pub struct PathDraw {
    pub pts: Vec<Pos2>,
    pub closed: bool,
    /// Color del relleno (solo si es cerrada).
    pub fill: Option<[u8; 4]>,
    /// Color de la línea.
    pub stroke: Option<[u8; 4]>,
    /// Grosor de la línea (mundo).
    pub width: f32,
    pub dashed: bool,
    /// Si la figura "se ve entera" desde este punto, se puede rellenar con un
    /// abanico de triángulos desde él (rápido). Si es `None`, hay que
    /// triangular de verdad (`triangulate`).
    pub hub: Option<Pos2>,
}

/// Rayas de un borde discontinuo de grosor `width`: (largo de la raya, hueco),
/// en las mismas unidades que el grosor. Lo usan la pantalla y el PDF.
pub fn dash_pattern(width: f32) -> (f32, f32) {
    ((width * 4.0).max(6.0), (width * 3.0).max(4.0))
}

/// Arco de elipse. Los ángulos van como en pantalla (Y hacia abajo):
/// 0 = derecha, π/2 = abajo, π = izquierda, 3π/2 = arriba.
fn arc(c: Pos2, rx: f32, ry: f32, a0: f32, a1: f32, n: usize) -> Vec<Pos2> {
    (0..=n)
        .map(|k| {
            let a = a0 + (a1 - a0) * k as f32 / n as f32;
            pos2(c.x + rx * a.cos(), c.y + ry * a.sin())
        })
        .collect()
}

pub fn round_rect_pts(r: Rect, radius: f32) -> Vec<Pos2> {
    let q = radius.min(r.width() / 2.0).min(r.height() / 2.0).max(0.0);
    if q < 0.01 {
        return vec![r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom()];
    }
    let mut p = arc(pos2(r.min.x + q, r.min.y + q), q, q, PI, 1.5 * PI, 6);
    p.extend(arc(pos2(r.max.x - q, r.min.y + q), q, q, 1.5 * PI, TAU, 6));
    p.extend(arc(pos2(r.max.x - q, r.max.y - q), q, q, 0.0, 0.5 * PI, 6));
    p.extend(arc(pos2(r.min.x + q, r.max.y - q), q, q, 0.5 * PI, PI, 6));
    p
}

/// El dibujo completo de una figura (sin el texto), de atrás hacia delante.
pub fn node_paths(n: &Node) -> Vec<PathDraw> {
    let r = n.rect();
    let c = r.center();
    // La forma principal: cerrada, con el borde y el relleno de la figura.
    let body = |pts: Vec<Pos2>| PathDraw { pts, closed: true, fill: n.fill, stroke: Some(n.stroke), width: n.line_width, dashed: n.dashed, hub: Some(c) };
    // Un detalle encima: solo línea.
    let detail = |pts: Vec<Pos2>| PathDraw { pts, closed: false, fill: None, stroke: Some(n.stroke), width: n.line_width, dashed: false, hub: None };
    match n.kind {
        NodeKind::Rect | NodeKind::Zone => vec![body(vec![r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom()])],
        NodeKind::RoundRect => vec![body(round_rect_pts(r, (r.width().min(r.height()) * 0.2).min(18.0)))],
        NodeKind::Ellipse => {
            let mut pts = arc(c, r.width() / 2.0, r.height() / 2.0, 0.0, TAU, 72);
            pts.pop(); // el último repite el primero
            vec![body(pts)]
        }
        NodeKind::Diamond => vec![body(vec![r.center_top(), r.right_center(), r.center_bottom(), r.left_center()])],
        NodeKind::Cylinder => {
            let (rx, ry) = (r.width() / 2.0, cylinder_ry(r));
            let (top, bottom) = (pos2(c.x, r.min.y + ry), pos2(c.x, r.max.y - ry));
            // Silueta: media tapa por detrás + media base por delante.
            let mut pts = arc(top, rx, ry, PI, TAU, 24);
            pts.extend(arc(bottom, rx, ry, 0.0, PI, 24));
            vec![body(pts), detail(arc(top, rx, ry, 0.0, PI, 24))]
        }
        NodeKind::Document => {
            // Borde de abajo ondulado, como una hoja arrancada.
            let a = document_wave(r);
            let yb = r.max.y - a;
            let mut pts = vec![r.left_top(), r.right_top(), pos2(r.max.x, yb)];
            for k in 1..=24 {
                let t = k as f32 / 24.0;
                pts.push(pos2(r.max.x - t * r.width(), yb - a * (TAU * t).sin()));
            }
            vec![body(pts)]
        }
        NodeKind::Note => match n.fill {
            Some(paper) => note_paths(n, paper),
            // Sin relleno no hay papel: queda el contorno, sin más.
            None => vec![body(vec![r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom()])],
        },
        NodeKind::Cloud => {
            // Una elipse "con bultos": 9 lóbulos con picos hacia dentro.
            const LOBES: f32 = 9.0;
            let n_pts = 144;
            let pts = (0..n_pts)
                .map(|k| {
                    let a = TAU * k as f32 / n_pts as f32;
                    let f = 0.82 + 0.18 * (a * LOBES / 2.0).sin().abs();
                    pos2(c.x + r.width() / 2.0 * f * a.cos(), c.y + r.height() / 2.0 * f * a.sin())
                })
                .collect();
            vec![body(pts)]
        }
        NodeKind::Icon(kind) => {
            let mut out = Vec::new();
            if let Some(fill) = n.fill {
                let pts = round_rect_pts(r.expand(4.0), 8.0);
                out.push(PathDraw { pts, closed: true, fill: Some(fill), stroke: None, width: 0.0, dashed: false, hub: Some(c) });
            }
            // El icono se dibuja en el mayor cuadrado que cabe (sin deformarlo).
            let side = r.width().min(r.height());
            let sq = Rect::from_center_size(c, Vec2::splat(side));
            out.extend(icon_paths(kind, sq, n.stroke));
            out
        }
        // Icono importado: aquí solo va su fondo (si tiene relleno). El
        // dibujo en sí no son polilíneas: en pantalla es una textura y en el
        // PDF sus propios vectores (o `pack_placeholder_paths` si falta).
        NodeKind::PackIcon => match n.fill {
            Some(fill) => vec![PathDraw { pts: round_rect_pts(r.expand(4.0), 8.0), closed: true, fill: Some(fill), stroke: None, width: 0.0, dashed: false, hub: Some(c) }],
            None => Vec::new(),
        },
    }
}

/// Gris neutro del recuadro «?»: se distingue sobre papel claro y oscuro.
pub const PLACEHOLDER_INK: [u8; 4] = [142, 146, 156, 255];

/// Lo que se pinta en lugar de un icono importado que no está disponible
/// (paquete borrado, proyecto abierto en otro equipo, o textura que aún se
/// está preparando): un recuadro a rayas con un «?» dentro del cuadrado `sq`.
pub fn pack_placeholder_paths(sq: Rect) -> Vec<PathDraw> {
    let side = sq.width().min(sq.height());
    let ink = PLACEHOLDER_INK;
    let at = |x: f32, y: f32| pos2(sq.min.x + x * sq.width(), sq.min.y + y * sq.height());
    let w = (side * 0.035).max(0.6);
    let boxr = sq.shrink(side * 0.06);
    let mut out = vec![PathDraw {
        pts: round_rect_pts(boxr, side * 0.14),
        closed: true,
        fill: Some([ink[0], ink[1], ink[2], 30]),
        stroke: Some(ink),
        width: w,
        dashed: true,
        hub: Some(sq.center()),
    }];
    // El «?»: un gancho (arco de izquierda a abajo pasando por arriba), el
    // palito y el punto.
    let mut hook = arc(at(0.5, 0.40), 0.13 * sq.width(), 0.13 * sq.height(), PI, 2.4 * PI, 16);
    hook.push(at(0.5, 0.62));
    out.push(PathDraw { pts: hook, closed: false, fill: None, stroke: Some(ink), width: w * 1.6, dashed: false, hub: None });
    let dot = at(0.5, 0.76);
    let mut pts = arc(dot, 0.035 * sq.width(), 0.035 * sq.height(), 0.0, TAU, 12);
    pts.pop();
    out.push(PathDraw { pts, closed: true, fill: Some(ink), stroke: None, width: 0.0, dashed: false, hub: Some(dot) });
    out
}

/// Las primitivas de un icono colocadas en el cuadrado `sq` (mundo, o lo que
/// sea: también sirve para las miniaturas del panel).
pub fn icon_paths(kind: IconKind, sq: Rect, color: [u8; 4]) -> Vec<PathDraw> {
    let side = sq.width().min(sq.height());
    let at = |p: [f32; 2]| pos2(sq.min.x + p[0] * sq.width(), sq.min.y + p[1] * sq.height());
    let line = |pts: Vec<Pos2>, closed: bool, width: f32, hub: Option<Pos2>| PathDraw { pts, closed, fill: None, stroke: Some(color), width: width * side, dashed: false, hub };
    let solid = |pts: Vec<Pos2>, hub: Option<Pos2>| PathDraw { pts, closed: true, fill: Some(color), stroke: None, width: 0.0, dashed: false, hub };
    icons::prims(kind)
        .into_iter()
        .filter_map(|prim| match prim {
            Prim::Path { pts, closed, width } => (pts.len() >= 2).then(|| line(pts.into_iter().map(at).collect(), closed, width, None)),
            Prim::Fill { pts } => (pts.len() >= 3).then(|| solid(pts.into_iter().map(at).collect(), None)),
            Prim::Circle { c, r, fill, width } => {
                let center = at(c);
                let mut pts = arc(center, r * sq.width(), r * sq.height(), 0.0, TAU, 32);
                pts.pop();
                Some(if fill { solid(pts, Some(center)) } else { line(pts, true, width, Some(center)) })
            }
            Prim::RoundRect { min, max, radius, fill, width } => {
                let rr = Rect::from_two_pos(at(min), at(max));
                let pts = round_rect_pts(rr, radius * side);
                Some(if fill { solid(pts, Some(rr.center())) } else { line(pts, true, width, Some(rr.center())) })
            }
        })
        .collect()
}

/// Triangula un polígono simple (puede ser cóncavo) por el método de "cortar
/// orejas": se va quitando un vértice cuyo triángulo con sus dos vecinos no
/// contiene a ningún otro, hasta que solo queda un triángulo.
///
/// Hace falta porque egui solo sabe rellenar polígonos convexos.
pub fn triangulate(pts: &[Pos2]) -> Vec<[usize; 3]> {
    let n = pts.len();
    if n < 3 {
        return Vec::new();
    }
    let cross = |a: Pos2, b: Pos2, c: Pos2| (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
    // Sentido de giro del polígono (signo del área).
    let area: f32 = (0..n).map(|i| pts[i].x * pts[(i + 1) % n].y - pts[(i + 1) % n].x * pts[i].y).sum();
    let sign = if area >= 0.0 { 1.0 } else { -1.0 };
    // ¿`p` cae dentro del triángulo o sobre su borde? El borde también cuenta:
    // si otro vértice toca justo el lado nuevo, cortar por ahí dejaría el
    // polígono "pellizcado" y los siguientes triángulos se saldrían de él.
    // (Un punto que coincide con una esquina del triángulo no estorba.)
    let inside = |p: Pos2, a: Pos2, b: Pos2, c: Pos2| {
        if p == a || p == b || p == c {
            return false;
        }
        let (d1, d2, d3) = (cross(a, b, p) * sign, cross(b, c, p) * sign, cross(c, a, p) * sign);
        d1 >= 0.0 && d2 >= 0.0 && d3 >= 0.0
    };
    let mut idx: Vec<usize> = (0..n).collect();
    let mut out = Vec::with_capacity(n - 2);
    while idx.len() > 3 {
        let m = idx.len();
        let ear = (0..m).find(|&k| {
            let (ia, ib, ic) = (idx[(k + m - 1) % m], idx[k], idx[(k + 1) % m]);
            let (a, b, c) = (pts[ia], pts[ib], pts[ic]);
            // Vértice convexo y sin ningún otro punto dentro de su triángulo.
            cross(a, b, c) * sign > 0.0 && !idx.iter().any(|&j| j != ia && j != ib && j != ic && inside(pts[j], a, b, c))
        });
        // Polígono degenerado (puntos repetidos o en línea): se corta por lo
        // sano quitando un vértice cualquiera, para no quedarse en bucle.
        let k = ear.unwrap_or(0);
        out.push([idx[(k + m - 1) % m], idx[k], idx[(k + 1) % m]]);
        idx.remove(k);
    }
    out.push([idx[0], idx[1], idx[2]]);
    out
}

/// Parte un texto en líneas que quepan en `max_w`. `measure` da el ancho de
/// un trozo de texto (cada fuente tiene el suyo). Respeta los saltos de línea
/// escritos a mano y trocea las palabras que no caben ni solas.
pub fn wrap_text(text: &str, max_w: f32, measure: impl Fn(&str) -> f32) -> Vec<String> {
    let mut out = Vec::new();
    for para in text.split('\n') {
        let mut line = String::new();
        for word in para.split_whitespace() {
            let candidate = if line.is_empty() { word.to_owned() } else { format!("{line} {word}") };
            if measure(&candidate) <= max_w {
                line = candidate;
                continue;
            }
            if !line.is_empty() {
                out.push(std::mem::take(&mut line));
            }
            // La palabra empieza línea; si aun así no cabe, se trocea.
            for ch in word.chars() {
                line.push(ch);
                if measure(&line) > max_w && line.chars().count() > 1 {
                    let last = line.pop().unwrap_or(ch);
                    out.push(std::mem::replace(&mut line, last.to_string()));
                }
            }
        }
        out.push(line);
    }
    out
}

// ---------------------------------------------------------------- tiradores

/// Los 8 tiradores para redimensionar: 4 esquinas y 4 lados.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Handle {
    NW,
    N,
    NE,
    E,
    SE,
    S,
    SW,
    W,
}

impl Handle {
    pub const ALL: [Handle; 8] = [Handle::NW, Handle::N, Handle::NE, Handle::E, Handle::SE, Handle::S, Handle::SW, Handle::W];

    /// Qué borde mueve en cada eje: -1 el de la izquierda/arriba, +1 el de la
    /// derecha/abajo, 0 ninguno.
    pub fn dir(self) -> (i8, i8) {
        match self {
            Handle::NW => (-1, -1),
            Handle::N => (0, -1),
            Handle::NE => (1, -1),
            Handle::E => (1, 0),
            Handle::SE => (1, 1),
            Handle::S => (0, 1),
            Handle::SW => (-1, 1),
            Handle::W => (-1, 0),
        }
    }

    /// Posición del tirador sobre la caja `r`.
    pub fn pos(self, r: Rect) -> Pos2 {
        let (dx, dy) = self.dir();
        let pick = |d: i8, lo: f32, hi: f32| match d {
            -1 => lo,
            1 => hi,
            _ => (lo + hi) / 2.0,
        };
        pos2(pick(dx, r.min.x, r.max.x), pick(dy, r.min.y, r.max.y))
    }
}

/// Caja nueva al arrastrar el tirador `h` un desplazamiento `delta` (mundo)
/// desde la caja original `orig`. Nunca queda más pequeña que `min`.
///
/// Con `keep_aspect` (⇧) se conserva la proporción: desde una esquina manda
/// el eje que más crece; desde un lado, el otro eje crece centrado.
pub fn resize(orig: Rect, h: Handle, delta: Vec2, keep_aspect: bool, min: f32) -> Rect {
    let (dx, dy) = h.dir();
    let mut r = orig;
    match dx {
        -1 => r.min.x = (orig.min.x + delta.x).min(orig.max.x - min),
        1 => r.max.x = (orig.max.x + delta.x).max(orig.min.x + min),
        _ => {}
    }
    match dy {
        -1 => r.min.y = (orig.min.y + delta.y).min(orig.max.y - min),
        1 => r.max.y = (orig.max.y + delta.y).max(orig.min.y + min),
        _ => {}
    }
    if !keep_aspect || orig.width() < 1e-3 || orig.height() < 1e-3 {
        return r;
    }
    let (ow, oh) = (orig.width(), orig.height());
    // Factor de escala que manda, sin bajar del tamaño mínimo.
    let s = match (dx, dy) {
        (0, _) => r.height() / oh,
        (_, 0) => r.width() / ow,
        _ => (r.width() / ow).max(r.height() / oh),
    }
    .max(min / ow)
    .max(min / oh);
    let (w, hh) = (ow * s, oh * s);
    // Cada eje se ancla en el borde contrario al que se mueve (o en el centro).
    let span = |d: i8, lo: f32, hi: f32, size: f32| match d {
        -1 => (hi - size, hi),
        1 => (lo, lo + size),
        _ => ((lo + hi - size) / 2.0, (lo + hi + size) / 2.0),
    };
    let (x0, x1) = span(dx, orig.min.x, orig.max.x, w);
    let (y0, y1) = span(dy, orig.min.y, orig.max.y, hh);
    Rect::from_min_max(pos2(x0, y0), pos2(x1, y1))
}

// ---------------------------------------------------------------- guías

/// Línea guía de alineación (mundo) que se pinta mientras se arrastra.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Guide {
    pub a: Pos2,
    pub b: Pos2,
}

/// Las tres líneas "interesantes" de una caja en un eje: inicio, centro y fin.
fn lines_x(r: Rect) -> [f32; 3] {
    [r.min.x, r.center().x, r.max.x]
}
fn lines_y(r: Rect) -> [f32; 3] {
    [r.min.y, r.center().y, r.max.y]
}

/// El ajuste más pequeño (≤ `tol`) que lleva alguna de las líneas `moving`
/// sobre alguna de las `targets`. Devuelve (cuánto hay que moverse, la línea).
fn best_snap(moving: &[f32], targets: impl Iterator<Item = f32> + Clone, tol: f32) -> Option<(f32, f32)> {
    let mut best: Option<(f32, f32)> = None;
    for &m in moving {
        for t in targets.clone() {
            let d = t - m;
            if d.abs() <= tol && best.is_none_or(|(b, _)| d.abs() < b.abs()) {
                best = Some((d, t));
            }
        }
    }
    best
}

/// Guía vertical en `x`: cubre la caja que se mueve y todas las que tienen
/// alguna de sus líneas en esa misma `x`.
fn guide_x(x: f32, r: Rect, others: &[Rect]) -> Guide {
    let (mut y0, mut y1) = (r.min.y, r.max.y);
    for o in others.iter().filter(|o| lines_x(**o).iter().any(|v| (v - x).abs() < 0.01)) {
        y0 = y0.min(o.min.y);
        y1 = y1.max(o.max.y);
    }
    Guide { a: pos2(x, y0), b: pos2(x, y1) }
}

fn guide_y(y: f32, r: Rect, others: &[Rect]) -> Guide {
    let (mut x0, mut x1) = (r.min.x, r.max.x);
    for o in others.iter().filter(|o| lines_y(**o).iter().any(|v| (v - y).abs() < 0.01)) {
        x0 = x0.min(o.min.x);
        x1 = x1.max(o.max.x);
    }
    Guide { a: pos2(x0, y), b: pos2(x1, y) }
}

/// Imán al MOVER: si el borde izquierdo, el centro o el derecho de `r` queda
/// a menos de `tol` del de otra figura, se alinea (y lo mismo en vertical).
/// Devuelve el desplazamiento que hay que sumar a `r` y las guías a pintar.
pub fn snap_move(r: Rect, others: &[Rect], tol: f32) -> (Vec2, Vec<Guide>) {
    let mut d = Vec2::ZERO;
    let sx = best_snap(&lines_x(r), others.iter().flat_map(|o| lines_x(*o)), tol);
    let sy = best_snap(&lines_y(r), others.iter().flat_map(|o| lines_y(*o)), tol);
    if let Some((dx, _)) = sx {
        d.x = dx;
    }
    if let Some((dy, _)) = sy {
        d.y = dy;
    }
    let moved = r.translate(d);
    let mut guides = Vec::new();
    if let Some((_, x)) = sx {
        guides.push(guide_x(x, moved, others));
    }
    if let Some((_, y)) = sy {
        guides.push(guide_y(y, moved, others));
    }
    (d, guides)
}

/// Imán al REDIMENSIONAR: solo se ajustan los bordes que mueve el tirador.
pub fn snap_resize(r: Rect, h: Handle, others: &[Rect], tol: f32, min: f32) -> (Rect, Vec<Guide>) {
    let (dx, dy) = h.dir();
    let mut out = r;
    let edge_x = match dx {
        -1 => Some(r.min.x),
        1 => Some(r.max.x),
        _ => None,
    };
    let edge_y = match dy {
        -1 => Some(r.min.y),
        1 => Some(r.max.y),
        _ => None,
    };
    let sx = edge_x.and_then(|e| best_snap(&[e], others.iter().flat_map(|o| lines_x(*o)), tol));
    let sy = edge_y.and_then(|e| best_snap(&[e], others.iter().flat_map(|o| lines_y(*o)), tol));
    let mut snapped_x = None;
    let mut snapped_y = None;
    if let Some((_, x)) = sx {
        // No se ajusta si la figura quedaría más pequeña que el mínimo.
        if dx == -1 && r.max.x - x >= min {
            out.min.x = x;
            snapped_x = Some(x);
        } else if dx == 1 && x - r.min.x >= min {
            out.max.x = x;
            snapped_x = Some(x);
        }
    }
    if let Some((_, y)) = sy {
        if dy == -1 && r.max.y - y >= min {
            out.min.y = y;
            snapped_y = Some(y);
        } else if dy == 1 && y - r.min.y >= min {
            out.max.y = y;
            snapped_y = Some(y);
        }
    }
    let mut guides = Vec::new();
    if let Some(x) = snapped_x {
        guides.push(guide_x(x, out, others));
    }
    if let Some(y) = snapped_y {
        guides.push(guide_y(y, out, others));
    }
    (out, guides)
}

// ---------------------------------------------------------------- consultas sobre el documento

/// Índices de las figuras que están completamente dentro de la zona
/// `items[zone]` (incluidas otras zonas más pequeñas). Son las que se mueven
/// con ella.
pub fn contained_nodes(items: &[Item], zone: usize) -> Vec<usize> {
    let Some(Item::Node(z)) = items.get(zone) else { return Vec::new() };
    if !z.is_zone() {
        return Vec::new();
    }
    let zr = z.rect();
    items
        .iter()
        .enumerate()
        .filter(|(i, it)| *i != zone && matches!(it, Item::Node(n) if zr.contains_rect(n.rect())))
        .map(|(i, _)| i)
        .collect()
}

// ---------------------------------------------------------------- escribir encima
//
// Un trazo dibujado sobre una nota adhesiva queda PEGADO a ella: guarda en
// `Stroke::parent` el identificador de la nota y desde entonces se mueve, se
// duplica y se borra con ella. Como el trazo se añade al documento después de
// la nota, se pinta (y se exporta) encima de ella sin hacer nada más.
//
// Las zonas no guardan nada: arrastran lo que tengan dentro en el momento de
// moverlas (figuras, y trazos con las notas a las que estén pegados).

fn stroke_rect(s: &crate::model::Stroke) -> Rect {
    let k = s.bounds();
    Rect::from_min_max(pos2(k[0], k[1]), pos2(k[2], k[3]))
}

/// Qué fracción (0–1) de la caja `inner` cae dentro de `outer`. Una caja sin
/// área (un punto, una raya recta) se trata como si midiera 1 de lado.
pub fn coverage(inner: Rect, outer: Rect) -> f32 {
    if !inner.is_finite() || inner.min.x > inner.max.x || inner.min.y > inner.max.y {
        return 0.0;
    }
    let grow = |lo: f32, hi: f32| if hi - lo < 1.0 { ((lo + hi) / 2.0 - 0.5, (lo + hi) / 2.0 + 0.5) } else { (lo, hi) };
    let ((x0, x1), (y0, y1)) = (grow(inner.min.x, inner.max.x), grow(inner.min.y, inner.max.y));
    let w = (x1.min(outer.max.x) - x0.max(outer.min.x)).max(0.0);
    let h = (y1.min(outer.max.y) - y0.max(outer.min.y)).max(0.0);
    w * h / ((x1 - x0) * (y1 - y0))
}

/// La nota sobre la que se ha escrito un trazo de caja `bounds`: la de más
/// arriba que contenga al menos el 70 % de esa caja. `None` si no hay.
pub fn note_under(items: &[Item], bounds: Rect) -> Option<u64> {
    items.iter().rev().find_map(|it| match it {
        Item::Node(n) if n.is_note() && coverage(bounds, n.rect()) >= ATTACH_COVERAGE => Some(n.id),
        _ => None,
    })
}

/// Decide (o vuelve a decidir) a qué nota queda pegado un trazo.
pub fn attach_stroke(items: &[Item], s: &mut crate::model::Stroke) {
    s.parent = note_under(items, stroke_rect(s));
}

/// Índices de los trazos pegados a la figura `id`.
pub fn attached_strokes(items: &[Item], id: u64) -> Vec<usize> {
    items.iter().enumerate().filter(|(_, it)| matches!(it, Item::Stroke(s) if s.parent == Some(id))).map(|(i, _)| i).collect()
}

/// Todo lo que se mueve con la figura `items[idx]` (sin contarla a ella):
/// - una nota: los trazos escritos encima;
/// - una zona: las figuras que tiene dentro, los trazos sueltos que caen
///   dentro (70 % de su caja), los trazos pegados a las notas de dentro y
///   los conectores con extremos sueltos dentro.
pub fn carried_items(items: &[Item], idx: usize) -> Vec<usize> {
    let Some(Item::Node(n)) = items.get(idx) else { return Vec::new() };
    if !n.is_zone() {
        return attached_strokes(items, n.id);
    }
    let zr = n.rect();
    let inside = contained_nodes(items, idx);
    let ids: Vec<u64> = inside.iter().filter_map(|&i| if let Item::Node(c) = &items[i] { Some(c.id) } else { None }).collect();
    let mut out = inside;
    for (i, it) in items.iter().enumerate() {
        if let Item::Stroke(s) = it {
            let carried = match s.parent {
                Some(p) => ids.contains(&p),
                None => coverage(stroke_rect(s), zr) >= ATTACH_COVERAGE,
            };
            if carried {
                out.push(i);
            }
        }
        // Conectores con algún extremo suelto dentro de la zona (los
        // enganchados a figuras ya las siguen solos).
        if matches!(it, Item::Edge(e) if crate::edges::carried_by_zone(e, zr)) {
            out.push(i);
        }
    }
    out.sort_unstable();
    out
}

/// Desplaza una figura, un trazo o los extremos sueltos de un conector (lo
/// demás no se toca).
pub fn translate_item(item: &mut Item, d: Vec2) {
    match item {
        Item::Node(n) => n.set_rect(n.rect().translate(d)),
        Item::Stroke(s) => {
            for q in &mut s.points {
                q.x += d.x;
                q.y += d.y;
            }
            s.cache = Default::default(); // la curva calculada ya no vale
        }
        Item::Edge(e) => e.translate_free(d),
        _ => {}
    }
}

/// Duplica la figura `items[idx]` desplazada `offset`: la copia lleva
/// identificador nuevo y, si es una nota, una copia de lo escrito encima
/// (pegada a la copia, no a la original). Devuelve el índice de la copia.
///
/// La copia y sus trazos van al final de la lista: quedan encima de todo y
/// los trazos, detrás de su nota en la lista (o sea, pintados sobre ella).
pub fn duplicate_node(doc: &mut crate::model::Doc, idx: usize, offset: Vec2) -> Option<usize> {
    let Some(Item::Node(orig)) = doc.items.get(idx) else { return None };
    let mut copy = orig.clone();
    let old_id = orig.id;
    copy.id = doc.new_id();
    if copy.is_note() && copy.tilt != 0.0 {
        copy.tilt = note_tilt(copy.id); // cada nota, torcida a su manera
    }
    copy.set_rect(copy.rect().translate(offset));
    let new_id = copy.id;
    let strokes: Vec<Item> = attached_strokes(&doc.items, old_id).into_iter().map(|i| doc.items[i].clone()).collect();
    doc.items.push(Item::Node(copy));
    let at = doc.items.len() - 1;
    for mut it in strokes {
        translate_item(&mut it, offset);
        if let Item::Stroke(s) = &mut it {
            s.parent = Some(new_id);
        }
        doc.items.push(it);
    }
    Some(at)
}

/// Quita los trazos que se han quedado sin su nota (porque se ha borrado).
/// Se llama después de borrar cualquier cosa. Devuelve cuántos ha quitado.
pub fn remove_orphan_strokes(items: &mut Vec<Item>) -> usize {
    let ids: Vec<u64> = items.iter().filter_map(|it| if let Item::Node(n) = it { Some(n.id) } else { None }).collect();
    let before = items.len();
    items.retain(|it| !matches!(it, Item::Stroke(s) if s.parent.is_some_and(|p| !ids.contains(&p))));
    before - items.len()
}

/// La figura con ese identificador (para los conectores: guardan `id`, no el
/// índice, porque los índices cambian al borrar o reordenar).
pub fn find_node(items: &[Item], id: u64) -> Option<&Node> {
    items.iter().find_map(|it| match it {
        Item::Node(n) if n.id == id => Some(n),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Con zoom ×4, una figura nueva se crea 4 veces más pequeña en el
    /// lienzo (caja, línea y texto) y con el mismo centro: en pantalla se ve
    /// igual que con zoom al 100 %.
    #[test]
    fn scale_by_keeps_center_and_scales_everything() {
        let mut n = Node::new(1, NodeKind::Rect, pos2(100.0, 50.0), [0; 4]);
        let (r, lw, ts) = (n.rect(), n.line_width, n.text_size);
        n.scale_by(0.25);
        assert!((n.rect().center() - r.center()).length() < 1e-4);
        assert!((n.rect().width() - r.width() / 4.0).abs() < 1e-4);
        assert!((n.rect().height() - r.height() / 4.0).abs() < 1e-4);
        assert!((n.line_width - lw / 4.0).abs() < 1e-6);
        assert!((n.text_size - ts / 4.0).abs() < 1e-6);
    }
    use crate::model::Doc;

    fn node(kind: NodeKind, x: f32, y: f32, w: f32, h: f32) -> Node {
        let mut n = Node::new(1, kind, pos2(0.0, 0.0), [10, 20, 30, 255]);
        n.rect = [x, y, w, h];
        n
    }

    #[test]
    fn nodes_survive_a_save_and_load() {
        let mut doc = Doc::default();
        for kind in [NodeKind::Rect, NodeKind::Zone, NodeKind::Cloud, NodeKind::Icon(IconKind::Firewall)] {
            let id = doc.new_id();
            let mut n = Node::new(id, kind, pos2(100.0, 50.0), [1, 2, 3, 255]);
            n.text = "DMZ pública\nñ".into();
            doc.items.push(Item::Node(n));
        }
        let json = serde_json::to_string(&doc).unwrap();
        let back: Doc = serde_json::from_str(&json).unwrap();
        assert_eq!(back.items.len(), 4);
        for (a, b) in doc.items.iter().zip(&back.items) {
            match (a, b) {
                (Item::Node(a), Item::Node(b)) => assert_eq!(a, b),
                _ => panic!("debían ser figuras"),
            }
        }
        // Los identificadores siguen siendo únicos tras recargar.
        assert_eq!(back.next_id, 4);
    }

    #[test]
    fn old_projects_without_nodes_still_load_and_minimal_nodes_get_defaults() {
        // Un proyecto de antes de las figuras: un trazo y un texto.
        let old = r#"{"layout":"Infinite","items":[
            {"Stroke":{"points":[{"x":1.0,"y":2.0,"w":3.0}],"color":[0,0,0,255]}},
            {"Text":{"pos":[5.0,6.0],"text":"hola","size":20.0,"color":[0,0,0,255]}}],"next_id":2}"#;
        let doc: Doc = serde_json::from_str(old).unwrap();
        assert_eq!(doc.items.len(), 2);
        // Una figura escrita con lo mínimo: el resto son valores por defecto.
        let min = r#"{"items":[{"Node":{"id":7,"kind":"Diamond","rect":[0.0,0.0,10.0,20.0]}},
                                {"Node":{"id":8,"kind":{"Icon":"Server"},"rect":[0.0,0.0,72.0,72.0]}}]}"#;
        let doc: Doc = serde_json::from_str(min).unwrap();
        let Item::Node(n) = &doc.items[0] else { panic!() };
        assert_eq!((n.kind, n.text.as_str(), n.fill, n.dashed), (NodeKind::Diamond, "", None, false));
        assert_eq!((n.text_size, n.line_width, n.stroke), (16.0, 2.0, [28, 28, 30, 255]));
        let Item::Node(n) = &doc.items[1] else { panic!() };
        assert_eq!(n.kind, NodeKind::Icon(IconKind::Server));
    }

    #[test]
    fn content_bounds_include_nodes_and_icon_labels() {
        let mut doc = Doc::default();
        assert!(doc.content_bounds().is_none());
        let mut n = node(NodeKind::Icon(IconKind::Server), 100.0, 100.0, 72.0, 72.0);
        n.text = "Servidor web".into();
        doc.items.push(Item::Node(n));
        let b = doc.content_bounds().unwrap();
        assert!(b.contains(pos2(101.0, 101.0)) && b.contains(pos2(171.0, 171.0)));
        assert!(b.max.y > 172.0 + 10.0, "la etiqueta de debajo también cuenta: {b:?}");
    }

    #[test]
    fn anchors_are_the_side_midpoints_and_the_center() {
        let n = node(NodeKind::Rect, 10.0, 20.0, 100.0, 60.0);
        assert_eq!(n.anchor(Side::Top), pos2(60.0, 20.0));
        assert_eq!(n.anchor(Side::Right), pos2(110.0, 50.0));
        assert_eq!(n.anchor(Side::Bottom), pos2(60.0, 80.0));
        assert_eq!(n.anchor(Side::Left), pos2(10.0, 50.0));
        assert_eq!(n.anchor(Side::Center), pos2(60.0, 50.0));
        assert_eq!(n.anchor_points().len(), 5);
        assert_eq!(n.nearest_side(pos2(200.0, 55.0)), Side::Right);
        assert_eq!(n.nearest_side(pos2(55.0, -40.0)), Side::Top);
    }

    #[test]
    fn hit_testing_follows_the_shape() {
        let r = node(NodeKind::Rect, 0.0, 0.0, 100.0, 60.0);
        assert!(r.hit(pos2(2.0, 2.0), 0.0));
        assert!(r.hit(pos2(-3.0, 30.0), 4.0), "con margen");
        assert!(!r.hit(pos2(-6.0, 30.0), 4.0));
        // La esquina de la caja no es parte de una elipse ni de un rombo.
        let e = node(NodeKind::Ellipse, 0.0, 0.0, 100.0, 60.0);
        assert!(e.hit(pos2(50.0, 30.0), 0.0) && !e.hit(pos2(3.0, 3.0), 0.0));
        let d = node(NodeKind::Diamond, 0.0, 0.0, 100.0, 60.0);
        assert!(d.hit(pos2(50.0, 5.0), 0.0) && !d.hit(pos2(10.0, 8.0), 0.0));
    }

    #[test]
    fn zones_are_picked_only_by_border_or_title() {
        let z = node(NodeKind::Zone, 0.0, 0.0, 400.0, 300.0);
        let title_h = z.zone_title_h();
        assert!(z.hit(pos2(200.0, title_h - 1.0), 4.0), "franja del título");
        assert!(z.hit(pos2(1.0, 150.0), 4.0) && z.hit(pos2(399.0, 150.0), 4.0) && z.hit(pos2(200.0, 299.0), 4.0), "bordes");
        assert!(!z.hit(pos2(200.0, 150.0), 4.0), "el interior deja pasar el clic");
        assert!(!z.hit(pos2(200.0, 320.0), 4.0), "fuera");
    }

    #[test]
    fn icon_can_be_picked_by_its_label() {
        let mut n = node(NodeKind::Icon(IconKind::Database), 0.0, 0.0, 72.0, 72.0);
        n.text = "Base de datos".into();
        assert!(n.hit(pos2(36.0, 72.0 + 10.0), 2.0));
        n.text.clear();
        assert!(!n.hit(pos2(36.0, 72.0 + 10.0), 2.0));
    }

    #[test]
    fn handles_sit_on_corners_and_sides() {
        let r = Rect::from_min_max(pos2(0.0, 0.0), pos2(100.0, 40.0));
        assert_eq!(Handle::NW.pos(r), pos2(0.0, 0.0));
        assert_eq!(Handle::N.pos(r), pos2(50.0, 0.0));
        assert_eq!(Handle::SE.pos(r), pos2(100.0, 40.0));
        assert_eq!(Handle::W.pos(r), pos2(0.0, 20.0));
    }

    #[test]
    fn resize_moves_only_the_dragged_edges() {
        let r = Rect::from_min_max(pos2(0.0, 0.0), pos2(100.0, 50.0));
        // Esquina de abajo a la derecha: la de arriba a la izquierda no se mueve.
        let a = resize(r, Handle::SE, vec2(20.0, 10.0), false, 10.0);
        assert_eq!(a, Rect::from_min_max(pos2(0.0, 0.0), pos2(120.0, 60.0)));
        // Lado izquierdo: solo cambia x mínima.
        let b = resize(r, Handle::W, vec2(-30.0, 99.0), false, 10.0);
        assert_eq!(b, Rect::from_min_max(pos2(-30.0, 0.0), pos2(100.0, 50.0)));
        // No se puede dar la vuelta ni bajar del mínimo.
        let c = resize(r, Handle::NW, vec2(500.0, 500.0), false, 10.0);
        assert_eq!(c, Rect::from_min_max(pos2(90.0, 40.0), pos2(100.0, 50.0)));
    }

    #[test]
    fn resize_with_shift_keeps_the_aspect_ratio() {
        let r = Rect::from_min_max(pos2(0.0, 0.0), pos2(100.0, 50.0));
        // Desde la esquina manda el eje que más crece (aquí x: ×1,5).
        let a = resize(r, Handle::SE, vec2(50.0, 5.0), true, 10.0);
        assert_eq!(a, Rect::from_min_max(pos2(0.0, 0.0), pos2(150.0, 75.0)));
        // Desde la esquina contraria queda anclada la de abajo a la derecha.
        let b = resize(r, Handle::NW, vec2(-100.0, 0.0), true, 10.0);
        assert_eq!(b, Rect::from_min_max(pos2(-100.0, -50.0), pos2(100.0, 50.0)));
        // Desde un lado, el otro eje crece centrado.
        let c = resize(r, Handle::E, vec2(100.0, 0.0), true, 10.0);
        assert_eq!(c, Rect::from_min_max(pos2(0.0, -25.0), pos2(200.0, 75.0)));
        // Al encoger, tampoco se baja del mínimo en ningún eje.
        let d = resize(r, Handle::SE, vec2(-1000.0, -1000.0), true, 10.0);
        assert!((d.height() - 10.0).abs() < 1e-3 && (d.width() - 20.0).abs() < 1e-3, "{d:?}");
    }

    #[test]
    fn moving_snaps_edges_and_centers_to_other_nodes() {
        let other = Rect::from_min_max(pos2(0.0, 0.0), pos2(100.0, 50.0));
        // 3 px a la derecha del borde izquierdo del otro y muy por debajo.
        let r = Rect::from_min_size(pos2(3.0, 200.0), vec2(60.0, 40.0));
        let (d, guides) = snap_move(r, &[other], 6.0);
        assert_eq!(d, vec2(-3.0, 0.0));
        assert_eq!(guides, vec![Guide { a: pos2(0.0, 0.0), b: pos2(0.0, 240.0) }]);
        // Centros: el centro x del otro es 50; el de esta, 48 → +2.
        let r = Rect::from_min_size(pos2(18.0, 200.0), vec2(60.0, 40.0));
        assert_eq!(snap_move(r, &[other], 6.0).0, vec2(2.0, 0.0));
        // Los dos ejes a la vez: borde derecho con borde derecho, arriba con abajo.
        let r = Rect::from_min_size(pos2(44.0, 54.0), vec2(60.0, 40.0));
        let (d, guides) = snap_move(r, &[other], 6.0);
        assert_eq!(d, vec2(-4.0, -4.0));
        assert_eq!(guides.len(), 2);
        // Lejos de todo: ni se mueve ni hay guías.
        let r = Rect::from_min_size(pos2(500.0, 500.0), vec2(60.0, 40.0));
        assert_eq!(snap_move(r, &[other], 6.0), (Vec2::ZERO, vec![]));
        // Gana el ajuste más corto.
        let r = Rect::from_min_size(pos2(-5.0, 300.0), vec2(104.0, 40.0)); // izq a 5, der a 1
        assert_eq!(snap_move(r, &[other], 6.0).0.x, 1.0);
    }

    #[test]
    fn resizing_snaps_only_the_moving_edge() {
        let other = Rect::from_min_max(pos2(200.0, 0.0), pos2(300.0, 50.0));
        let r = Rect::from_min_max(pos2(0.0, 100.0), pos2(197.0, 160.0));
        // Tirando del lado derecho, se pega al borde izquierdo del otro.
        let (out, guides) = snap_resize(r, Handle::E, &[other], 6.0, 10.0);
        assert_eq!(out, Rect::from_min_max(pos2(0.0, 100.0), pos2(200.0, 160.0)));
        assert_eq!(guides.len(), 1);
        // Tirando del lado izquierdo, el derecho no se toca (aunque esté cerca).
        let (out, guides) = snap_resize(r, Handle::W, &[other], 6.0, 10.0);
        assert_eq!(out, r);
        assert!(guides.is_empty());
    }

    #[test]
    fn zone_carries_the_nodes_fully_inside_it() {
        let mut items = vec![
            Item::Node(node(NodeKind::Zone, 0.0, 0.0, 400.0, 300.0)),
            Item::Node(node(NodeKind::Rect, 50.0, 50.0, 100.0, 60.0)),  // dentro
            Item::Node(node(NodeKind::Rect, 350.0, 50.0, 100.0, 60.0)), // a medias
            Item::Node(node(NodeKind::Zone, 20.0, 150.0, 200.0, 100.0)), // subzona dentro
            Item::Node(node(NodeKind::Rect, 900.0, 0.0, 10.0, 10.0)),   // fuera
        ];
        assert_eq!(contained_nodes(&items, 0), vec![1, 3]);
        assert!(contained_nodes(&items, 1).is_empty(), "solo las zonas arrastran");
        if let Item::Node(n) = &mut items[4] {
            n.id = 42;
        }
        assert_eq!(find_node(&items, 42).map(|n| n.rect[0]), Some(900.0));
        assert!(find_node(&items, 999).is_none());
    }

    /// Suma de las áreas de los triángulos = área del polígono.
    fn tri_area(pts: &[Pos2], tris: &[[usize; 3]]) -> f32 {
        tris.iter()
            .map(|t| {
                let (a, b, c) = (pts[t[0]], pts[t[1]], pts[t[2]]);
                ((b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)).abs() / 2.0
            })
            .sum()
    }

    #[test]
    fn triangulation_covers_concave_polygons_exactly() {
        // Una "L": cóncava, de área 3.
        let l = [pos2(0.0, 0.0), pos2(2.0, 0.0), pos2(2.0, 1.0), pos2(1.0, 1.0), pos2(1.0, 2.0), pos2(0.0, 2.0)];
        let t = triangulate(&l);
        assert_eq!(t.len(), 4);
        assert!((tri_area(&l, &t) - 3.0).abs() < 1e-4);
        // En el otro sentido de giro, igual.
        let mut rev = l;
        rev.reverse();
        assert!((tri_area(&rev, &triangulate(&rev)) - 3.0).abs() < 1e-4);
        // Degenerados: no revienta.
        assert!(triangulate(&l[..2]).is_empty());
        assert_eq!(triangulate(&[pos2(0.0, 0.0); 5]).len(), 3);
    }

    #[test]
    fn every_kind_has_a_drawable_outline() {
        let kinds = [
            NodeKind::Rect, NodeKind::RoundRect, NodeKind::Ellipse, NodeKind::Diamond, NodeKind::Cylinder,
            NodeKind::Document, NodeKind::Note, NodeKind::Cloud, NodeKind::Zone,
        ];
        let icons = icons::catalog().iter().map(|i| NodeKind::Icon(i.kind));
        for kind in kinds.into_iter().chain(icons) {
            let n = Node::new(1, kind, pos2(500.0, 300.0), [0, 0, 0, 255]);
            let paths = node_paths(&n);
            assert!(!paths.is_empty(), "{kind:?}");
            let limit = n.bounds().expand(1.0);
            for p in &paths {
                assert!(p.pts.len() >= 2, "{kind:?}");
                assert!(p.pts.iter().all(|q| q.x.is_finite() && q.y.is_finite() && limit.contains(*q)), "{kind:?} se sale de su caja");
                if p.fill.is_some() {
                    assert!(p.closed && p.pts.len() >= 3, "{kind:?}: solo se rellena lo cerrado");
                }
            }
        }
    }

    fn stroke(x0: f32, y0: f32, x1: f32, y1: f32) -> Item {
        use crate::model::{Stroke, StrokePoint};
        let points = vec![StrokePoint { x: x0, y: y0, w: 2.0 }, StrokePoint { x: x1, y: y1, w: 2.0 }];
        Item::Stroke(Stroke { points, color: [0, 0, 0, 255], highlighter: false, cache: Default::default(), parent: None })
    }

    fn parent_of(it: &Item) -> Option<u64> {
        match it {
            Item::Stroke(s) => s.parent,
            _ => panic!("no es un trazo"),
        }
    }

    fn first_point(it: &Item) -> (f32, f32) {
        match it {
            Item::Stroke(s) => (s.points[0].x, s.points[0].y),
            _ => panic!("no es un trazo"),
        }
    }

    /// Documento con una nota (id 1) en (100,100)-(250,250) y otra figura.
    fn note_doc() -> Doc {
        let mut doc = Doc::default();
        let id = doc.new_id();
        let mut note = Node::new(id, NodeKind::Note, pos2(0.0, 0.0), [0, 0, 0, 255]);
        note.rect = [100.0, 100.0, 150.0, 150.0];
        doc.items.push(Item::Node(note));
        doc
    }

    /// Añade un trazo como lo hace la app: decidiendo a qué nota se pega.
    fn draw(doc: &mut Doc, x0: f32, y0: f32, x1: f32, y1: f32) {
        let mut it = stroke(x0, y0, x1, y1);
        if let Item::Stroke(s) = &mut it {
            attach_stroke(&doc.items, s);
        }
        doc.items.push(it);
    }

    #[test]
    fn strokes_written_on_a_note_get_attached_to_it() {
        let mut doc = note_doc();
        draw(&mut doc, 120.0, 120.0, 200.0, 180.0); // dentro
        draw(&mut doc, 200.0, 150.0, 400.0, 150.0); // solo un trozo dentro
        draw(&mut doc, 500.0, 500.0, 600.0, 600.0); // lejos
        draw(&mut doc, 230.0, 200.0, 255.0, 210.0); // casi todo dentro (asoma un poco)
        assert_eq!(parent_of(&doc.items[1]), Some(1));
        assert_eq!(parent_of(&doc.items[2]), None);
        assert_eq!(parent_of(&doc.items[3]), None);
        assert_eq!(parent_of(&doc.items[4]), Some(1));
        assert_eq!(attached_strokes(&doc.items, 1), vec![1, 4]);
        // Con dos notas solapadas, gana la de arriba (la última).
        let id = doc.new_id();
        let mut top = Node::new(id, NodeKind::Note, pos2(0.0, 0.0), [0, 0, 0, 255]);
        top.rect = [110.0, 110.0, 150.0, 150.0];
        doc.items.push(Item::Node(top));
        assert_eq!(note_under(&doc.items, Rect::from_min_max(pos2(130.0, 130.0), pos2(180.0, 160.0))), Some(id));
        // Solo las notas adoptan trazos: un rectángulo normal, no.
        let mut plain = Doc::default();
        plain.items.push(Item::Node(node(NodeKind::Rect, 0.0, 0.0, 300.0, 300.0)));
        assert_eq!(note_under(&plain.items, Rect::from_min_max(pos2(10.0, 10.0), pos2(50.0, 50.0))), None);
        // Se guarda en el archivo (y los trazos sueltos no escriben el campo).
        let json = serde_json::to_string(&doc).unwrap();
        assert_eq!(json.matches("\"parent\":1").count(), 2);
        assert_eq!(json.matches("\"parent\"").count(), 2);
        let back: Doc = serde_json::from_str(&json).unwrap();
        assert_eq!(attached_strokes(&back.items, 1), vec![1, 4]);
    }

    #[test]
    fn coverage_handles_flat_and_empty_boxes() {
        let outer = Rect::from_min_max(pos2(0.0, 0.0), pos2(100.0, 100.0));
        assert_eq!(coverage(Rect::from_min_max(pos2(10.0, 10.0), pos2(20.0, 20.0)), outer), 1.0);
        assert!((coverage(Rect::from_min_max(pos2(50.0, 10.0), pos2(150.0, 20.0)), outer) - 0.5).abs() < 1e-4);
        // Una raya horizontal (alto 0) dentro cuenta entera; fuera, nada.
        assert_eq!(coverage(Rect::from_min_max(pos2(10.0, 50.0), pos2(90.0, 50.0)), outer), 1.0);
        assert_eq!(coverage(Rect::from_min_max(pos2(10.0, 500.0), pos2(90.0, 500.0)), outer), 0.0);
        assert_eq!(coverage(Rect::NOTHING, outer), 0.0);
    }

    #[test]
    fn moving_a_note_moves_what_is_written_on_it() {
        let mut doc = note_doc();
        draw(&mut doc, 120.0, 120.0, 200.0, 180.0); // pegado
        draw(&mut doc, 500.0, 500.0, 600.0, 600.0); // suelto
        let carried = carried_items(&doc.items, 0);
        assert_eq!(carried, vec![1]);
        let d = vec2(30.0, -10.0);
        translate_item(&mut doc.items[0], d);
        for i in carried {
            translate_item(&mut doc.items[i], d);
        }
        assert_eq!(first_point(&doc.items[1]), (150.0, 110.0));
        assert_eq!(first_point(&doc.items[2]), (500.0, 500.0), "el suelto no se mueve");
        let Item::Node(n) = &doc.items[0] else { panic!() };
        assert_eq!(n.rect, [130.0, 90.0, 150.0, 150.0]);
    }

    #[test]
    fn duplicating_a_note_copies_its_strokes_onto_the_copy() {
        let mut doc = note_doc();
        draw(&mut doc, 120.0, 120.0, 200.0, 180.0);
        draw(&mut doc, 500.0, 500.0, 600.0, 600.0);
        let at = duplicate_node(&mut doc, 0, vec2(20.0, 20.0)).unwrap();
        assert_eq!((at, doc.items.len()), (3, 5));
        let Item::Node(copy) = &doc.items[3] else { panic!("la copia va al final") };
        assert_ne!(copy.id, 1);
        assert_eq!(copy.rect, [120.0, 120.0, 150.0, 150.0]);
        // El trazo copiado va DETRÁS de la copia en la lista (se pinta encima),
        // pegado a ella y desplazado igual. El original sigue con la original.
        assert_eq!(parent_of(&doc.items[4]), Some(copy.id));
        assert_eq!(first_point(&doc.items[4]), (140.0, 140.0));
        assert_eq!(parent_of(&doc.items[1]), Some(1));
        assert_eq!(first_point(&doc.items[1]), (120.0, 120.0));
        // Una figura que no es nota se duplica sola.
        let mut doc = Doc::default();
        doc.items.push(Item::Node(node(NodeKind::Rect, 0.0, 0.0, 100.0, 100.0)));
        doc.items.push(stroke(10.0, 10.0, 20.0, 20.0));
        assert_eq!(duplicate_node(&mut doc, 0, vec2(5.0, 5.0)), Some(2));
        assert_eq!(doc.items.len(), 3);
        assert_eq!(duplicate_node(&mut doc, 1, Vec2::ZERO), None, "un trazo no es una figura");
    }

    #[test]
    fn deleting_a_note_deletes_what_is_written_on_it() {
        let mut doc = note_doc();
        draw(&mut doc, 120.0, 120.0, 200.0, 180.0);
        draw(&mut doc, 500.0, 500.0, 600.0, 600.0);
        draw(&mut doc, 130.0, 200.0, 180.0, 220.0);
        assert_eq!(remove_orphan_strokes(&mut doc.items), 0, "con la nota viva no se borra nada");
        doc.items.remove(0);
        assert_eq!(remove_orphan_strokes(&mut doc.items), 2);
        assert_eq!(doc.items.len(), 1);
        assert_eq!(first_point(&doc.items[0]), (500.0, 500.0), "queda el trazo suelto");
    }

    #[test]
    fn a_zone_carries_nodes_loose_strokes_and_note_strokes_inside_it() {
        let mut doc = Doc::default();
        let id = doc.new_id();
        let mut zone = Node::new(id, NodeKind::Zone, pos2(0.0, 0.0), [0, 0, 0, 255]);
        zone.rect = [0.0, 0.0, 600.0, 400.0];
        doc.items.push(Item::Node(zone)); // 0
        let id = doc.new_id();
        let mut note = Node::new(id, NodeKind::Note, pos2(0.0, 0.0), [0, 0, 0, 255]);
        note.rect = [100.0, 100.0, 150.0, 150.0];
        doc.items.push(Item::Node(note)); // 1: nota dentro de la zona
        draw(&mut doc, 120.0, 120.0, 200.0, 180.0); // 2: escrito en la nota
        draw(&mut doc, 400.0, 50.0, 500.0, 90.0); // 3: suelto, dentro de la zona
        draw(&mut doc, 900.0, 50.0, 950.0, 90.0); // 4: suelto, fuera
        doc.items.push(Item::Node(node(NodeKind::Rect, 580.0, 10.0, 100.0, 50.0))); // 5: a medias
        assert_eq!(carried_items(&doc.items, 0), vec![1, 2, 3]);
        // La nota, por su parte, solo arrastra lo suyo.
        assert_eq!(carried_items(&doc.items, 1), vec![2]);
        assert!(carried_items(&doc.items, 5).is_empty() && carried_items(&doc.items, 3).is_empty());
    }

    #[test]
    fn notes_get_a_small_stable_tilt_and_a_real_paper_look() {
        for id in 1..200 {
            let t = note_tilt(id);
            assert!((-2.0..=2.0).contains(&t) && t == note_tilt(id), "{t}");
        }
        assert!((1..50).map(note_tilt).any(|t| t > 0.3) && (1..50).map(note_tilt).any(|t| t < -0.3), "hay de las dos");
        let n = Node::new(7, NodeKind::Note, pos2(0.0, 0.0), [0, 0, 0, 255]);
        assert_eq!((n.rect[2], n.rect[3]), (150.0, 150.0), "cuadrada");
        assert_eq!(n.fill, Some([255, 236, 130, 255]));
        // (Sin giro, para poder medir en horizontal y vertical.)
        let paths = node_paths(&Node { tilt: 0.0, ..n.clone() });
        // Sombra (capas translúcidas negras), papel aclarado arriba y capas
        // del degradado, más intensas hacia abajo.
        assert!(paths.iter().filter(|p| p.fill == Some([0, 0, 0, 13])).count() >= 3);
        assert!(paths.iter().any(|p| p.fill == Some([255, 240, 158, 255])), "papel claro arriba");
        let deep = shade(n.fill.unwrap(), 0.9);
        let layers: Vec<_> = paths.iter().filter(|p| p.fill == Some([deep[0], deep[1], deep[2], 30])).collect();
        assert!(layers.len() >= 6, "degradado en capas");
        // Cada capa empieza más abajo que la anterior y todas llegan al pie.
        let tops: Vec<f32> = layers.iter().map(|p| p.pts[0].y).collect();
        assert!(tops.windows(2).all(|w| w[0] < w[1]));
        assert!(layers.iter().all(|p| p.pts.iter().any(|q| (q.y - n.rect().max.y).abs() < 0.01)));
        // La esquina de abajo a la derecha está levantada: no llega al pie.
        let body = paths.iter().find(|p| p.fill == Some([255, 240, 158, 255])).unwrap();
        let br = body.pts.iter().filter(|q| (q.x - n.rect().max.x).abs() < 0.01).map(|q| q.y).fold(f32::MIN, f32::max);
        assert!(br < n.rect().max.y - 1.0, "{br}");
        // Girar: un punto a la derecha del centro baja con un giro horario.
        let p = rotate_about(pos2(10.0, 0.0), pos2(0.0, 0.0), std::f32::consts::FRAC_PI_2);
        assert!(p.x.abs() < 1e-4 && (p.y - 10.0).abs() < 1e-4);
        // Solo las notas se inclinan.
        let mut r = Node::new(8, NodeKind::Rect, pos2(0.0, 0.0), [0, 0, 0, 255]);
        r.tilt = 2.0;
        assert_eq!(r.rotation(), 0.0);
    }

    #[test]
    fn pack_icon_nodes_survive_a_save_and_load_and_old_files_still_open() {
        let mut doc = Doc::default();
        let id = doc.new_id();
        doc.items.push(Item::Node(Node::new_pack(id, "AWS/Arch_Containers/64/Arch_Amazon-Elastic-Kubernetes-Service_64.svg", "Amazon Elastic Kubernetes Service", pos2(10.0, 20.0), [1, 2, 3, 255])));
        let id = doc.new_id();
        doc.items.push(Item::Node(Node::new(id, NodeKind::Rect, pos2(0.0, 0.0), [0, 0, 0, 255])));
        let json = serde_json::to_string(&doc).unwrap();
        // El campo nuevo solo se escribe en quien lo usa: el resto de figuras
        // se guardan exactamente como antes.
        assert_eq!(json.matches("\"pack\"").count(), 1, "{json}");
        assert!(json.contains("\"kind\":\"PackIcon\""));
        let back: Doc = serde_json::from_str(&json).unwrap();
        let (Item::Node(a), Item::Node(b)) = (&doc.items[0], &back.items[0]) else { panic!() };
        assert_eq!(a, b);
        assert_eq!(b.pack.as_deref(), Some("AWS/Arch_Containers/64/Arch_Amazon-Elastic-Kubernetes-Service_64.svg"));
        // Un proyecto de antes de los paquetes (sin el campo) se abre igual…
        let old = r#"{"items":[{"Node":{"id":8,"kind":{"Icon":"Server"},"rect":[0.0,0.0,72.0,72.0],"text":"srv"}}]}"#;
        let doc: Doc = serde_json::from_str(old).unwrap();
        let Item::Node(n) = &doc.items[0] else { panic!() };
        assert_eq!((n.kind, n.pack.as_deref()), (NodeKind::Icon(IconKind::Server), None));
        // …y uno retocado a mano, con el tipo pero sin decir qué icono, también.
        let odd = r#"{"items":[{"Node":{"id":9,"kind":"PackIcon","rect":[0.0,0.0,72.0,72.0]}}]}"#;
        let doc: Doc = serde_json::from_str(odd).unwrap();
        let Item::Node(n) = &doc.items[0] else { panic!() };
        assert_eq!((n.kind, n.pack.as_deref()), (NodeKind::PackIcon, None));
    }

    #[test]
    fn pack_icons_behave_like_the_built_in_icons() {
        let name = "Amazon Elastic Kubernetes Service";
        let pack = Node::new_pack(1, "AWS/eks.svg", name, pos2(100.0, 100.0), [10, 20, 30, 255]);
        let own = Node::new(2, NodeKind::Icon(IconKind::Server), pos2(100.0, 100.0), [10, 20, 30, 255]);
        assert!(pack.kind.is_icon_like() && own.kind.is_icon_like() && !NodeKind::Rect.is_icon_like());
        // Mismo tamaño, misma letra y el texto en el mismo sitio (debajo).
        assert_eq!((pack.rect, pack.text_size), (own.rect, own.text_size));
        assert_eq!(pack.text_area(), own.text_area());
        assert_eq!(pack.text, name, "el nombre oficial completo");
        // El nombre largo se parte en renglones y cuenta para la caja…
        let label = pack.label_bounds().unwrap();
        assert!(label.height() > pack.text_size * 2.0, "al menos dos renglones: {label:?}");
        assert!(pack.bounds().contains_rect(label) && pack.bounds().contains_rect(pack.rect()));
        // …y para seleccionarlo: por el dibujo o por el nombre.
        assert!(pack.hit(pos2(100.0, 100.0), 2.0) && pack.hit(pos2(100.0, label.max.y - 3.0), 2.0));
        assert!(!pack.hit(pos2(100.0, label.max.y + 30.0), 2.0));
        // Una zona lo arrastra y al duplicarlo la copia apunta al mismo icono.
        let mut doc = Doc::default();
        let mut zone = Node::new(doc.new_id(), NodeKind::Zone, pos2(100.0, 100.0), [0, 0, 0, 255]);
        zone.rect = [0.0, 0.0, 400.0, 300.0];
        doc.items.push(Item::Node(zone));
        doc.items.push(Item::Node(pack.clone()));
        assert_eq!(carried_items(&doc.items, 0), vec![1]);
        let at = duplicate_node(&mut doc, 1, vec2(20.0, 20.0)).unwrap();
        let Item::Node(copy) = &doc.items[at] else { panic!() };
        assert_eq!((copy.pack.as_deref(), copy.text.as_str()), (Some("AWS/eks.svg"), name));
        assert_ne!(copy.id, pack.id);
    }

    #[test]
    fn a_pack_icon_draws_only_its_background_and_has_a_placeholder() {
        let mut n = Node::new_pack(1, "AWS/ya-no-existe.svg", "Perdido", pos2(500.0, 300.0), [0, 0, 0, 255]);
        // El dibujo no son polilíneas (es una textura o los vectores del SVG).
        assert!(node_paths(&n).is_empty());
        n.fill = Some([255, 0, 0, 40]);
        assert_eq!(node_paths(&n).len(), 1, "solo el fondo");
        // Aunque la caja se estire, el icono va en un cuadrado centrado.
        n.rect = [0.0, 0.0, 200.0, 80.0];
        let sq = n.icon_square();
        assert_eq!((sq.width(), sq.height(), sq.center()), (80.0, 80.0, pos2(100.0, 40.0)));
        // El recuadro «?» cabe en ese cuadrado y se puede pintar.
        let paths = pack_placeholder_paths(sq);
        assert!(paths.len() >= 3);
        for p in &paths {
            assert!(p.pts.len() >= 2 && p.pts.iter().all(|q| sq.expand(0.01).contains(*q)), "{:?}", p.pts);
            assert!(p.fill.is_none() || (p.closed && p.pts.len() >= 3));
        }
        // Cajas absurdas (sin tamaño) tampoco dan números imposibles.
        for size in [0.0, 1e-6, 1e6] {
            let sq = Rect::from_min_size(pos2(0.0, 0.0), Vec2::splat(size));
            assert!(pack_placeholder_paths(sq).iter().all(|p| p.pts.iter().all(|q| q.x.is_finite() && q.y.is_finite()) && p.width.is_finite()));
        }
    }

    #[test]
    fn text_is_wrapped_to_the_available_width() {
        // Fuente de mentira: cada letra mide 10.
        let m = |s: &str| s.chars().count() as f32 * 10.0;
        assert_eq!(wrap_text("uno dos tres", 75.0, m), vec!["uno dos", "tres"]);
        assert_eq!(wrap_text("a\n\nb", 100.0, m), vec!["a", "", "b"], "los saltos a mano se respetan");
        assert_eq!(wrap_text("abcdefgh", 30.0, m), vec!["abc", "def", "gh"], "una palabra larguísima se trocea");
        assert_eq!(wrap_text("", 30.0, m), vec![""]);
    }

    #[test]
    fn text_goes_inside_shapes_below_icons_and_on_top_of_zones() {
        let r = node(NodeKind::Rect, 0.0, 0.0, 100.0, 60.0);
        assert!(r.rect().contains_rect(r.text_area().rect) && r.text_area().center_v);
        let i = node(NodeKind::Icon(IconKind::Server), 0.0, 0.0, 72.0, 72.0);
        assert!(i.text_area().rect.min.y >= 72.0 && (i.text_area().rect.center().x - 36.0).abs() < 1e-3);
        let z = node(NodeKind::Zone, 0.0, 0.0, 400.0, 300.0);
        let t = z.text_area();
        assert!(!t.center_h && !t.center_v && t.rect.max.y <= z.zone_title_h() + 0.01);
    }
}
