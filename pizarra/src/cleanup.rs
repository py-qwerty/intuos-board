//! «Pasar a limpio con IA»: un diagrama dibujado a mano se convierte en
//! elementos de la propia pizarra (figuras, iconos, relaciones y textos).
//!
//! Cómo funciona:
//!
//! ```text
//! 1. preparar   zona elegida → trazos que caen dentro + figuras que ya había
//!               → PNG en blanco y negro + lista numerada de trazos (s0, s1…)
//! 2. preguntar  Claude mira la imagen y escribe un programa en el lenguaje
//!               de esquemas (`esquema.rs`). Lo pasa por la herramienta
//!               `compilar`, que le dice qué está mal (con línea y pista) y
//!               qué se va a crear; corrige hasta que compila sin errores.
//! 3. aplicar    se vuelve a compilar aquí y los elementos se añaden en un
//!               solo paso de deshacer; los trazos sustituidos se quitan.
//! ```
//!
//! Aquí no hay interfaz ni red (eso está en `app/cleanup_ui.rs` y `ai.rs`):
//! solo datos y cálculos, con tests.

use crate::esquema::{self, Context, Output};
use crate::icons;
use crate::lazo;
use crate::model::{Doc, Item, Stroke};
use crate::nodes::Node;
use eframe::egui::{Pos2, Rect, pos2, vec2};
use resvg::tiny_skia;

/// Lado mayor de la imagen que se manda.
const IMAGE_LONG_SIDE: f32 = 1400.0;

// ===================================================================== 1. preparar

/// Todo lo necesario para preguntar y, después, para aplicar la respuesta.
pub struct Request {
    pub svg_size: Option<[u32; 2]>,
    /// Imagen PNG de la zona, tal cual (para reconocer el dibujo).
    pub png: Vec<u8>,
    /// La misma zona con cada trazo de un color y su número al lado (para
    /// saber qué trazo es cada `s<n>`).
    pub png_numbers: Vec<u8>,
    /// Texto que acompaña a la imagen (lista de trazos, figuras e iconos).
    pub prompt: String,
    /// Contra qué se compila el programa (trazos, figuras, límites…).
    pub ctx: Context,
    /// Contorno de la zona elegida (mundo). En modo SVG se vacía entera al
    /// insertar el dibujo.
    pub zone: Vec<Pos2>,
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
/// sobre una nota adhesiva, no; y tiene que caer dentro del contorno.
fn eligible(s: &Stroke, zone: &[Pos2]) -> bool {
    !s.highlighter && s.parent.is_none() && s.points.len() >= 2 && lazo::contains(zone, stroke_box(s).center())
}

/// Contorno de un rectángulo (para elegir «todo lo visible»).
pub fn rect_zone(r: Rect) -> Vec<Pos2> {
    vec![r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom()]
}

/// Figuras aisladas grandes o flechas con dos extremos inequívocos.
pub fn local_program(doc: &Doc, zone: &[Pos2], px: f32) -> Option<String> {
    use crate::shapes::{Found, recognize};
    let mut selected = doc.items.iter().filter_map(|it| match it {
        Item::Stroke(s) if eligible(s, zone) => Some(s),
        _ => None,
    });
    let stroke = selected.next()?;
    if selected.next().is_some() {
        return None;
    }
    let pts: Vec<_> = stroke.points.iter().map(|p| pos2(p.x, p.y)).collect();
    let nodes: Vec<_> = doc
        .items
        .iter()
        .filter_map(|it| match it {
            Item::Node(n) if lazo::contains(zone, n.rect().center()) => Some(n),
            _ => None,
        })
        .collect();
    if !nodes.is_empty() {
        let Found::Arrow { a, b } = recognize(&pts, 0.35, false, px)? else { return None };
        let endpoint = |point| {
            let mut candidates = nodes.iter().filter(|n| n.rect().expand(14.0 * px).contains(point) && !n.rect().shrink(14.0 * px).contains(point));
            let id = candidates.next()?.id;
            candidates.next().is_none().then_some(id)
        };
        let (from, to) = (endpoint(a)?, endpoint(b)?);
        return (from != to).then(|| format!("n{from} -> n{to} @ s0"));
    }
    let b = stroke_box(stroke);
    if b.width().min(b.height()) < 64.0 * px {
        return None;
    }
    if pts[0].distance(*pts.last()?) > b.width().min(b.height()) * 0.12 {
        return None;
    }
    match recognize(&pts, 0.35, true, px)? {
        Found::Rect { corners }
            if corners
                .iter()
                .all(|p| (p.x - b.min.x).min(b.max.x - p.x).abs() < b.width() * 0.06 && (p.y - b.min.y).min(b.max.y - p.y).abs() < b.height() * 0.06) =>
        {
            Some(r#"fig = caja("") @ s0"#.to_owned())
        }
        Found::Ellipse { rx, ry, angle, .. } if (rx - ry).abs() < rx * 0.08 || (2.0 * angle).sin().abs() < 0.15 => Some(r#"fig = elipse("") @ s0"#.to_owned()),
        _ => None,
    }
}

/// Las mismas figuras sencillas también se pueden insertar como SVG sin red.
pub fn local_svg(req: &Request) -> Option<String> {
    use crate::shapes::{Found, recognize};
    let [w, h] = req.svg_size?;
    let ctx = &req.ctx;
    let [s] = ctx.strokes.as_slice() else { return None };
    let pts: Vec<_> = s.points.iter().map(|p| pos2(p.x, p.y)).collect();
    let b = stroke_box(s);
    let p = to_img(ctx, b.min);
    let c = to_img(ctx, b.center());
    let size = b.size() * ctx.scale;
    let shape = match recognize(&pts, 0.35, ctx.existing.is_empty(), ctx.px)? {
        Found::Rect { .. } => format!(r#"<rect x="{}" y="{}" width="{}" height="{}"/>"#, p.x, p.y, size.x, size.y),
        Found::Ellipse { .. } => format!(r#"<ellipse cx="{}" cy="{}" rx="{}" ry="{}"/>"#, c.x, c.y, size.x / 2., size.y / 2.),
        Found::Arrow { a, b } => {
            let (a, b) = (to_img(ctx, a), to_img(ctx, b));
            let u = (b - a).normalized() * (a.distance(b) * 0.15).min(18.0 * ctx.px * ctx.scale);
            let l = b - u + u.rot90() * 0.55;
            let r = b - u - u.rot90() * 0.55;
            format!(r#"<path d="M{} {} L{} {} M{} {} L{} {} L{} {}"/>"#, a.x, a.y, b.x, b.y, l.x, l.y, b.x, b.y, r.x, r.y)
        }
        _ => return None,
    };
    let [r, g, b, _] = s.color;
    let width = (avg_width(s) * ctx.scale).max(1.);
    Some(format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}" fill="none" stroke="#{r:02x}{g:02x}{b:02x}" stroke-width="{width}" stroke-linejoin="round" stroke-linecap="round">{shape}</svg>"##
    ))
}

/// Las coordenadas bastan si hay pocos trazos y sus cajas están separadas.
fn needs_numbers(ctx: &Context) -> bool {
    let strokes = &ctx.strokes;
    strokes.len() > 6
        || strokes.iter().enumerate().any(|(i, s)| {
            let b = stroke_box(s).expand(8.0 / ctx.scale);
            strokes[..i].iter().any(|other| b.intersects(stroke_box(other)))
        })
}

impl Request {
    pub fn system(&self) -> String {
        if self.svg_size.is_some() { crate::svg::SYSTEM.into() } else { system() }
    }

    pub fn images(&self) -> Vec<Vec<u8>> {
        [&self.png, &self.png_numbers].into_iter().filter(|v| !v.is_empty()).cloned().collect()
    }
}

/// Prepara la petición para la zona `zone` (contorno cerrado, mundo; puede
/// ser un lazo a mano alzada). `color`: el de la barra (para lo que no sale
/// de un trazo). `px`: cuánto mide un píxel de pantalla en el mundo. `None`
/// si no hay trazos.
pub fn prepare(doc: &Doc, zone: &[Pos2], color: [u8; 4], px: f32) -> Option<Request> {
    prepare_request(doc, zone, color, px, true)
}

pub fn prepare_request(doc: &Doc, zone: &[Pos2], color: [u8; 4], px: f32, remote: bool) -> Option<Request> {
    prepare_mode(doc, zone, color, px, remote, false)
}

pub fn prepare_mode(doc: &Doc, zone: &[Pos2], color: [u8; 4], px: f32, remote: bool, svg: bool) -> Option<Request> {
    let zone_box = lazo::bounds(zone);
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
    let nodes: Vec<Node> = doc
        .items
        .iter()
        .filter_map(|it| match it {
            Item::Node(n) if lazo::contains(zone, n.rect().center()) => Some(n.clone()),
            _ => None,
        })
        .collect();
    // Textos e imágenes de la zona: no se tocan, pero un texto nuevo no puede pisarlos.
    let obstacles: Vec<Rect> = doc
        .items
        .iter()
        .filter_map(|it| match it {
            Item::Text(t) => Some(t.world_rect()),
            Item::Image(im) => Some(Rect::from_min_size(pos2(im.pos[0], im.pos[1]), vec2(im.size[0], im.size[1]))),
            _ => None,
        })
        .filter(|r| r.intersects(zone_box))
        .collect();

    // Lo que se manda: lo que ocupan los trazos y las figuras, con margen.
    let mut b = Rect::NOTHING;
    for s in &strokes {
        b = b.union(stroke_box(s));
    }
    for n in &nodes {
        b = b.union(n.rect());
    }
    let b = b.expand(24.0);
    let scale = (IMAGE_LONG_SIDE / b.width().max(b.height())).min(4.0);
    let ctx = Context {
        strokes,
        origin: b.min,
        scale,
        // Lo nuevo no puede salirse de la zona elegida (ni de lo dibujado, si
        // la zona era más pequeña).
        bounds: zone_box.union(b),
        existing: nodes,
        obstacles,
        next_id: doc.next_id,
        color,
        px,
    };
    let (w, h) = ((b.width() * scale).ceil().max(1.) as u32, (b.height() * scale).ceil().max(1.) as u32);
    let svg_size = svg.then_some([w, h]);
    if !remote {
        return Some(Request { svg_size, png: vec![], png_numbers: vec![], prompt: String::new(), ctx, zone: zone.to_vec() });
    }

    let png = render_png(&ctx, w.max(1), h.max(1), false);
    if svg {
        let color = if doc.background.paper.is_dark() { "#F1F5F9" } else { "#172033" };
        let prompt = format!(
            "El boceto ocupa {w} × {h} píxeles en la imagen (solo como referencia: el diagrama limpio tiene el tamaño que tú elijas). Color de tinta: {color}. Fondo transparente. Primero di en una línea qué representa el boceto; después llama a compilar."
        );
        return Some(Request { svg_size, png, png_numbers: vec![], prompt, ctx, zone: zone.to_vec() });
    }
    let png_numbers = if needs_numbers(&ctx) { render_png(&ctx, w.max(1), h.max(1), true) } else { Vec::new() };
    let prompt = describe(&ctx, w, h);
    Some(Request { svg_size, png, png_numbers, prompt, ctx, zone: zone.to_vec() })
}

fn to_img(ctx: &Context, p: Pos2) -> Pos2 {
    ((p - ctx.origin) * ctx.scale).to_pos2()
}

/// Colores bien distintos entre sí para numerar los trazos.
const PALETTE: [(u8, u8, u8); 10] =
    [(230, 25, 75), (0, 130, 200), (60, 160, 40), (245, 130, 48), (145, 30, 180), (0, 150, 150), (200, 30, 200), (128, 90, 30), (0, 0, 128), (128, 128, 0)];

/// Alto de la letra de los números de los trazos (píxeles de la imagen).
const LABEL_PX: f32 = 19.0;

fn label_text(n: usize) -> String {
    format!("s{n}")
}

/// Caja que ocupa la etiqueta del trazo `n` con su esquina en `at`
/// (Hack es monoespaciada: 0,6 em por letra).
fn label_box(n: usize, at: Pos2) -> Rect {
    let w = label_text(n).len() as f32 * LABEL_PX * 0.6 + 8.0;
    Rect::from_min_size(at, vec2(w, LABEL_PX + 6.0))
}

/// Escribe `text` con la fuente Hack de egui en `at` (esquina de arriba a
/// la izquierda), del color `rgb`, mezclándolo con lo que haya debajo.
fn draw_text(pm: &mut tiny_skia::Pixmap, text: &str, at: Pos2, px: f32, rgb: (u8, u8, u8)) {
    use ab_glyph::{Font, FontRef, ScaleFont};
    let defs = eframe::egui::FontDefinitions::default();
    let Some(data) = defs.font_data.get("Hack") else { return };
    let bytes: &[u8] = data.font.as_ref().as_ref();
    let Ok(font) = FontRef::try_from_slice(bytes) else { return };
    let sf = font.as_scaled(px);
    let (w, h) = (pm.width(), pm.height());
    let pixels = pm.data_mut();
    let mut x = at.x;
    for ch in text.chars() {
        let id = sf.glyph_id(ch);
        let glyph = id.with_scale_and_position(px, ab_glyph::point(x, at.y + sf.ascent()));
        x += sf.h_advance(id);
        let Some(og) = font.outline_glyph(glyph) else { continue };
        let b = og.px_bounds();
        og.draw(|gx, gy, cov| {
            let (px_x, px_y) = (b.min.x as i64 + gx as i64, b.min.y as i64 + gy as i64);
            if px_x < 0 || px_y < 0 || px_x >= w as i64 || px_y >= h as i64 {
                return;
            }
            let i = (px_y as usize * w as usize + px_x as usize) * 4;
            let c = cov.clamp(0.0, 1.0);
            for (k, v) in [rgb.0, rgb.1, rgb.2].into_iter().enumerate() {
                pixels[i + k] = (v as f32 * c + pixels[i + k] as f32 * (1.0 - c)).round() as u8;
            }
            pixels[i + 3] = 255;
        });
    }
}

/// Dónde poner el número de cada trazo: junto a su principio, sin pisar
/// otros números (se prueba alrededor) y dentro de la imagen.
fn label_spots(starts: &[Pos2], w: f32, h: f32) -> Vec<Pos2> {
    let mut taken: Vec<Rect> = Vec::new();
    let mut out = Vec::new();
    for (k, p) in starts.iter().enumerate() {
        // Primero pegado al principio del trazo; si no cabe, en anillos cada
        // vez más lejos.
        let mut tries = vec![vec2(4.0, -26.0), vec2(4.0, 4.0), vec2(-30.0, -26.0), vec2(-30.0, 4.0)];
        for ring in 1..=8 {
            let r = ring as f32 * 26.0;
            for a in 0..16 {
                let t = a as f32 / 16.0 * std::f32::consts::TAU;
                tries.push(vec2(t.cos() * r * 1.6, t.sin() * r) - vec2(10.0, 11.0));
            }
        }
        let fit = |at: Pos2| {
            let b = label_box(k, at);
            pos2(at.x.clamp(0.0, (w - b.width()).max(0.0)), at.y.clamp(0.0, (h - b.height()).max(0.0)))
        };
        let at = tries.iter().map(|d| fit(*p + *d)).find(|at| !taken.iter().any(|t| t.intersects(label_box(k, *at)))).unwrap_or_else(|| fit(*p + tries[0]));
        taken.push(label_box(k, at));
        out.push(at);
    }
    out
}

/// Dibuja la zona. Sin `numbers`: los trazos en negro y las figuras que ya
/// existían en gris (con su contorno, para que se vea a qué se conectan).
/// Con `numbers`: cada trazo de un color y su número al lado.
fn render_png(ctx: &Context, w: u32, h: u32, numbers: bool) -> Vec<u8> {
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
    for n in &ctx.existing {
        let r = n.rect();
        let pts: Vec<Pos2> = [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()].iter().map(|p| to_img(ctx, *p)).collect();
        draw(&mut pm, &paint, &pts, 2.0);
    }
    paint.set_color_rgba8(0, 0, 0, 255);
    for (k, s) in ctx.strokes.iter().enumerate() {
        if numbers {
            let (r, g, b) = PALETTE[k % PALETTE.len()];
            paint.set_color_rgba8(r, g, b, 255);
        }
        let pts: Vec<Pos2> = s.points.iter().map(|p| to_img(ctx, pos2(p.x, p.y))).collect();
        draw(&mut pm, &paint, &pts, (avg_width(s) * ctx.scale).clamp(1.5, 8.0));
    }
    if numbers {
        let starts: Vec<Pos2> = ctx.strokes.iter().map(|s| to_img(ctx, pos2(s.points[0].x, s.points[0].y))).collect();
        for (k, at) in label_spots(&starts, w as f32, h as f32).into_iter().enumerate() {
            let (r, g, b) = PALETTE[k % PALETTE.len()];
            // Fondo blanco con borde del color del trazo, y una línea fina
            // hasta el principio del trazo.
            let bx = label_box(k, at);
            if let Some(rect) = tiny_skia::Rect::from_xywh(bx.min.x, bx.min.y, bx.width(), bx.height()) {
                paint.set_color_rgba8(255, 255, 255, 235);
                pm.fill_rect(rect, &paint, tiny_skia::Transform::identity(), None);
            }
            paint.set_color_rgba8(r, g, b, 255);
            draw(&mut pm, &paint, &[bx.left_top(), bx.right_top(), bx.right_bottom(), bx.left_bottom(), bx.left_top()], 1.0);
            let near = bx.center() + (starts[k] - bx.center()).normalized() * (bx.width().max(bx.height()) * 0.5);
            if (starts[k] - bx.center()).length() > bx.width() {
                draw(&mut pm, &paint, &[near, starts[k]], 1.0);
            }
            draw_text(&mut pm, &label_text(k), bx.min + vec2(4.0, 2.0), LABEL_PX, (r, g, b));
        }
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
fn describe(ctx: &Context, w: u32, h: u32) -> String {
    let view = if needs_numbers(ctx) {
        "Imagen 1: dibujo limpio. Imagen 2: los mismos trazos coloreados y numerados junto a su inicio."
    } else {
        "Solo imagen limpia. Identifica los trazos por sus coordenadas."
    };
    let mut t = format!("{view} {w}×{h} px. Coordenadas en píxeles de la imagen (x hacia la derecha, y hacia abajo).\n\nTrazos ({}):\n", ctx.strokes.len());
    for (k, s) in ctx.strokes.iter().enumerate() {
        let b = stroke_box(s);
        let (a, z) = (s.points[0], s.points[s.points.len() - 1]);
        let (min, max) = (to_img(ctx, b.min), to_img(ctx, b.max));
        let (pa, pz) = (to_img(ctx, pos2(a.x, a.y)), to_img(ctx, pos2(z.x, z.y)));
        let closed = (pa - pz).length() < 0.15 * (max - min).length().max(1.0);
        t.push_str(&format!(
            "s{k}: caja [{:.0},{:.0} {:.0}×{:.0}] empieza ({:.0},{:.0}) acaba ({:.0},{:.0}){}\n",
            min.x,
            min.y,
            max.x - min.x,
            max.y - min.y,
            pa.x,
            pa.y,
            pz.x,
            pz.y,
            if closed { " cerrado" } else { "" }
        ));
    }
    if !ctx.existing.is_empty() {
        t.push_str("\nFiguras que ya existen (en gris; se pueden relacionar con ellas por su nombre n<número>, NO las vuelvas a crear):\n");
        for n in &ctx.existing {
            let r = n.rect();
            let (min, max) = (to_img(ctx, r.min), to_img(ctx, r.max));
            t.push_str(&format!("n{}: {:?} caja [{:.0},{:.0} {:.0}×{:.0}] texto {:?}\n", n.id, n.kind, min.x, min.y, max.x - min.x, max.y - min.y, n.text));
        }
    }
    t
}

/// Prefijo fijo reutilizable. El compilador sigue aceptando todos los alias.
pub fn system() -> String {
    let names = icons::catalog().iter().map(|i| i.name).collect::<Vec<_>>().join(", ");
    format!("{SYSTEM}\nBiblioteca de iconos (usa estos nombres): {names}")
}

// ===================================================================== 2. preguntar

/// Nombre de la herramienta que usa la IA.
pub const TOOL: &str = "compilar";

pub const TOOL_DESCRIPTION: &str = "Compila un programa del lenguaje de esquemas contra el dibujo y devuelve los errores \
(con línea y cómo arreglarlos), los avisos y un informe de lo que se crearía: qué figuras, qué une cada relación, \
cuántas líneas ocupa cada texto y si cabe. Manda siempre el programa ENTERO. Solo se aplica un programa que compile sin errores.";

/// Esquema de la entrada de la herramienta.
pub fn tool_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["programa"],
        "properties": {
            "programa": { "type": "string", "description": "El programa completo, una sentencia por línea." }
        }
    })
}

/// Compila lo que manda la IA y devuelve (respuesta para ella, ¿sin errores?).
#[cfg(test)]
fn run_tool(input: &serde_json::Value, ctx: &Context) -> (String, bool) {
    let v = validate(input, ctx);
    (v.feedback, v.errors == 0)
}

pub fn validate(input: &serde_json::Value, ctx: &Context) -> crate::ai::Validation {
    use crate::ai::Validation;
    let Some(src) = input.get("programa").and_then(|v| v.as_str()) else {
        return Validation { feedback: "Falta el programa".into(), errors: 1, warnings: 0 };
    };
    let out = esquema::compile(src, ctx);
    Validation { feedback: out.feedback(), errors: out.errors(), warnings: out.diags.len() - out.errors() }
}

/// Instrucciones para la IA: el lenguaje y qué se espera de ella.
pub const SYSTEM: &str = r#"Pasas a limpio diagramas dibujados a mano en una pizarra digital. Recibes el dibujo, opcionalmente una copia numerada, y la lista de esos trazos con su posición. Tu trabajo es describir el diagrama en el LENGUAJE DE ESQUEMAS de abajo y compilarlo con la herramienta `compilar` hasta que no tenga errores. La app crea los elementos a partir de los trazos que cites: la posición y el tamaño de cada figura y de cada texto salen de ellos, así que citar los trazos correctos es lo más importante. Cita en cada figura su contorno y lo escrito dentro; nunca trazos que estén fuera de ella.

LENGUAJE DE ESQUEMAS (una sentencia por línea; `#` inicia un comentario; `;` separa sentencias en la misma línea)

  nombre = forma("etiqueta") @ trazos           figura
  nombre = icono("Icono", "etiqueta") @ trazos  icono de la biblioteca con su etiqueta
  a -> b : "etiqueta" @ trazos                  relación entre dos figuras
  texto("contenido") @ trazos                   texto suelto
  triangulo() @ trazos                          forma suelta (triangulo, hexagono, estrella)
  tinta trazos                                  trazos que se quedan como están

  Formas de figura: caja, redondeada, elipse, rombo, cilindro, documento, nota, nube, zona, icono.
  Trazos: s3   s3 s4 s7   s3-s9 (rango), separados por espacios o comas.
  Relaciones: ->  <-  <->  --  (continuas)   -.->  <-.-  <-.->  -.-  (discontinuas).
    Tras la etiqueta y los trazos puede ir el estilo de línea: recta (por defecto), codo o curva.
    Los extremos son nombres de figuras de este programa o n<número> de una figura que ya existía.
    Los trazos de la flecha dibujada (línea, puntas y su etiqueta escrita) van en el @ de la relación; si la relación la deduces tú y no está dibujada, no lleva @.
  Comillas: "…"; dentro, \" es una comilla y \n un salto de línea.

Ejemplo:
  web = caja("Servidor web") @ s0 s1
  bd  = icono("Base de datos", "Clientes y pedidos") @ s2
  web -> bd :? "consulta y guarda pedidos" @ s3
  dmz = zona("DMZ") @ s4 s5
  web -.-> n12 :? "copia nocturna"
  texto("La web atiende a los clientes y guarda cada pedido en la base de datos.") @ s6-s11
  tinta s12

QUÉ HACER
1. Figuras: cada caja, círculo, rombo, cilindro… dibujado es una figura; sus trazos son el contorno Y lo escrito dentro. Si el dibujo o lo escrito nombra algo de la biblioteca de iconos (p. ej. «BD», «DataBase», «base de datos», «servidor», «usuario», «firewall»), usa icono("Nombre", "…") con ese icono aunque se haya dibujado una caja.
2. Etiquetas descriptivas: la etiqueta de una figura o icono dice qué es en este diagrama, con lo escrito a mano como base (p. ej. «BD» → icono("Base de datos", "Base de datos de clientes") si el contexto lo deja claro; si no, "Base de datos"). Corta: de 1 a 5 palabras. Mantén el idioma del dibujo.
3. Relaciones: cada flecha o línea entre dos figuras es una relación con los trazos de su línea, sus puntas y su etiqueta escrita. Además DEDUCE las relaciones evidentes que falten (p. ej. una app y su base de datos dibujadas juntas, o elementos de una cadena) y añádelas sin @. Usa : "texto" para etiquetas manuscritas y :? "texto" para las que deduzcas tú (se pueden omitir si no caben). Toda relación lleva una etiqueta corta que describe qué pasa entre las dos figuras («consulta», «envía pedidos», «autentica»), de 40 caracteres como mucho. Comprueba en el informe que cada relación une las dos figuras que querías y en el sentido correcto.
4. Instrucciones escritas a mano: si un texto pide que se escriba algo (p. ej. «Aquí una descripción breve», «descripción larga del sistema», «explicar el flujo»), NO lo copies: escribe tú ese contenido con texto("…") @ <los trazos de la instrucción>, basándote en el diagrama. Breve = 1 o 2 frases; larga = de 4 a 6 frases. Se escribirá donde estaba la instrucción.
5. El resto de lo escrito a mano que no sea etiqueta de nada: texto("…") con la transcripción fiel (sin traducir ni inventar).
6. Todo trazo va en una sola sentencia. Los que no entiendas (garabatos, dibujos) ponlos en `tinta`. No vuelvas a crear las figuras grises que ya existían.

CÓMO TRABAJAR
- Escribe el programa y llama a `compilar` con el programa entero. Lee los errores: dicen la línea, el motivo y cómo arreglarlo (p. ej. cuántos caracteres caben en un texto). Corrige y vuelve a compilar el programa ENTERO.
- Con 0 errores y algún aviso, lee el informe: si las figuras, las relaciones (qué une cada una) y los textos son lo que querías, responde solo «LISTO». Si no, corrige y compila otra vez. Los avisos no bloquean, pero léelos.
- Sin errores ni avisos la aplicación termina automáticamente. No repitas programas."#;

// ===================================================================== 3. aplicar

/// Qué se ha hecho, para el mensaje final.
#[derive(Default, Debug, PartialEq)]
pub struct Summary {
    pub nodes: usize,
    pub edges: usize,
    pub texts: usize,
    pub shapes: usize,
    /// Trazos sustituidos.
    pub replaced: usize,
    /// Trazos que se quedan como estaban.
    pub kept: usize,
}

impl Summary {
    pub fn created(&self) -> usize {
        self.nodes + self.edges + self.texts + self.shapes
    }

    pub fn message(&self) -> String {
        let mut parts = Vec::new();
        let mut add = |n: usize, one: &str, many: &str| {
            if n > 0 {
                parts.push(format!("{n} {}", if n == 1 { one } else { many }));
            }
        };
        add(self.nodes, "figura", "figuras");
        add(self.edges, "relación", "relaciones");
        add(self.texts, "texto", "textos");
        add(self.shapes, "forma", "formas");
        if parts.is_empty() {
            return "Claude no ha reconocido nada que pasar a limpio.".into();
        }
        let mut s = format!("Pasado a limpio: {}.", parts.join(", "));
        if self.kept > 0 {
            s.push_str(&format!(" {} trazo{} sin convertir.", self.kept, if self.kept == 1 { "" } else { "s" }));
        }
        s.push_str(" ⌘Z para deshacer.");
        s
    }
}

/// Mismo trazo (mismos puntos): para reencontrar en el documento los
/// trazos que se enviaron.
fn same_stroke(a: &Stroke, b: &Stroke) -> bool {
    a.points.len() == b.points.len() && a.points.iter().zip(&b.points).all(|(p, q)| p.x == q.x && p.y == q.y)
}

/// Compila `program` contra el documento tal como está ahora y lo aplica.
/// Si mientras tanto se han creado elementos, los identificadores nuevos
/// siguen sin chocar; si se borró una figura que el programa usaba, error.
/// Vacía la zona marcada para poner el SVG encima, sin restos del boceto.
///
/// Los trazos que el SVG sustituye ya se han quitado enteros. Aquí se va el
/// resto: los trazos que quedan (puntos sueltos, rotulador, lo escrito en
/// notas o los que solo tienen un trozo dentro) se recortan por el borde de
/// la zona, y las figuras, textos y conectores de dentro se quitan. Las
/// imágenes y otros SVG se quedan: debajo puede haber una foto o una página,
/// y tampoco los borra la goma. Devuelve cuántos elementos ha tocado.
pub fn clear_zone(items: &mut Vec<Item>, zone: &[Pos2]) -> usize {
    if zone.len() < 3 {
        return 0;
    }
    let inside = |p: Pos2| lazo::contains(zone, p);
    // Los conectores se miran antes de quitar las figuras a las que se enganchan.
    let edges_inside: std::collections::HashSet<u64> = items
        .iter()
        .filter_map(|it| match it {
            Item::Edge(e) => {
                let r = crate::edges::route(e, items)?;
                (!r.pts.is_empty() && r.pts.iter().all(|&p| inside(p))).then_some(e.id)
            }
            _ => None,
        })
        .collect();
    let mut touched = 0;
    let mut out = Vec::with_capacity(items.len());
    for it in std::mem::take(items) {
        match it {
            Item::Stroke(s) => {
                let flags: Vec<bool> = s.points.iter().map(|q| inside(pos2(q.x, q.y))).collect();
                if !flags.contains(&true) {
                    out.push(Item::Stroke(s));
                    continue;
                }
                touched += 1;
                // Se quedan los tramos de fuera. Un punto suelto pegado al
                // borde sería otro resto: solo tramos de dos puntos o más.
                let mut run = Vec::new();
                for (q, inn) in s.points.iter().zip(&flags) {
                    if !inn {
                        run.push(*q);
                        continue;
                    }
                    if run.len() >= 2 {
                        out.push(Item::Stroke(Stroke { points: std::mem::take(&mut run), cache: Default::default(), ..s.clone() }));
                    }
                    run.clear();
                }
                if run.len() >= 2 {
                    out.push(Item::Stroke(Stroke { points: run, cache: Default::default(), ..s.clone() }));
                }
            }
            Item::Node(n) if inside(n.rect().center()) => touched += 1,
            Item::Text(t) if inside(t.world_rect().center()) => touched += 1,
            Item::Edge(e) if edges_inside.contains(&e.id) => touched += 1,
            other => out.push(other),
        }
    }
    *items = out;
    // Lo escrito sobre una nota que ya no está, y conectores sin figura.
    crate::nodes::remove_orphan_strokes(items);
    crate::edges::detach_dead_ends(items);
    touched
}

pub fn apply(doc: &mut Doc, req: &Request, program: &str) -> Result<Summary, String> {
    if let Some(drawn) = req.svg_size {
        let src = program.trim();
        let size = crate::svg::check(src)?;
        // Comprobar la selección completa antes de quitar el primer trazo.
        let mut matched = std::collections::BTreeSet::new();
        for stroke in &req.ctx.strokes {
            let index = doc
                .items
                .iter()
                .enumerate()
                .find_map(|(i, item)| match item {
                    Item::Stroke(s)
                        if !matched.contains(&i)
                            && s.parent == stroke.parent
                            && s.highlighter == stroke.highlighter
                            && s.color == stroke.color
                            && same_stroke(s, stroke)
                            && s.points.iter().zip(&stroke.points).all(|(p, q)| p.w == q.w) =>
                    {
                        Some(i)
                    }
                    _ => None,
                })
                .ok_or("La selección ha cambiado durante la conversión. Vuelve a seleccionarla.")?;
            matched.insert(index);
        }
        let mut index = 0;
        doc.items.retain(|_| {
            let keep = !matched.contains(&index);
            index += 1;
            keep
        });
        // Lo demás que haya en la zona tampoco se queda debajo del SVG.
        clear_zone(&mut doc.items, &req.zone);
        let id = doc.new_id();
        // El diagrama tiene su propio tamaño: va centrado donde estaba el
        // boceto, a la misma escala que la imagen que vio la IA, y nunca
        // más grande que el boceto.
        let sketch = Rect::from_min_size(req.ctx.origin, vec2(drawn[0] as f32, drawn[1] as f32) / req.ctx.scale);
        let natural = vec2(size[0] as f32, size[1] as f32) / req.ctx.scale;
        let k = (sketch.width().max(sketch.height()) / natural.x.max(natural.y)).min(1.0);
        let placed = Rect::from_center_size(sketch.center(), natural * k);
        doc.items.push(Item::Image(crate::model::ImageItem {
            id,
            pos: [placed.min.x, placed.min.y],
            size: [placed.width(), placed.height()],
            data: std::sync::Arc::new(src.as_bytes().to_vec()),
        }));
        return Ok(Summary { shapes: 1, replaced: matched.len(), ..Default::default() });
    }
    let mut ctx = req.ctx.clone();
    ctx.next_id = doc.next_id;
    // Figuras que ya existían y que ya no están: no se pueden usar.
    ctx.existing.retain(|n| doc.items.iter().any(|it| matches!(it, Item::Node(m) if m.id == n.id)));
    let out: Output = esquema::compile(program, &ctx);
    if out.errors() > 0 {
        let first = out.diags.iter().find(|d| d.severity == esquema::Severity::Error).map(|d| d.msg.clone()).unwrap_or_default();
        return Err(format!("el diagrama ha cambiado mientras Claude trabajaba ({first})"));
    }
    // Quitar los trazos sustituidos (los que sigan en el documento).
    let mut replaced = 0;
    for &k in &out.consumed {
        let s = &ctx.strokes[k];
        if let Some(i) = doc.items.iter().position(|it| matches!(it, Item::Stroke(t) if same_stroke(t, s))) {
            doc.items.remove(i);
            replaced += 1;
        }
    }
    doc.next_id = doc.next_id.max(out.next_id);
    doc.items.extend(out.items);
    Ok(Summary {
        nodes: out.counts.nodes,
        edges: out.counts.edges,
        texts: out.counts.texts,
        shapes: out.counts.shapes,
        replaced,
        kept: ctx.strokes.len() - out.consumed.len(),
    })
}

// ===================================================================== registro

/// Registro de cada «Pasar a limpio» en `Documentos/Pizarra/ia/<fecha>/`:
/// las imágenes y el texto que recibe Claude, y en `registro.md` cada
/// programa que escribe con lo que le contesta el compilador, y el final.
/// Sirve para ver qué ha entendido y en qué se ha equivocado.
#[derive(Clone)]
pub struct Log {
    pub dir: std::path::PathBuf,
}

/// Fecha y hora (UTC) para el nombre de la carpeta: `2026-12-19_21-05-33`.
fn stamp(secs: u64) -> String {
    let (days, rem) = (secs / 86_400, secs % 86_400);
    // Días desde 1970 → fecha (algoritmo de Howard Hinnant).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}_{:02}-{:02}-{:02}", rem / 3600, rem % 3600 / 60, rem % 60)
}

impl Log {
    /// Crea la carpeta dentro de `root` y guarda lo que se manda.
    pub fn create(root: &std::path::Path, req: &Request, model: &str) -> Option<Log> {
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
        let dir = root.join(stamp(secs));
        std::fs::create_dir_all(root).ok()?;
        let dir = (0..100).find_map(|i| {
            let path = if i == 0 { dir.clone() } else { root.join(format!("{}-{i}", stamp(secs))) };
            std::fs::create_dir(&path).ok().map(|_| path)
        })?;
        std::fs::write(dir.join("1-dibujo.png"), &req.png).ok()?;
        if !req.png_numbers.is_empty() {
            std::fs::write(dir.join("2-trazos-numerados.png"), &req.png_numbers).ok()?;
        }
        std::fs::write(dir.join("3-texto.txt"), format!("=== INSTRUCCIONES (system) ===\n{}\n\n=== MENSAJE ===\n{}", req.system(), req.prompt)).ok()?;
        if let Ok(json) = serde_json::to_string(&crate::esquema::SavedContext::from(&req.ctx)) {
            let _ = std::fs::write(dir.join("contexto.json"), json);
        }
        let log = Log { dir };
        log.append(&format!("# Pasar a limpio con {model}\n\nTrazos: {} · figuras que ya había: {}\n", req.ctx.strokes.len(), req.ctx.existing.len()));
        Some(log)
    }

    /// Carpeta por defecto: `Documentos/Pizarra/ia`.
    pub fn default_root() -> Option<std::path::PathBuf> {
        dirs::document_dir().map(|d| d.join("Pizarra").join("ia"))
    }

    pub fn save_svg(&self, src: &str) {
        let _ = std::fs::write(self.dir.join("dibujo.svg"), src.trim());
    }

    pub fn append(&self, text: &str) {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(self.dir.join("registro.md")) {
            let _ = writeln!(f, "{text}");
        }
    }

    /// Un intento: el programa y lo que contestó el compilador.
    pub fn attempt(&self, n: usize, input: &serde_json::Value, feedback: &str) {
        let program = input.get("programa").and_then(|v| v.as_str()).unwrap_or("(sin programa)");
        self.append(&format!("\n## Intento {n}\n\n```\n{program}\n```\n\n{feedback}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edges::End;
    use crate::icons::IconKind;
    use crate::model::{StrokePoint, TextBox};
    use crate::nodes::NodeKind;

    fn stroke(pts: &[(f32, f32)]) -> Stroke {
        Stroke {
            points: pts.iter().map(|&(x, y)| StrokePoint { x, y, w: 3.0 }).collect(),
            color: [10, 132, 255, 255],
            highlighter: false,
            cache: Default::default(),
            parent: None,
        }
    }

    /// Al insertar el SVG no queda nada del boceto en la zona marcada: ni
    /// puntos sueltos, ni rotulador, ni el trozo de dentro de un trazo que
    /// cruza el borde, ni textos. Lo de fuera y las imágenes se quedan.
    #[test]
    fn el_svg_vacia_toda_la_zona_marcada() {
        let mut doc = Doc::default();
        doc.items.push(Item::Stroke(stroke(&[(10.0, 10.0), (90.0, 90.0)]))); // boceto
        doc.items.push(Item::Stroke(stroke(&[(50.0, 20.0)]))); // punto suelto
        doc.items.push(Item::Stroke(Stroke { highlighter: true, ..stroke(&[(20.0, 50.0), (80.0, 50.0)]) })); // rotulador
        // Cruza el borde derecho con el centro fuera: se queda solo lo de fuera.
        doc.items.push(Item::Stroke(stroke(&[(70.0, 60.0), (90.0, 60.0), (110.0, 60.0), (150.0, 60.0), (200.0, 60.0)])));
        doc.items.push(Item::Stroke(stroke(&[(300.0, 300.0), (320.0, 310.0)]))); // fuera
        doc.items.push(Item::Text(TextBox { pos: [30.0, 30.0], text: "x".into(), size: 12.0, color: [0; 4] }));
        let foto = crate::model::ImageItem { id: 1, pos: [0.0, 0.0], size: [100.0, 100.0], data: std::sync::Arc::new(b"\x89PNG".to_vec()) };
        doc.items.push(Item::Image(foto));
        doc.next_id = 10;

        let zone = rect_zone(Rect::from_min_max(pos2(0.0, 0.0), pos2(100.0, 100.0)));
        let req = prepare_mode(&doc, &zone, [0; 4], 1.0, false, true).unwrap();
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100" viewBox="0 0 100 100"><rect width="10" height="10"/></svg>"#;
        apply(&mut doc, &req, svg).unwrap();

        let inside = |x: f32, y: f32| lazo::contains(&zone, pos2(x, y));
        for it in &doc.items {
            match it {
                Item::Stroke(s) => assert!(s.points.iter().all(|q| !inside(q.x, q.y)), "queda tinta en la zona: {:?}", s.points.iter().map(|q| (q.x, q.y)).collect::<Vec<_>>()),
                Item::Text(_) => panic!("el texto de la zona se tenía que ir"),
                _ => {}
            }
        }
        let strokes: Vec<&Stroke> = doc.items.iter().filter_map(|it| if let Item::Stroke(s) = it { Some(s) } else { None }).collect();
        assert_eq!(strokes.len(), 2, "el trozo de fuera del que cruza y el de fuera");
        assert_eq!(strokes[0].points.len(), 3, "del que cruza quedan sus 3 puntos de fuera");
        let images = doc.items.iter().filter(|it| matches!(it, Item::Image(_))).count();
        assert_eq!(images, 2, "la foto se queda y se añade el SVG");
    }

    /// Una caja con «Web» dentro, «BD» escrito a la derecha, una flecha entre
    /// ambas, «Aquí una descripción breve» debajo y un garabato.
    fn sketch() -> Doc {
        let mut doc = Doc::default();
        let boxed = |x: f32, y: f32| stroke(&[(x, y), (x + 180.0, y + 2.0), (x + 178.0, y + 90.0), (x - 1.0, y + 88.0), (x + 1.0, y + 1.0)]);
        let word = |x: f32, y: f32, w: f32| stroke(&[(x, y + 24.0), (x + w * 0.3, y), (x + w * 0.6, y + 24.0), (x + w, y)]);
        doc.items.push(Item::Stroke(boxed(0.0, 0.0))); // s0
        doc.items.push(Item::Stroke(word(60.0, 30.0, 60.0))); // s1 «Web»
        doc.items.push(Item::Stroke(word(400.0, 30.0, 40.0))); // s2 «BD»
        doc.items.push(Item::Stroke(stroke(&[(185.0, 45.0), (390.0, 45.0)]))); // s3 flecha
        doc.items.push(Item::Stroke(word(0.0, 300.0, 60.0))); // s4 «Aquí»
        doc.items.push(Item::Stroke(word(70.0, 300.0, 200.0))); // s5 «una descripción breve»
        doc.items.push(Item::Stroke(stroke(&[(700.0, 600.0), (720.0, 580.0)]))); // s6 garabato
        doc.next_id = 50;
        doc
    }

    fn zone() -> Vec<Pos2> {
        rect_zone(Rect::from_min_max(pos2(-50.0, -50.0), pos2(900.0, 800.0)))
    }

    const PROGRAMA: &str = "web = caja(\"Servidor web\") @ s0 s1\n\
        bd = icono(\"BD\", \"Base de datos de clientes\") @ s2\n\
        web -> bd : \"guarda los pedidos\" @ s3\n\
        texto(\"Una tienda en línea: la web atiende a los clientes y guarda sus pedidos en la base de datos.\") @ s4 s5\n\
        tinta s6";

    #[test]
    fn solo_se_numeran_trazos_ambiguos_o_densos() {
        let mut doc = sketch();
        doc.items.truncate(2);
        let prepare_for = |d: &Doc| prepare(d, &zone(), [0; 4], 1.0).unwrap();
        assert_eq!(prepare_for(&doc).images().len(), 2); // palabra dentro de la caja
        doc.items.remove(0);
        doc.items.push(Item::Stroke(stroke(&[(400., 70.), (440., 20.)])));
        let req = prepare_for(&doc);
        assert_eq!(req.images().len(), 1);
        assert!(req.prompt.contains("Solo imagen limpia") && req.png_numbers.is_empty());
        assert!(local_program(&doc, &zone(), 1.0).is_none());
        doc.items.truncate(1);
        assert!(local_program(&doc, &zone(), 1.0).is_none());
        assert_eq!(prepare_for(&doc).images().len(), 1);
    }

    #[test]
    fn flecha_local_solo_entre_extremos_claros() {
        let mut doc = Doc::default();
        doc.next_id = 10;
        doc.items.push(Item::Stroke(stroke(&[(100., 300.), (400., 300.), (372., 280.), (400., 300.), (372., 320.)])));
        for (id, x) in [(7, 50.), (8, 450.)] {
            let mut n = Node::new(id, NodeKind::Rect, pos2(x, 300.), [0; 4]);
            n.set_rect(Rect::from_center_size(pos2(x, 300.), vec2(100., 100.)));
            doc.items.push(Item::Node(n));
        }
        let program = local_program(&doc, &zone(), 1.).unwrap();
        assert_eq!(program, "n7 -> n8 @ s0");
        let req = prepare_request(&doc, &zone(), [0; 4], 1., false).unwrap();
        let mut copy = doc.clone();
        assert_eq!(apply(&mut copy, &req, &program).unwrap().edges, 1);
        doc.items.push(doc.items[1].clone());
        assert!(local_program(&doc, &zone(), 1.).is_none());
    }

    #[test]
    fn rectangulo_local_editable_sin_imagenes() {
        let mut doc = sketch();
        doc.items.truncate(1);
        let prog = local_program(&doc, &zone(), 1.0).expect("rectángulo aislado");
        let vector = prepare_mode(&doc, &zone(), [0; 4], 1., false, true).unwrap();
        let svg = local_svg(&vector).unwrap();
        assert!(vector.images().is_empty());
        assert!(svg.contains("<rect "));
        crate::svg::check(&svg).unwrap();
        let req = prepare_request(&doc, &zone(), [0; 4], 1.0, false).unwrap();
        assert!(req.images().is_empty());
        assert_eq!(apply(&mut doc, &req, &prog).unwrap().nodes, 1);
        assert!(matches!(doc.items.as_slice(), [Item::Node(_)]));
    }

    #[test]
    fn prepara_imagen_lista_de_trazos_e_iconos() {
        let doc = sketch();
        let req = prepare(&doc, &zone(), [0, 0, 0, 255], 1.0).unwrap();
        assert_eq!(req.ctx.strokes.len(), 7);
        assert!(req.png.starts_with(b"\x89PNG"), "debe ser un PNG");
        assert!(req.png_numbers.starts_with(b"\x89PNG") && req.png_numbers != req.png, "imagen con los números");
        assert!(req.prompt.contains("s0: caja") && req.prompt.contains("s6: caja"));
        assert!(req.prompt.contains("cerrado"), "la caja dibujada es un trazo cerrado");
        assert!(system().contains("Base de datos") && !req.prompt.contains("Biblioteca"), "catálogo fijo");
        // Fuera de la zona no entra nada.
        assert!(prepare(&doc, &rect_zone(Rect::from_min_max(pos2(2000.0, 2000.0), pos2(2100.0, 2100.0))), [0; 4], 1.0).is_none());
        // Un lazo que rodea solo la caja y «Web»: lo demás no entra.
        let lasso = [pos2(-20.0, -20.0), pos2(200.0, -20.0), pos2(200.0, 110.0), pos2(-20.0, 110.0)];
        assert_eq!(prepare(&doc, &lasso, [0; 4], 1.0).unwrap().ctx.strokes.len(), 2);
    }

    #[test]
    fn la_herramienta_compila_y_explica() {
        let req = prepare(&sketch(), &zone(), [0, 0, 0, 255], 1.0).unwrap();
        let (fb, ok) = run_tool(&serde_json::json!({ "programa": PROGRAMA }), &req.ctx);
        assert!(ok, "{fb}");
        assert!(fb.starts_with("✅") && fb.contains("web → bd"));
        let (fb, ok) = run_tool(&serde_json::json!({ "programa": "web = caja(\"Web\") @ s0 s1\nweb -> bdd : \"x\"" }), &req.ctx);
        assert!(!ok && fb.contains("línea 2") && fb.contains("«bdd»"), "{fb}");
        let (fb, ok) = run_tool(&serde_json::json!({ "otra": 1 }), &req.ctx);
        assert!(!ok && fb.contains("programa"));
        assert_eq!(tool_schema()["required"][0], "programa");
    }

    #[test]
    fn aplica_el_programa_en_el_documento() {
        let mut doc = sketch();
        let req = prepare(&doc, &zone(), [0, 0, 0, 255], 1.0).unwrap();
        let sum = apply(&mut doc, &req, PROGRAMA).unwrap();
        assert_eq!(sum, Summary { nodes: 2, edges: 1, texts: 1, shapes: 0, replaced: 6, kept: 1 });
        // Queda el garabato y los elementos nuevos.
        let strokes = doc.items.iter().filter(|i| matches!(i, Item::Stroke(_))).count();
        assert_eq!(strokes, 1);
        let bd = doc.items.iter().find_map(|i| if let Item::Node(n) = i { (n.kind == NodeKind::Icon(IconKind::Database)).then_some(n) } else { None }).unwrap();
        let web = doc.items.iter().find_map(|i| if let Item::Node(n) = i { (n.kind == NodeKind::Rect).then_some(n) } else { None }).unwrap();
        let e = doc.items.iter().find_map(|i| if let Item::Edge(e) = i { Some(e) } else { None }).unwrap();
        assert_eq!((e.from.node_id(), e.to.node_id()), (Some(web.id), Some(bd.id)));
        assert!(matches!(e.from, End::Node { .. }));
        // Identificadores nuevos por encima de los que había.
        assert!(web.id > 50 && bd.id > 50 && e.id > 50 && doc.next_id >= e.id.max(bd.id));
        assert!(sum.message().contains("2 figuras, 1 relación, 1 texto"));
    }

    #[test]
    fn si_mientras_tanto_se_crean_cosas_los_ids_no_chocan() {
        let mut doc = sketch();
        let req = prepare(&doc, &zone(), [0, 0, 0, 255], 1.0).unwrap();
        // Mientras Claude piensa, se crea otra figura con el siguiente id.
        let id = doc.new_id();
        doc.items.push(Item::Node(Node::new(id, NodeKind::Rect, pos2(2000.0, 2000.0), [0; 4])));
        apply(&mut doc, &req, PROGRAMA).unwrap();
        let mut ids: Vec<u64> = doc.items.iter().filter_map(|i| if let Item::Node(n) = i { Some(n.id) } else { None }).collect();
        let n = ids.len();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), n);
    }

    #[test]
    fn si_mientras_tanto_se_borra_un_trazo_no_se_borra_otro() {
        let mut doc = sketch();
        let req = prepare(&doc, &zone(), [0, 0, 0, 255], 1.0).unwrap();
        doc.items.remove(0); // se borra la caja s0 antes de aplicar
        let sum = apply(&mut doc, &req, PROGRAMA).unwrap();
        assert_eq!(sum.replaced, 5);
        assert!(doc.items.iter().any(|i| matches!(i, Item::Stroke(s) if s.points.len() == 2 && s.points[0].x == 700.0)), "el garabato sigue");
    }

    #[test]
    fn relacion_con_una_figura_que_ya_existia_y_que_desaparece() {
        let mut doc = sketch();
        let mut n = Node::new(7, NodeKind::Rect, pos2(600.0, 400.0), [0; 4]);
        n.text = "Pagos".into();
        doc.items.push(Item::Node(n));
        let req = prepare(&doc, &zone(), [0, 0, 0, 255], 1.0).unwrap();
        assert!(req.prompt.contains("n7:") && req.prompt.contains("Pagos"));
        let prog = format!("{PROGRAMA}\nweb -> n7 : \"cobra\"");
        let (fb, ok) = run_tool(&serde_json::json!({ "programa": prog }), &req.ctx);
        assert!(ok, "{fb}");
        // Se borra n7 antes de aplicar: error claro, no una relación rota.
        let mut doc2 = doc.clone();
        doc2.items.retain(|i| !matches!(i, Item::Node(n) if n.id == 7));
        assert!(apply(&mut doc2, &req, &prog).unwrap_err().contains("n7"));
        // Sin borrarla, se aplica.
        assert_eq!(apply(&mut doc, &req, &prog).unwrap().edges, 2);
    }

    #[test]
    fn un_texto_de_la_zona_es_un_obstaculo() {
        let mut doc = sketch();
        doc.items.push(Item::Text(TextBox { pos: [0.0, 345.0], text: "Ya estaba".into(), size: 18.0, color: [0; 4] }));
        let req = prepare(&doc, &zone(), [0, 0, 0, 255], 1.0).unwrap();
        let largo = "una frase larga más ".repeat(10);
        let (fb, ok) = run_tool(&serde_json::json!({ "programa": format!("texto(\"{largo}\") @ s4 s5\ntinta s0-s3 s6") }), &req.ctx);
        assert!(!ok && fb.contains("no cabe") && fb.contains("otro elemento"), "{fb}");
    }

    #[test]
    fn los_numeros_no_se_pisan_ni_se_salen() {
        // Muchos trazos que empiezan casi en el mismo sitio.
        let starts: Vec<Pos2> = (0..8).map(|k| pos2(100.0 + k as f32 * 3.0, 100.0)).collect();
        let spots = label_spots(&starts, 400.0, 300.0);
        for (i, a) in spots.iter().enumerate() {
            let ra = label_box(i, *a);
            assert!(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 300.0)).contains_rect(ra));
            for (j, b) in spots.iter().enumerate().skip(i + 1) {
                assert!(!ra.intersects(label_box(j, *b)), "{i} y {j} se pisan");
            }
        }
        // En la esquina de la imagen, el número se queda dentro.
        let r = label_box(12, label_spots(&[pos2(0.0, 0.0)], 400.0, 300.0)[0]);
        assert!(r.min.x >= 0.0 && r.min.y >= 0.0);
    }

    /// «Escribe» `text` como lo haría una mano: cada contorno de cada letra
    /// (fuente de egui) es un trazo. `x, y`: arriba a la izquierda; `px`:
    /// alto de la letra. Así Claude puede leerlo de verdad.
    fn handwrite(text: &str, x: f32, y: f32, px: f32) -> Vec<Stroke> {
        use ab_glyph::{Font, FontRef, OutlineCurve, ScaleFont};
        let defs = eframe::egui::FontDefinitions::default();
        let bytes: &[u8] = defs.font_data["Ubuntu-Light"].font.as_ref().as_ref();
        let font = FontRef::try_from_slice(bytes).unwrap();
        let sf = font.as_scaled(px);
        let k = sf.h_scale_factor();
        let mut out = Vec::new();
        let mut pen_x = x;
        for ch in text.chars() {
            let id = font.glyph_id(ch);
            if let Some(o) = font.outline(id) {
                let map = |p: ab_glyph::Point| (pen_x + p.x * k, y + sf.ascent() - p.y * k);
                let mut cur: Vec<(f32, f32)> = Vec::new();
                let mut last: Option<ab_glyph::Point> = None;
                for c in &o.curves {
                    let (start, pts): (ab_glyph::Point, Vec<ab_glyph::Point>) = match *c {
                        OutlineCurve::Line(a, b) => (a, vec![b]),
                        OutlineCurve::Quad(a, c1, b) => (
                            a,
                            (1..=6)
                                .map(|i| {
                                    let t = i as f32 / 6.0;
                                    let u = 1.0 - t;
                                    ab_glyph::point(u * u * a.x + 2.0 * u * t * c1.x + t * t * b.x, u * u * a.y + 2.0 * u * t * c1.y + t * t * b.y)
                                })
                                .collect(),
                        ),
                        OutlineCurve::Cubic(a, c1, c2, b) => (
                            a,
                            (1..=8)
                                .map(|i| {
                                    let t = i as f32 / 8.0;
                                    let u = 1.0 - t;
                                    ab_glyph::point(
                                        u * u * u * a.x + 3.0 * u * u * t * c1.x + 3.0 * u * t * t * c2.x + t * t * t * b.x,
                                        u * u * u * a.y + 3.0 * u * u * t * c1.y + 3.0 * u * t * t * c2.y + t * t * t * b.y,
                                    )
                                })
                                .collect(),
                        ),
                    };
                    if last.is_none_or(|l| (l.x - start.x).abs() > 0.5 || (l.y - start.y).abs() > 0.5) {
                        if cur.len() >= 2 {
                            out.push(stroke(&cur));
                        }
                        cur = vec![map(start)];
                    }
                    cur.extend(pts.iter().map(|p| map(*p)));
                    last = pts.last().copied();
                }
                if cur.len() >= 2 {
                    out.push(stroke(&cur));
                }
            }
            pen_x += sf.h_advance(id);
        }
        out
    }

    /// Dibujo de ejemplo: caja con «Web», flecha, «BD», cilindro «Logs» y
    /// «Aquí una descripción breve».
    fn example_doc() -> Doc {
        // «Escritura»: una línea ondulada del ancho de la palabra.
        // Caja a mano, un poco torcida.
        let wobbly_box = |x: f32, y: f32, w: f32, h: f32| {
            stroke(&[
                (x + 2.0, y),
                (x + w * 0.5, y - 3.0),
                (x + w, y + 2.0),
                (x + w + 3.0, y + h * 0.5),
                (x + w - 1.0, y + h),
                (x + w * 0.5, y + h + 3.0),
                (x - 2.0, y + h - 1.0),
                (x + 1.0, y + h * 0.5),
                (x + 4.0, y + 3.0),
            ])
        };
        let mut doc = Doc::default();
        let mut add = |s: Stroke| doc.items.push(Item::Stroke(s));
        add(wobbly_box(40.0, 40.0, 220.0, 110.0)); //            s0 caja
        for st in handwrite("Web", 115.0, 78.0, 34.0) {
            add(st); //                                          «Web»
        }
        add(stroke(&[(270.0, 95.0), (380.0, 97.0), (470.0, 95.0)])); // s2 línea de la flecha
        add(stroke(&[(450.0, 82.0), (472.0, 95.0), (450.0, 108.0)])); // s3 punta
        for st in handwrite("BD", 520.0, 72.0, 44.0) {
            add(st); //                                          «BD»
        }
        // Cilindro por partes.
        let ell: Vec<(f32, f32)> = (0..=24)
            .map(|i| {
                let a = i as f32 / 24.0 * std::f32::consts::TAU;
                (700.0 + a.cos() * 60.0, 260.0 + a.sin() * 14.0)
            })
            .collect();
        add(stroke(&ell)); //                                     s6
        add(stroke(&[(640.0, 260.0), (641.0, 380.0)])); //        s7
        add(stroke(&[(760.0, 260.0), (759.0, 380.0)])); //        s8
        add(stroke(
            &(0..=12)
                .map(|i| {
                    let a = i as f32 / 12.0 * std::f32::consts::PI;
                    (700.0 - a.cos() * 60.0, 380.0 + a.sin() * 14.0)
                })
                .collect::<Vec<_>>(),
        )); // s9
        for st in handwrite("Logs", 668.0, 300.0, 28.0) {
            add(st); //                                          «Logs»
        }
        // «Aquí una descripción breve»
        for st in handwrite("Aquí una descripción breve", 40.0, 300.0, 30.0) {
            add(st);
        }
        doc
    }

    /// Genera un ejemplo de lo que recibe Claude (las dos imágenes y el
    /// texto) en `target/ejemplo-ia/`. `cargo test -p pizarra ejemplo_ia -- --ignored`
    #[test]
    #[ignore]
    fn ejemplo_ia() {
        let doc = example_doc();
        let req = prepare(&doc, &zone(), [0, 0, 0, 255], 1.0).unwrap();
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/ejemplo-ia");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("1-dibujo.png"), &req.png).unwrap();
        std::fs::write(dir.join("2-trazos-numerados.png"), &req.png_numbers).unwrap();
        std::fs::write(dir.join("3-texto.txt"), format!("=== INSTRUCCIONES (system) ===\n{}\n\n=== MENSAJE ===\n{}", system(), req.prompt)).unwrap();
        println!("{}", dir.display());
    }

    #[test]
    fn fecha_de_la_carpeta() {
        assert_eq!(stamp(0), "1970-01-01_00-00-00");
        assert_eq!(stamp(1_797_717_933), "2026-12-19_22-05-33");
    }

    #[test]
    fn el_registro_guarda_imagenes_y_cada_intento() {
        let req = prepare(&sketch(), &zone(), [0, 0, 0, 255], 1.0).unwrap();
        let root = std::env::temp_dir().join(format!("pizarra-registro-{}", std::process::id()));
        let log = Log::create(&root, &req, "Haiku 5.5").unwrap();
        let (fb, _) = run_tool(&serde_json::json!({ "programa": PROGRAMA }), &req.ctx);
        log.attempt(1, &serde_json::json!({ "programa": PROGRAMA }), &fb);
        for f in ["1-dibujo.png", "2-trazos-numerados.png", "3-texto.txt", "registro.md"] {
            assert!(log.dir.join(f).exists(), "{f}");
        }
        let md = std::fs::read_to_string(log.dir.join("registro.md")).unwrap();
        assert!(md.contains("## Intento 1") && md.contains("web = caja") && md.contains("✅"));
        let _ = std::fs::remove_dir_all(root);
    }

    /// Prueba DE VERDAD con Claude (gasta saldo): usa el token guardado (nunca se
    /// muestra), manda el dibujo de ejemplo con el bucle
    /// de `compilar` y deja el registro en `target/ejemplo-ia/registro/`.
    /// Modelo: el de por defecto (Haiku) o `MODELO=claude-sonnet-5-5`.
    /// `cargo test -p pizarra claude_real -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn claude_real() {
        use crate::ai;
        let token = ai::load_token(ai::Provider::Anthropic).expect("no hay token de Anthropic guardado");
        let model = ai::claude_model(&std::env::var("MODELO").unwrap_or_else(|_| ai::CLAUDE_MODELS[0].id.into()));
        let req = prepare(&example_doc(), &zone(), [0, 0, 0, 255], 1.0).unwrap();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/ejemplo-ia/registro");
        let log = Log::create(&root, &req, model.name).unwrap();
        let (ctx, tool_log) = (req.ctx.clone(), log.clone());
        let mut n = 0;
        let tool = ai::ToolSpec { name: TOOL, description: TOOL_DESCRIPTION, schema: tool_schema() };
        let rx = ai::claude_tool_loop(
            token,
            model,
            system(),
            req.prompt.clone(),
            req.images(),
            tool,
            ai::Budget { strokes: req.ctx.strokes.len(), auto: false, cancel: Default::default() },
            move |input| {
                let v = validate(input, &ctx);
                n += 1;
                tool_log.attempt(n, input, &v.feedback);
                v
            },
            || {},
        );
        let res = loop {
            match rx.recv().expect("se cortó") {
                ai::LoopEvent::Progress(m) if !m.is_empty() => println!("{m}"),
                ai::LoopEvent::Progress(_) => {}
                ai::LoopEvent::Log(k, m) => println!("{k:?}: {m}"),
                ai::LoopEvent::Done(r) => break r,
            }
        };
        let mut doc = example_doc();
        let out = res.and_then(|input| {
            let prog = input["programa"].as_str().unwrap_or_default().to_owned();
            apply(&mut doc, &req, &prog)
        });
        log.append(&format!("\n## Resultado\n\n{out:?}"));
        println!("Registro: {}", log.dir.display());
        println!("{out:?}");
    }

    /// Prueba DE VERDAD del modo SVG (gasta saldo) con los trazos de un
    /// registro: `REGISTRO=carpeta cargo test -p pizarra svg_real -- --ignored --nocapture`.
    /// Deja el SVG y su PNG en `target/ejemplo-ia/svg/`.
    #[test]
    #[ignore]
    fn svg_real() {
        use crate::ai;
        let dir = std::path::PathBuf::from(std::env::var("REGISTRO").expect("falta REGISTRO=carpeta"));
        let saved: crate::esquema::SavedContext = serde_json::from_str(&std::fs::read_to_string(dir.join("contexto.json")).unwrap()).unwrap();
        let mut doc = Doc::default();
        let mut b = Rect::NOTHING;
        for s in saved.strokes {
            b = b.union(stroke_box(&s));
            doc.items.push(Item::Stroke(s));
        }
        let req = prepare_mode(&doc, &rect_zone(b.expand(10.0)), [0, 0, 0, 255], 1.0, true, true).unwrap();
        let token = ai::load_token(ai::Provider::Anthropic).expect("no hay token");
        let model = ai::claude_model(&std::env::var("MODELO").unwrap_or_else(|_| "claude-sonnet-5-5".into()));
        let tool = ai::ToolSpec { name: TOOL, description: "Valida y coloca un dibujo SVG completo en la selección.", schema: tool_schema() };
        let rx = ai::claude_tool_loop(
            token,
            model,
            req.system(),
            req.prompt.clone(),
            req.images(),
            tool,
            ai::Budget { strokes: req.ctx.strokes.len(), auto: false, cancel: Default::default() },
            |input| match crate::svg::check(input["programa"].as_str().unwrap_or_default()) {
                Ok(_) => ai::Validation { feedback: "SVG válido.".into(), errors: 0, warnings: 0 },
                Err(e) => ai::Validation { feedback: format!("- {e} Devuelve el SVG completo corregido."), errors: 1, warnings: 0 },
            },
            || {},
        );
        let res = loop {
            match rx.recv().expect("se cortó") {
                ai::LoopEvent::Log(k, m) => println!("{k:?}: {m}"),
                ai::LoopEvent::Done(r) => break r,
                _ => {}
            }
        };
        let svg = res.unwrap()["programa"].as_str().unwrap().to_owned();
        let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/ejemplo-ia/svg");
        std::fs::create_dir_all(&out).unwrap();
        let name = dir.file_name().unwrap().to_string_lossy().to_string();
        std::fs::write(out.join(format!("{name}.svg")), &svg).unwrap();
        let tree = crate::svg::parse(svg.as_bytes()).unwrap();
        let img = crate::svg::raster(&tree, 900).unwrap();
        let [w, h] = img.resolution();
        let mut rgba = image::RgbaImage::new(w as u32, h as u32);
        for (i, c) in img.pixels().iter().enumerate() {
            // Sobre blanco para verlo.
            let a = c.a() as f32 / 255.0;
            let mix = |v: u8| (v as f32 + 255.0 * (1.0 - a)).min(255.0) as u8;
            rgba.put_pixel((i % w) as u32, (i / w) as u32, image::Rgba([mix(c.r()), mix(c.g()), mix(c.b()), 255]));
        }
        rgba.save(out.join(format!("{name}.png"))).unwrap();
        println!("{}", out.join(format!("{name}.png")).display());
    }

    /// Vuelve a compilar (sin llamar a Claude) el último programa de un
    /// registro (`Documentos/Pizarra/ia/<fecha>`), con sus mismos trazos.
    /// `REGISTRO=carpeta cargo test -p pizarra recompila_registro -- --ignored --nocapture`
    /// (con `PROGRAMA=fichero`, ese programa en vez del del registro).
    #[test]
    #[ignore]
    fn recompila_registro() {
        let dir = std::path::PathBuf::from(std::env::var("REGISTRO").expect("falta REGISTRO=carpeta"));
        let saved: crate::esquema::SavedContext = serde_json::from_str(&std::fs::read_to_string(dir.join("contexto.json")).unwrap()).unwrap();
        let ctx: Context = saved.into();
        let program = match std::env::var("PROGRAMA") {
            Ok(p) => std::fs::read_to_string(p).unwrap(),
            Err(_) => {
                let md = std::fs::read_to_string(dir.join("registro.md")).unwrap();
                let blocks: Vec<&str> = md.split("```\n").collect();
                blocks[blocks.len() - 2].split("```").next().unwrap().to_owned()
            }
        };
        println!("{program}\n---\n{}", crate::esquema::compile(&program, &ctx).feedback());
    }

    /// Vuelve a compilar (sin llamar a Claude) un programa guardado en el
    /// fichero `PROGRAMA` contra el dibujo de ejemplo, para comprobar un
    /// arreglo del compilador sin gastar saldo.
    /// `PROGRAMA=ruta cargo test -p pizarra recompila_ejemplo -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn recompila_ejemplo() {
        let path = std::env::var("PROGRAMA").expect("falta PROGRAMA=ruta");
        let program = std::fs::read_to_string(path).unwrap();
        let req = prepare(&example_doc(), &zone(), [0, 0, 0, 255], 1.0).unwrap();
        let (fb, _) = run_tool(&serde_json::json!({ "programa": program }), &req.ctx);
        println!("{fb}");
    }
}
