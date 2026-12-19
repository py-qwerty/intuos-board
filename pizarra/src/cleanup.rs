//! «Pasar a limpio con IA»: un diagrama dibujado a mano se convierte en
//! elementos de la propia pizarra (figuras, conectores, textos y formas).
//!
//! Cómo funciona:
//!
//! ```text
//! 1. preparar   zona elegida → trazos que caen dentro + figuras que ya había
//!               → PNG en blanco y negro + lista numerada de trazos (s0, s1…)
//! 2. preguntar  Claude mira la imagen y responde un JSON (esquema fijo) del
//!               tipo «el elemento e1 es un rectángulo que forman los trazos
//!               s3 y s5 y pone "Web"; e2 es una flecha de e1 a e4…»
//! 3. aplicar    cada elemento se crea con los tipos de la app; las medidas
//!               salen de los trazos que la IA ha señalado (no de su
//!               estimación), así el cuadrado queda justo donde se pintó.
//!               Los trazos usados se quitan; los que no entienda, se quedan.
//! ```
//!
//! Aquí no hay interfaz ni red (eso está en `app/cleanup_ui.rs` y `ai.rs`):
//! solo datos y cálculos, con tests.

use crate::edges::{Cap, Edge, End, Route};
use crate::icons;
use crate::model::{Doc, Item, Stroke, TextBox};
use crate::nodes::{Node, NodeKind};
use crate::shapes::{self, Mods, ShapeKind};
use eframe::egui::{pos2, vec2, Pos2, Rect};
use resvg::tiny_skia;
use serde::Deserialize;
use std::collections::{HashMap, HashSet};

/// Lado mayor de la imagen que se manda.
const IMAGE_LONG_SIDE: f32 = 1400.0;

// ===================================================================== 1. preparar

/// Todo lo necesario para preguntar y, después, para aplicar la respuesta.
pub struct Request {
    /// Imagen PNG de la zona.
    pub png: Vec<u8>,
    /// Texto que acompaña a la imagen (lista de trazos y figuras).
    pub prompt: String,
    /// De la imagen al mundo: `mundo = origin + px_imagen / scale`.
    pub origin: Pos2,
    pub scale: f32,
    /// Trazos enviados, en el orden de su número (`s0`, `s1`…). Se guarda
    /// una copia para reencontrarlos en el documento al aplicar, aunque
    /// mientras tanto se haya dibujado o borrado otra cosa.
    pub strokes: Vec<Stroke>,
}

impl Request {
    fn to_world(&self, x: f32, y: f32) -> Pos2 {
        self.origin + vec2(x, y) / self.scale
    }
    fn to_img(&self, p: Pos2) -> Pos2 {
        ((p - self.origin) * self.scale).to_pos2()
    }
}

/// Caja de los puntos de un trazo (sin contar el grosor).
fn stroke_box(s: &Stroke) -> Rect {
    Rect::from_points(&s.points.iter().map(|p| pos2(p.x, p.y)).collect::<Vec<_>>())
}

fn avg_width(s: &Stroke) -> f32 {
    if s.points.is_empty() {
        return 2.0;
    }
    s.points.iter().map(|p| p.w).sum::<f32>() / s.points.len() as f32
}

/// ¿Entra este trazo en la conversión? Los del rotulador y los escritos
/// sobre una nota adhesiva, no.
fn eligible(s: &Stroke, zone: Rect) -> bool {
    !s.highlighter && s.parent.is_none() && s.points.len() >= 2 && zone.contains(stroke_box(s).center())
}

/// Prepara la petición para la zona `zone` (mundo). `None` si no hay trazos.
pub fn prepare(doc: &Doc, zone: Rect) -> Option<Request> {
    let strokes: Vec<Stroke> = doc
        .items
        .iter()
        .filter_map(|it| match it {
            Item::Stroke(s) if eligible(s, zone) => Some(s.clone()),
            _ => None,
        })
        .collect();
    if strokes.is_empty() {
        return None;
    }
    let nodes: Vec<&Node> = doc
        .items
        .iter()
        .filter_map(|it| match it {
            Item::Node(n) if zone.contains(n.rect().center()) => Some(n),
            _ => None,
        })
        .collect();

    // Zona real: lo que ocupan los trazos y las figuras, con margen.
    let mut b = Rect::NOTHING;
    for s in &strokes {
        b = b.union(stroke_box(s));
    }
    for n in &nodes {
        b = b.union(n.rect());
    }
    let b = b.expand(24.0);
    let scale = (IMAGE_LONG_SIDE / b.width().max(b.height())).clamp(0.2, 4.0);
    let mut req = Request { png: Vec::new(), prompt: String::new(), origin: b.min, scale, strokes };
    let (w, h) = ((b.width() * scale).ceil() as u32, (b.height() * scale).ceil() as u32);
    req.png = render_png(&req, &nodes, w.max(1), h.max(1));
    req.prompt = describe(&req, &nodes, w, h);
    Some(req)
}

/// Dibuja la zona en blanco y negro: los trazos en negro y las figuras que
/// ya existían en gris (con su contorno, para que se vea a qué se conectan).
fn render_png(req: &Request, nodes: &[&Node], w: u32, h: u32) -> Vec<u8> {
    let Some(mut pm) = tiny_skia::Pixmap::new(w, h) else { return Vec::new() };
    pm.fill(tiny_skia::Color::WHITE);
    let mut paint = tiny_skia::Paint::default();
    paint.anti_alias = true;
    let draw = |pm: &mut tiny_skia::Pixmap, paint: &tiny_skia::Paint, pts: &[Pos2], width: f32| {
        let mut pb = tiny_skia::PathBuilder::new();
        for (i, p) in pts.iter().enumerate() {
            if i == 0 {
                pb.move_to(p.x, p.y);
            } else {
                pb.line_to(p.x, p.y);
            }
        }
        if pts.len() == 1 {
            pb.line_to(pts[0].x + 0.1, pts[0].y);
        }
        if let Some(path) = pb.finish() {
            let st = tiny_skia::Stroke { width, line_cap: tiny_skia::LineCap::Round, line_join: tiny_skia::LineJoin::Round, ..Default::default() };
            pm.stroke_path(&path, paint, &st, tiny_skia::Transform::identity(), None);
        }
    };
    paint.set_color_rgba8(150, 150, 150, 255);
    for n in nodes {
        let r = n.rect();
        let pts: Vec<Pos2> = [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()].iter().map(|p| req.to_img(*p)).collect();
        draw(&mut pm, &paint, &pts, 2.0);
    }
    paint.set_color_rgba8(0, 0, 0, 255);
    for s in &req.strokes {
        let pts: Vec<Pos2> = s.points.iter().map(|p| req.to_img(pos2(p.x, p.y))).collect();
        draw(&mut pm, &paint, &pts, (avg_width(s) * req.scale).clamp(1.5, 8.0));
    }
    let Some(img) = image::RgbaImage::from_raw(w, h, pm.data().to_vec()) else { return Vec::new() };
    let mut out = std::io::Cursor::new(Vec::new());
    match img.write_to(&mut out, image::ImageFormat::Png) {
        Ok(()) => out.into_inner(),
        Err(_) => Vec::new(),
    }
}

/// Texto con los trazos numerados, las figuras que ya había y los iconos
/// disponibles. Coordenadas en píxeles de la imagen.
fn describe(req: &Request, nodes: &[&Node], w: u32, h: u32) -> String {
    let mut t = format!("Image size: {w}×{h} px. Coordinates below are image pixels (x right, y down).\n\nStrokes:\n");
    for (k, s) in req.strokes.iter().enumerate() {
        let b = stroke_box(s);
        let (a, z) = (s.points[0], s.points[s.points.len() - 1]);
        let (min, max) = (req.to_img(b.min), req.to_img(b.max));
        let (pa, pz) = (req.to_img(pos2(a.x, a.y)), req.to_img(pos2(z.x, z.y)));
        let closed = (pa - pz).length() < 0.15 * (max - min).length().max(1.0);
        t.push_str(&format!(
            "s{k}: box [{:.0},{:.0},{:.0},{:.0}] start ({:.0},{:.0}) end ({:.0},{:.0}) {}\n",
            min.x,
            min.y,
            max.x,
            max.y,
            pa.x,
            pa.y,
            pz.x,
            pz.y,
            if closed { "closed" } else { "open" }
        ));
    }
    if !nodes.is_empty() {
        t.push_str("\nExisting figures (drawn in gray; connectors may attach to them, do NOT recreate them):\n");
        for n in nodes {
            let r = n.rect();
            let (min, max) = (req.to_img(r.min), req.to_img(r.max));
            t.push_str(&format!("n{}: {:?} box [{:.0},{:.0},{:.0},{:.0}] text {:?}\n", n.id, n.kind, min.x, min.y, max.x, max.y, n.text));
        }
    }
    t.push_str("\nIcon names you may use (shape \"icon\"):\n");
    let names: Vec<&str> = icons::catalog().iter().map(|i| i.name).collect();
    t.push_str(&names.join(" | "));
    t
}

/// Instrucciones para la IA.
pub const SYSTEM: &str = "\
You turn a hand-drawn whiteboard sketch into clean, editable elements of a diagram app.
You get an image of the sketch plus a numbered list of its ink strokes (s0, s1, …) with their positions.
Return the elements you recognize. The app computes exact geometry from the strokes you cite, so citing the right strokes matters more than precise boxes.

Element kinds:
- \"node\": a box or figure of the diagram. shape is one of rect (square/rectangle), round_rect, ellipse (circle/oval), diamond, cylinder (database), document, note (sticky note), cloud, zone (a large container, often dashed, that groups other elements and has a title), icon (a recognizable pictogram: server, laptop, user, firewall…; set icon to the closest name from the list, else draw it as rect). text = the label written inside it (or below an icon / title of a zone).
- \"edge\": a line or arrow connecting things. from/to = id of the node element (or \"n<number>\" of an existing figure) at each end, \"\" if that end is loose. start/end = end points. arrow_start/arrow_end = arrowhead at that end. dashed if drawn dashed. route: straight, unless it is clearly drawn with right-angle bends (orthogonal) or clearly curved (curved). text = label written along the line.
- \"text\": handwriting that is not a label of any node or edge.
- \"shape\": a standalone triangle, hexagon or star (shape = triangle | hexagon | star).

Fields:
- id: a short unique id (e1, e2, …) so edges can reference nodes.
- strokes: ALL strokes this element consumes (its outline AND its handwritten label).
- outline: only the strokes that draw the figure's border, or the line (and arrowheads) of an edge. Empty for text.
- box: [x, y, width, height] of the figure (or of the text), in image pixels.
- Use \"\", [], [0,0,0,0], [0,0], false, \"none\", \"straight\" for fields that do not apply.

Rules:
- Transcribe handwriting faithfully in its original language; keep line breaks as \\n. Do not translate or invent text.
- Every stroke belongs to at most one element. Leave out strokes you cannot interpret (scribbles, drawings): they stay as ink.
- Do not recreate the existing gray figures.";

/// Esquema JSON de la respuesta (válido para salidas estructuradas).
pub fn schema() -> serde_json::Value {
    let arr = |t: &str| serde_json::json!({ "type": "array", "items": { "type": t } });
    serde_json::json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["elements"],
        "properties": {
            "elements": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["id", "kind", "shape", "icon", "text", "strokes", "outline", "box",
                                 "from", "to", "start", "end", "arrow_start", "arrow_end", "dashed", "route"],
                    "properties": {
                        "id": { "type": "string" },
                        "kind": { "type": "string", "enum": ["node", "edge", "text", "shape"] },
                        "shape": { "type": "string", "enum": ["rect", "round_rect", "ellipse", "diamond", "cylinder", "document",
                                                              "note", "cloud", "zone", "icon", "triangle", "hexagon", "star", "none"] },
                        "icon": { "type": "string" },
                        "text": { "type": "string" },
                        "strokes": arr("integer"),
                        "outline": arr("integer"),
                        "box": arr("number"),
                        "from": { "type": "string" },
                        "to": { "type": "string" },
                        "start": arr("number"),
                        "end": arr("number"),
                        "arrow_start": { "type": "boolean" },
                        "arrow_end": { "type": "boolean" },
                        "dashed": { "type": "boolean" },
                        "route": { "type": "string", "enum": ["straight", "orthogonal", "curved"] }
                    }
                }
            }
        }
    })
}

// ===================================================================== 2. la respuesta

#[derive(Deserialize, Default, Debug)]
#[serde(default)]
pub struct Plan {
    pub elements: Vec<Element>,
}

#[derive(Deserialize, Default, Debug, Clone)]
#[serde(default)]
pub struct Element {
    pub id: String,
    pub kind: String,
    pub shape: String,
    pub icon: String,
    pub text: String,
    pub strokes: Vec<i64>,
    pub outline: Vec<i64>,
    #[serde(rename = "box")]
    pub bbox: Vec<f32>,
    pub from: String,
    pub to: String,
    pub start: Vec<f32>,
    pub end: Vec<f32>,
    pub arrow_start: bool,
    pub arrow_end: bool,
    pub dashed: bool,
    pub route: String,
}

pub fn parse(json: &str) -> Result<Plan, String> {
    serde_json::from_str(json).map_err(|e| format!("la respuesta de la IA no se entiende: {e}"))
}

// ===================================================================== 3. aplicar

/// Qué se ha hecho, para contárselo al usuario.
#[derive(Default, Debug, PartialEq)]
pub struct Summary {
    pub nodes: usize,
    pub edges: usize,
    pub texts: usize,
    pub shapes: usize,
    /// Trazos sustituidos por elementos.
    pub replaced: usize,
    /// Trazos que se quedan como tinta (no entendidos o ya no están).
    pub kept: usize,
}

impl Summary {
    pub fn message(&self) -> String {
        let total = self.nodes + self.edges + self.texts + self.shapes;
        if total == 0 {
            return "La IA no ha reconocido nada que convertir.".into();
        }
        let mut parts = Vec::new();
        let mut put = |n: usize, one: &str, many: &str| {
            if n > 0 {
                parts.push(format!("{n} {}", if n == 1 { one } else { many }));
            }
        };
        put(self.nodes, "figura", "figuras");
        put(self.edges, "conector", "conectores");
        put(self.texts, "texto", "textos");
        put(self.shapes, "forma", "formas");
        let mut m = format!("Pasado a limpio: {}.", parts.join(", "));
        if self.kept > 0 {
            m.push_str(&format!(" {} trazo{} se queda{} como estaba{}.", self.kept, s(self.kept), n(self.kept), s(self.kept)));
        }
        m.push_str(" ⌘Z para deshacer.");
        m
    }
}

fn s(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}
fn n(k: usize) -> &'static str {
    if k == 1 { "" } else { "n" }
}

/// Mismo trazo (mismos puntos): para reencontrar en el documento los
/// trazos que se enviaron.
fn same_stroke(a: &Stroke, b: &Stroke) -> bool {
    a.points.len() == b.points.len()
        && a.points.iter().zip(&b.points).all(|(p, q)| p.x == q.x && p.y == q.y)
}

fn is_opaque_color(c: [u8; 4]) -> [u8; 4] {
    [c[0], c[1], c[2], 255]
}

/// Aplica el plan al documento. `color`: color por defecto (el elegido en
/// la barra) si un elemento no tiene trazos de los que sacarlo. `px`: cuánto
/// mide un píxel de pantalla en el mundo (para las formas generadas).
pub fn apply(doc: &mut Doc, req: &Request, plan: &Plan, color: [u8; 4], px: f32) -> Summary {
    let n_strokes = req.strokes.len();
    let valid = |v: &[i64]| -> Vec<usize> {
        let mut out: Vec<usize> = v.iter().filter_map(|&k| usize::try_from(k).ok()).filter(|&k| k < n_strokes).collect();
        out.sort_unstable();
        out.dedup();
        out
    };
    let union = |ks: &[usize]| -> Option<Rect> {
        let mut b = Rect::NOTHING;
        for &k in ks {
            b = b.union(stroke_box(&req.strokes[k]));
        }
        b.is_finite().then_some(b).filter(|b| b.width() >= 0.0 && b.height() >= 0.0)
    };
    let box_world = |e: &Element| -> Option<Rect> {
        (e.bbox.len() == 4 && e.bbox[2] > 0.0 && e.bbox[3] > 0.0)
            .then(|| Rect::from_min_max(req.to_world(e.bbox[0], e.bbox[1]), req.to_world(e.bbox[0] + e.bbox[2], e.bbox[1] + e.bbox[3])))
    };
    let color_of = |ks: &[usize]| ks.first().map_or(color, |&k| is_opaque_color(req.strokes[k].color));
    let width_of = |ks: &[usize]| {
        if ks.is_empty() { 3.0 } else { ks.iter().map(|&k| avg_width(&req.strokes[k])).sum::<f32>() / ks.len() as f32 }
    };
    // Tamaño de letra a partir de lo que ocupa lo escrito a mano.
    let text_size = |ks: &[usize], text: &str, fallback: f32| -> f32 {
        match union(ks) {
            Some(b) if b.height() > 1.0 => {
                let lines = text.lines().count().max(1) as f32;
                (b.height() / lines * 0.8).clamp(12.0, 96.0)
            }
            _ => fallback,
        }
    };

    let mut used: HashSet<usize> = HashSet::new();
    let mut new_items: Vec<Item> = Vec::new();
    let mut refs: HashMap<String, u64> = HashMap::new();
    let mut sum = Summary::default();
    let existing_nodes: HashSet<u64> =
        doc.items.iter().filter_map(|it| if let Item::Node(n) = it { Some(n.id) } else { None }).collect();

    // Primero las figuras (los conectores las necesitan).
    for e in plan.elements.iter().filter(|e| e.kind == "node") {
        let all = valid(&e.strokes);
        let outline = valid(&e.outline);
        let Some(rect) = union(&outline).filter(|r| r.width() > 4.0 || r.height() > 4.0).or_else(|| box_world(e)) else { continue };
        let kind = match e.shape.as_str() {
            "round_rect" => NodeKind::RoundRect,
            "ellipse" => NodeKind::Ellipse,
            "diamond" => NodeKind::Diamond,
            "cylinder" => NodeKind::Cylinder,
            "document" => NodeKind::Document,
            "note" => NodeKind::Note,
            "cloud" => NodeKind::Cloud,
            "zone" => NodeKind::Zone,
            "icon" => find_icon(&e.icon).map_or(NodeKind::Rect, NodeKind::Icon),
            _ => NodeKind::Rect,
        };
        let id = doc.new_id();
        let mut node = Node::new(id, kind, rect.center(), color_of(&outline));
        let mut r = rect;
        if r.width() < 20.0 || r.height() < 20.0 {
            r = Rect::from_center_size(r.center(), r.size().max(vec2(20.0, 20.0)));
        }
        node.set_rect(r);
        let label = e.text.trim();
        if !label.is_empty() || !matches!(kind, NodeKind::Icon(_)) {
            node.text = label.to_owned();
        }
        let label_strokes: Vec<usize> = all.iter().copied().filter(|k| !outline.contains(k)).collect();
        if !node.text.is_empty() {
            node.text_size = text_size(&label_strokes, &node.text, node.text_size);
        }
        if !e.id.is_empty() {
            refs.insert(e.id.clone(), id);
        }
        used.extend(all.iter().chain(&outline));
        new_items.push(Item::Node(node));
        sum.nodes += 1;
    }

    // Textos sueltos y formas.
    for e in &plan.elements {
        let all = valid(&e.strokes);
        let outline = valid(&e.outline);
        match e.kind.as_str() {
            "text" => {
                let text = e.text.trim();
                if text.is_empty() {
                    continue;
                }
                let Some(b) = union(&all).or_else(|| box_world(e)) else { continue };
                let size = text_size(&all, text, 24.0);
                new_items.push(Item::Text(TextBox { pos: [b.min.x, b.min.y], text: text.to_owned(), size, color: color_of(&all) }));
                used.extend(&all);
                sum.texts += 1;
            }
            "shape" => {
                let kind = match e.shape.as_str() {
                    "triangle" => ShapeKind::Triangle,
                    "hexagon" => ShapeKind::Hexagon,
                    "star" => ShapeKind::Star,
                    "diamond" => ShapeKind::Diamond,
                    "ellipse" => ShapeKind::Ellipse,
                    "rect" => ShapeKind::Rect,
                    _ => continue,
                };
                let src = if outline.is_empty() { &all } else { &outline };
                let Some(b) = union(src).or_else(|| box_world(e)) else { continue };
                let width = width_of(src);
                let pts = shapes::shape_outline(kind, b.min, b.max, Mods::default(), width, px).dense(shapes::SPACING_PX * px);
                new_items.push(Item::Stroke(shapes::stroke_from(&pts, width, color_of(src), false)));
                used.extend(all.iter().chain(&outline));
                sum.shapes += 1;
            }
            _ => {}
        }
    }

    // Conectores.
    for e in plan.elements.iter().filter(|e| e.kind == "edge") {
        let all = valid(&e.strokes);
        let outline = valid(&e.outline);
        let end_of = |r: &str, p: &[f32]| -> Option<End> {
            if let Some(&id) = refs.get(r) {
                return Some(End::Node { node: id, side: None });
            }
            if let Some(id) = r.strip_prefix('n').and_then(|s| s.parse::<u64>().ok()).filter(|id| existing_nodes.contains(id)) {
                return Some(End::Node { node: id, side: None });
            }
            (p.len() == 2).then(|| End::free(req.to_world(p[0], p[1])))
        };
        let (Some(from), Some(to)) = (end_of(&e.from, &e.start), end_of(&e.to, &e.end)) else { continue };
        if from == to {
            continue;
        }
        let mut edge = Edge::new(doc.new_id(), from, to, color_of(&outline));
        edge.route = match e.route.as_str() {
            "orthogonal" => Route::Orthogonal,
            "curved" => Route::Curved,
            _ => Route::Straight,
        };
        edge.start_cap = if e.arrow_start { Cap::Arrow } else { Cap::None };
        edge.end_cap = if e.arrow_end { Cap::Arrow } else { Cap::None };
        edge.dashed = e.dashed;
        edge.label = e.text.trim().replace('\n', " ");
        used.extend(all.iter().chain(&outline));
        new_items.push(Item::Edge(edge));
        sum.edges += 1;
    }

    // Quitar los trazos usados (buscándolos por sus puntos) y añadir lo nuevo.
    let mut remove: Vec<usize> = Vec::new();
    for &k in &used {
        let want = &req.strokes[k];
        if let Some(i) = doc.items.iter().position(|it| matches!(it, Item::Stroke(s) if same_stroke(s, want))) {
            remove.push(i);
        }
    }
    remove.sort_unstable();
    remove.dedup();
    for &i in remove.iter().rev() {
        doc.items.remove(i);
    }
    sum.replaced = remove.len();
    sum.kept = n_strokes - used.len();
    doc.items.extend(new_items);
    sum
}

/// Icono del catálogo por nombre (o palabra clave), sin mayúsculas ni tildes.
fn find_icon(name: &str) -> Option<icons::IconKind> {
    let norm = |s: &str| {
        s.to_lowercase()
            .chars()
            .map(|c| match c {
                'á' => 'a',
                'é' => 'e',
                'í' => 'i',
                'ó' => 'o',
                'ú' => 'u',
                c => c,
            })
            .collect::<String>()
    };
    let want = norm(name.trim());
    if want.is_empty() {
        return None;
    }
    let cat = icons::catalog();
    cat.iter()
        .find(|i| norm(i.name) == want)
        .or_else(|| cat.iter().find(|i| i.keywords.iter().any(|k| norm(k) == want)))
        .map(|i| i.kind)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::StrokePoint;

    fn stroke(pts: &[(f32, f32)]) -> Stroke {
        Stroke {
            points: pts.iter().map(|&(x, y)| StrokePoint { x, y, w: 3.0 }).collect(),
            color: [10, 132, 255, 255],
            highlighter: false,
            cache: Default::default(),
            parent: None,
        }
    }

    /// Dos cajas dibujadas a mano, una flecha entre ellas y un texto suelto.
    fn sketch() -> Doc {
        let mut doc = Doc::default();
        let boxed = |x: f32, y: f32| stroke(&[(x, y), (x + 100.0, y + 2.0), (x + 98.0, y + 60.0), (x - 1.0, y + 58.0), (x + 1.0, y + 1.0)]);
        doc.items.push(Item::Stroke(boxed(0.0, 0.0))); // s0
        doc.items.push(Item::Stroke(stroke(&[(20.0, 20.0), (40.0, 40.0)]))); // s1: «Web» escrito dentro
        doc.items.push(Item::Stroke(boxed(300.0, 0.0))); // s2
        doc.items.push(Item::Stroke(stroke(&[(105.0, 30.0), (295.0, 30.0)]))); // s3: flecha
        doc.items.push(Item::Stroke(stroke(&[(0.0, 200.0), (80.0, 230.0)]))); // s4: texto suelto
        doc.items.push(Item::Stroke(stroke(&[(500.0, 500.0), (520.0, 480.0)]))); // s5: garabato
        doc
    }

    fn el(kind: &str) -> Element {
        Element { kind: kind.into(), route: "straight".into(), ..Default::default() }
    }

    #[test]
    fn prepara_imagen_y_lista_de_trazos() {
        let doc = sketch();
        let req = prepare(&doc, Rect::from_min_max(pos2(-50.0, -50.0), pos2(600.0, 600.0))).unwrap();
        assert_eq!(req.strokes.len(), 6);
        assert!(req.png.starts_with(b"\x89PNG"), "debe ser un PNG");
        assert!(req.prompt.contains("s0: box") && req.prompt.contains("s5: box"));
        assert!(req.prompt.contains("closed"), "la caja dibujada es un trazo cerrado");
        // Fuera de la zona no entra nada.
        assert!(prepare(&doc, Rect::from_min_max(pos2(2000.0, 2000.0), pos2(2100.0, 2100.0))).is_none());
    }

    #[test]
    fn el_esquema_es_estricto() {
        let s = schema();
        let item = &s["properties"]["elements"]["items"];
        let props = item["properties"].as_object().unwrap();
        let req: Vec<&str> = item["required"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
        // Salidas estructuradas estrictas: todo campo es obligatorio.
        for k in props.keys() {
            assert!(req.contains(&k.as_str()), "falta {k} en required");
        }
        // Y lo que devuelve el esquema se puede leer.
        let plan = parse(r#"{"elements":[{"id":"e1","kind":"node","shape":"rect","icon":"","text":"Web","strokes":[0,1],"outline":[0],"box":[1,2,3,4],"from":"","to":"","start":[0,0],"end":[0,0],"arrow_start":false,"arrow_end":false,"dashed":false,"route":"straight"}]}"#).unwrap();
        assert_eq!(plan.elements[0].bbox, vec![1.0, 2.0, 3.0, 4.0]);
    }

    #[test]
    fn convierte_cajas_flecha_y_texto() {
        let mut doc = sketch();
        let req = prepare(&doc, Rect::from_min_max(pos2(-50.0, -50.0), pos2(600.0, 600.0))).unwrap();
        let plan = Plan {
            elements: vec![
                Element { id: "e1".into(), shape: "rect".into(), text: "Web".into(), strokes: vec![0, 1], outline: vec![0], ..el("node") },
                Element { id: "e2".into(), shape: "cylinder".into(), text: "BD".into(), strokes: vec![2], outline: vec![2], ..el("node") },
                Element { from: "e1".into(), to: "e2".into(), arrow_end: true, strokes: vec![3], outline: vec![3], ..el("edge") },
                Element { text: "nota".into(), strokes: vec![4], ..el("text") },
                // Índices fuera de rango o repetidos: se ignoran sin romper nada.
                Element { text: "x".into(), strokes: vec![99, -1], ..el("text") },
            ],
        };
        let sum = apply(&mut doc, &req, &plan, [0, 0, 0, 255], 1.0);
        assert_eq!(sum, Summary { nodes: 2, edges: 1, texts: 1, shapes: 0, replaced: 5, kept: 1 });
        // Queda solo el garabato como tinta.
        assert_eq!(doc.items.iter().filter(|i| matches!(i, Item::Stroke(_))).count(), 1);
        let nodes: Vec<&Node> = doc.items.iter().filter_map(|i| if let Item::Node(n) = i { Some(n) } else { None }).collect();
        // La caja sale de los trazos, no de una estimación.
        let web = nodes.iter().find(|n| n.text == "Web").unwrap();
        assert_eq!(web.kind, NodeKind::Rect);
        assert!((web.rect[0] - -1.0).abs() < 0.01 && (web.rect[2] - 101.0).abs() < 0.01, "{:?}", web.rect);
        assert_eq!(web.stroke, [10, 132, 255, 255], "conserva el color de la tinta");
        let bd = nodes.iter().find(|n| n.text == "BD").unwrap();
        assert_eq!(bd.kind, NodeKind::Cylinder);
        // La flecha va enganchada a las dos figuras.
        let edge = doc.items.iter().find_map(|i| if let Item::Edge(e) = i { Some(e) } else { None }).unwrap();
        assert_eq!(edge.from, End::Node { node: web.id, side: None });
        assert_eq!(edge.to, End::Node { node: bd.id, side: None });
        assert_eq!((edge.start_cap, edge.end_cap, edge.route), (Cap::None, Cap::Arrow, Route::Straight));
        assert!(doc.items.iter().any(|i| matches!(i, Item::Text(t) if t.text == "nota")));
        assert!(sum.message().contains("2 figuras, 1 conector, 1 texto"));
    }

    #[test]
    fn si_mientras_tanto_se_borra_un_trazo_no_se_borra_otro() {
        let mut doc = sketch();
        let req = prepare(&doc, Rect::from_min_max(pos2(-50.0, -50.0), pos2(600.0, 600.0))).unwrap();
        doc.items.remove(0); // el usuario borra la primera caja antes de que llegue la respuesta
        let plan = Plan { elements: vec![Element { id: "e1".into(), shape: "rect".into(), strokes: vec![0], outline: vec![0], ..el("node") }] };
        let sum = apply(&mut doc, &req, &plan, [0, 0, 0, 255], 1.0);
        assert_eq!(sum.replaced, 0);
        assert_eq!(doc.items.iter().filter(|i| matches!(i, Item::Stroke(_))).count(), 5, "los demás trazos siguen");
    }

    #[test]
    fn conector_a_una_figura_que_ya_existia_y_formas() {
        let mut doc = sketch();
        let id = doc.new_id();
        doc.items.push(Item::Node(Node::new(id, NodeKind::Rect, pos2(400.0, 300.0), [0, 0, 0, 255])));
        let req = prepare(&doc, Rect::from_min_max(pos2(-50.0, -50.0), pos2(600.0, 600.0))).unwrap();
        assert!(req.prompt.contains(&format!("n{id}:")));
        let plan = Plan {
            elements: vec![
                Element { from: "".into(), to: format!("n{id}"), start: vec![10.0, 10.0], strokes: vec![3], outline: vec![3], ..el("edge") },
                Element { shape: "triangle".into(), strokes: vec![5], outline: vec![5], ..el("shape") },
                // Un conector que no va a ningún sitio se descarta.
                Element { from: "zz".into(), to: "".into(), ..el("edge") },
            ],
        };
        let sum = apply(&mut doc, &req, &plan, [0, 0, 0, 255], 1.0);
        assert_eq!((sum.edges, sum.shapes), (1, 1));
        let edge = doc.items.iter().find_map(|i| if let Item::Edge(e) = i { Some(e) } else { None }).unwrap();
        assert!(edge.from.is_free());
        assert_eq!(edge.to.node_id(), Some(id));
    }

    #[test]
    fn iconos_por_nombre_o_palabra_clave() {
        let first = &icons::catalog()[0];
        assert_eq!(find_icon(&first.name.to_uppercase()), Some(first.kind));
        assert_eq!(find_icon(""), None);
        assert_eq!(find_icon("no-existe-este-icono"), None);
    }
}
