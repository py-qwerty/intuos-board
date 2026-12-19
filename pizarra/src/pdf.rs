//! Exportación a PDF, escrita a mano (sin dependencias): todo en vectores.
//!
//! - Cada página A4 del documento es una página del PDF (595 × 842 pt). En el
//!   lienzo infinito se exporta una sola página del tamaño del contenido.
//! - Los trazos se exportan como su contorno relleno (el mismo grosor variable
//!   que se ve en pantalla), así que se pueden ampliar sin perder calidad.
//! - El texto va como texto real (Helvetica), se puede seleccionar y buscar.
//! - Las imágenes se incrustan como JPEG.
//!
//! Unidades: el mundo usa 96 px por pulgada y el PDF 72 pt, así que 1 px = 0,75 pt.
//!
//! Si el documento está hecho sobre un PDF importado (`Doc::pdf`) no se genera
//! un PDF nuevo: se abre el original con `lopdf` y a cada página se le añade
//! una capa con las anotaciones (ver `overlay`). El original queda intacto
//! —texto seleccionable, enlaces, fuentes— y lo anotado sigue siendo vectorial.
//!
//! Los nombres de recursos llevan el prefijo `Pz` (/PzF1, /PzGS255, /PzIm3)
//! para no chocar con los que ya use el PDF original.

use crate::background::{Background, Pattern};
use crate::ink;
use crate::model::{Doc, Item};
use eframe::egui::{pos2, vec2, Pos2, Rect, Vec2};
use std::collections::{BTreeMap, BTreeSet};
use std::f32::consts::PI;
use std::fmt::Write as _;
use std::path::Path;

const PT: f32 = 0.75;

/// Exporta el documento. Devuelve el número de páginas.
pub fn export(doc: &Doc, path: &Path) -> Result<usize, String> {
    let bytes = render(doc)?;
    let n = page_rects(doc).len();
    std::fs::write(path, bytes).map_err(|e| e.to_string())?;
    Ok(n)
}

fn page_rects(doc: &Doc) -> Vec<Rect> {
    if doc.layout.is_pages() {
        doc.pages()
    } else {
        doc.content_bounds().map(|b| vec![b.expand(40.0)]).unwrap_or_default()
    }
}

/// Genera el PDF en memoria.
pub fn render(doc: &Doc) -> Result<Vec<u8>, String> {
    let pages = page_rects(doc);
    if pages.is_empty() {
        return Err("el lienzo está vacío".into());
    }
    match doc.pdf.as_ref().filter(|_| doc.layout.is_pdf()) {
        // Sobre un PDF: el original + una capa de anotaciones por página.
        // Si `lopdf` no puede con él (cifrado, dañado…), plan B: cada página
        // como imagen de fondo. Se pierde el texto seleccionable, no el aspecto.
        Some(src) => overlay::render(doc, &src.data, &pages).or_else(|e| render_rasterized(doc, &src.data, &pages).map_err(|_| e)),
        None => render_own(doc, &pages, &[]),
    }
}

/// Plan B para documentos sobre PDF: páginas dibujadas a 200 ppp como fondo.
fn render_rasterized(doc: &Doc, source: &[u8], pages: &[Rect]) -> Result<Vec<u8>, String> {
    let mut fondos = Vec::new();
    for i in 0..pages.len() {
        let (w, h, rgba) = crate::pdf_doc::rasterize_page(source, i, 200.0)?;
        let rgb: Vec<u8> = rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
        let img = image::RgbImage::from_raw(w, h, rgb).ok_or("imagen de página no válida")?;
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 88).encode_image(&img).map_err(|e| e.to_string())?;
        fondos.push((w, h, jpeg));
    }
    render_own(doc, pages, &fondos)
}

/// Una imagen JPEG como objeto del PDF.
fn image_object(w: u32, h: u32, jpeg: &[u8]) -> Vec<u8> {
    let mut data = format!(
        "<< /Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode /Length {} >>\nstream\n",
        jpeg.len()
    )
    .into_bytes();
    data.extend_from_slice(jpeg);
    data.extend_from_slice(b"\nendstream");
    data
}

/// Imágenes del documento convertidas a JPEG, una vez cada una: (id, ancho, alto, bytes).
fn doc_images(doc: &Doc) -> Vec<(u64, u32, u32, Vec<u8>)> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for it in &doc.items {
        if let Item::Image(im) = it {
            if seen.insert(im.id) {
                if let Some((w, h, jpeg)) = to_jpeg(&im.data) {
                    out.push((im.id, w, h, jpeg));
                }
            }
        }
    }
    out
}

/// PDF propio, escrito desde cero. `fondos[i]`, si existe, es una imagen
/// (ancho, alto, JPEG) que cubre la página `i` en lugar del papel.
fn render_own(doc: &Doc, pages: &[Rect], fondos: &[(u32, u32, Vec<u8>)]) -> Result<Vec<u8>, String> {
    let mut pdf = Pdf::default();
    let catalog = pdf.alloc();
    let pages_id = pdf.alloc();
    let font = pdf.alloc();
    let resources = pdf.alloc();
    pdf.set(font, FONT.as_bytes().to_vec());

    // Imágenes (una vez cada una).
    let mut images: BTreeMap<u64, usize> = BTreeMap::new();
    for (key, w, h, jpeg) in doc_images(doc) {
        let id = pdf.alloc();
        pdf.set(id, image_object(w, h, &jpeg));
        images.insert(key, id);
    }
    let visible: BTreeSet<u64> = images.keys().copied().collect();

    let mut alphas: BTreeSet<u8> = BTreeSet::new();
    let mut kids = Vec::new();
    let mut fondo_ids = Vec::new();
    for (i, page) in pages.iter().enumerate() {
        let h = page.height() * PT;
        // Mundo → PDF: escala 0,75 y eje Y hacia arriba.
        let m = [PT, 0.0, 0.0, -PT, -page.min.x * PT, h + page.min.y * PT];
        let mut content = String::new();
        if let Some((w, h, jpeg)) = fondos.get(i) {
            let id = pdf.alloc();
            pdf.set(id, image_object(*w, *h, jpeg));
            fondo_ids.push((i, id));
            let _ = writeln!(content, "q {} 0 0 {} 0 0 cm /PzBg{i} Do Q", f(page.width() * PT), f(page.height() * PT));
        }
        content.push_str(&page_content(doc, *page, m, &visible, &mut alphas, fondos.get(i).is_none()).0);
        let cid = pdf.alloc();
        let mut data = format!("<< /Length {} >>\nstream\n", content.len()).into_bytes();
        data.extend_from_slice(content.as_bytes());
        data.extend_from_slice(b"\nendstream");
        pdf.set(cid, data);
        let pid = pdf.alloc();
        let (w, h) = (page.width() * PT, page.height() * PT);
        pdf.set(
            pid,
            format!("<< /Type /Page /Parent {pages_id} 0 R /MediaBox [0 0 {w:.2} {h:.2}] /Resources {resources} 0 R /Contents {cid} 0 R >>")
                .into_bytes(),
        );
        kids.push(pid);
    }

    let mut res = format!("<< /Font << /PzF1 {font} 0 R >>");
    if !alphas.is_empty() {
        res.push_str(" /ExtGState <<");
        for a in &alphas {
            let _ = write!(res, " /PzGS{a} {}", gstate(*a));
        }
        res.push_str(" >>");
    }
    if !images.is_empty() || !fondo_ids.is_empty() {
        res.push_str(" /XObject <<");
        for (k, id) in &images {
            let _ = write!(res, " /PzIm{k} {id} 0 R");
        }
        for (i, id) in &fondo_ids {
            let _ = write!(res, " /PzBg{i} {id} 0 R");
        }
        res.push_str(" >>");
    }
    res.push_str(" >>");
    pdf.set(resources, res.into_bytes());

    let kids_s: Vec<String> = kids.iter().map(|k| format!("{k} 0 R")).collect();
    pdf.set(pages_id, format!("<< /Type /Pages /Kids [{}] /Count {} >>", kids_s.join(" "), kids.len()).into_bytes());
    pdf.set(catalog, format!("<< /Type /Catalog /Pages {pages_id} 0 R >>").into_bytes());
    Ok(pdf.finish(catalog))
}

/// La fuente de los textos: Helvetica, una de las 14 que todo lector de PDF
/// trae de serie (no hay que incrustarla).
const FONT: &str = "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>";

/// Estado gráfico con la opacidad `a` (0–255) para rellenos y líneas.
fn gstate(a: u8) -> String {
    let v = a as f32 / 255.0;
    format!("<< /ca {v:.3} /CA {v:.3} >>")
}

/// Contenido de una página, en coordenadas del mundo: `m` es la matriz que
/// convierte mundo → espacio de la página del PDF (en un PDF propio, escala
/// 0,75 y eje Y hacia arriba; sobre un PDF importado, además su giro y recorte).
///
/// `images` son las imágenes disponibles como /PzIm{id}; `paper` indica si se
/// pinta el papel y el patrón (no cuando debajo va la página de un PDF).
/// Devuelve el contenido y cuántos elementos se han dibujado en esta página.
fn page_content(doc: &Doc, page: Rect, m: [f32; 6], images: &BTreeSet<u64>, alphas: &mut BTreeSet<u8>, paper: bool) -> (String, usize) {
    let mut c = String::new();
    let mut drawn = 0;
    let _ = writeln!(c, "q {} {} {} {} {:.3} {:.3} cm", m[0], m[1], m[2], m[3], m[4], m[5]);
    // Recorte a la página.
    let _ = writeln!(c, "{} {} {} {} re W n", f(page.min.x), f(page.min.y), f(page.width()), f(page.height()));
    if paper {
        background(&mut c, page, doc.background, alphas);
    }

    for it in &doc.items {
        match it {
            Item::Stroke(s) => {
                let k = s.bounds();
                if !Rect::from_min_max(pos2(k[0], k[1]), pos2(k[2], k[3])).intersects(page) {
                    continue;
                }
                let g = ink::build_geometry(&s.points, 0.75, 1.0);
                set_fill(&mut c, s.color, alphas);
                outline(&mut c, &g.samples);
                c.push_str("f\n");
                drawn += 1;
            }
            Item::Text(t) => {
                // Caja aproximada (generosa) solo para saltarse las otras páginas.
                let lines = t.text.lines().count().max(1) as f32;
                let cols = t.text.lines().map(|l| l.chars().count()).max().unwrap_or(1).max(1) as f32;
                let r = Rect::from_min_size(pos2(t.pos[0], t.pos[1]), vec2(t.size * cols, t.size * 1.3 * lines));
                if !r.intersects(page) {
                    continue;
                }
                set_fill(&mut c, t.color, alphas);
                for (i, line) in t.text.lines().enumerate() {
                    let baseline = t.pos[1] + t.size * (0.8 + 1.2 * i as f32);
                    let _ = writeln!(
                        c,
                        "BT /PzF1 {} Tf 1 0 0 -1 {} {} Tm ({}) Tj ET",
                        f(t.size),
                        f(t.pos[0]),
                        f(baseline),
                        pdf_text(line)
                    );
                }
                drawn += 1;
            }
            Item::Image(im) => {
                let r = Rect::from_min_size(pos2(im.pos[0], im.pos[1]), vec2(im.size[0], im.size[1]));
                if !r.intersects(page) {
                    continue;
                }
                if images.contains(&im.id) {
                    c.push_str("/PzGS255 gs\n");
                    alphas.insert(255);
                    let _ = writeln!(c, "q {} 0 0 {} {} {} cm /PzIm{} Do Q", f(r.width()), f(-r.height()), f(r.min.x), f(r.max.y), im.id);
                    drawn += 1;
                }
            }
        }
    }
    c.push_str("Q\n");
    (c, drawn)
}

/// Papel y patrón de la página (con pasos fijos, como a zoom 100 %).
fn background(c: &mut String, page: Rect, bg: Background, alphas: &mut BTreeSet<u8>) {
    let p = bg.paper.color();
    set_fill(c, [p.r(), p.g(), p.b(), 255], alphas);
    let _ = writeln!(c, "{} {} {} {} re f", f(page.min.x), f(page.min.y), f(page.width()), f(page.height()));
    let ink = bg.paper.pattern_ink();
    let strength = if bg.paper.is_dark() { 0.16 } else { 0.28 };
    let a = |k: f32| ((strength * k).clamp(0.0, 1.0) * 255.0) as u8;
    let (x0, x1, y0, y1) = (page.min.x, page.max.x, page.min.y, page.max.y);
    match bg.pattern {
        Pattern::Plain => {}
        Pattern::Grid => {
            for (major, k) in [(false, 0.7), (true, 1.6)] {
                set_stroke(c, [ink.r(), ink.g(), ink.b(), a(k)], alphas);
                let _ = writeln!(c, "{} w", if major { 0.8 } else { 0.6 });
                let step = 24.0;
                let mut i = (x0 / step).ceil() as i64;
                while i as f32 * step <= x1 {
                    if (i.rem_euclid(4) == 0) == major {
                        let x = i as f32 * step;
                        let _ = writeln!(c, "{} {} m {} {} l", f(x), f(y0), f(x), f(y1));
                    }
                    i += 1;
                }
                let mut j = (y0 / step).ceil() as i64;
                while j as f32 * step <= y1 {
                    if (j.rem_euclid(4) == 0) == major {
                        let y = j as f32 * step;
                        let _ = writeln!(c, "{} {} m {} {} l", f(x0), f(y), f(x1), f(y));
                    }
                    j += 1;
                }
                c.push_str("S\n");
            }
        }
        Pattern::Dots => {
            for (major, k, r) in [(false, 1.6, 1.1), (true, 2.4, 1.6)] {
                set_fill(c, [ink.r(), ink.g(), ink.b(), a(k)], alphas);
                let step = 24.0;
                let mut j = (y0 / step).ceil() as i64;
                while j as f32 * step <= y1 {
                    let mut i = (x0 / step).ceil() as i64;
                    while i as f32 * step <= x1 {
                        if (i.rem_euclid(4) == 0 && j.rem_euclid(4) == 0) == major {
                            circle(c, pos2(i as f32 * step, j as f32 * step), r);
                        }
                        i += 1;
                    }
                    j += 1;
                }
                c.push_str("f\n");
            }
        }
        Pattern::Lines => {
            set_stroke(c, [ink.r(), ink.g(), ink.b(), a(1.0)], alphas);
            c.push_str("0.7 w\n");
            let step = 32.0;
            let mut j = (y0 / step).ceil() as i64;
            while j as f32 * step <= y1 {
                let y = j as f32 * step;
                let _ = writeln!(c, "{} {} m {} {} l", f(x0), f(y), f(x1), f(y));
                j += 1;
            }
            c.push_str("S\n");
        }
    }
}

/// Contorno de un trazo de grosor variable, con extremos redondos.
fn outline(c: &mut String, s: &[ink::Sample]) {
    match s.len() {
        0 => {}
        1 => circle(c, s[0].p, s[0].hw),
        n => {
            let mut pts: Vec<Pos2> = Vec::with_capacity(2 * n + 20);
            pts.extend(s.iter().map(|q| q.p + q.n * q.hw));
            // Extremo final: de +n a -n pasando por delante.
            let e = &s[n - 1];
            let dir = |a: Pos2, b: Pos2| {
                let d = b - a;
                if d.length() > 1e-4 { d / d.length() } else { Vec2::X }
            };
            let t_end = dir(s[n - 2].p, e.p); // dirección de avance al final
            for k in 1..8 {
                let a = PI * k as f32 / 8.0;
                pts.push(e.p + (e.n * a.cos() + t_end * a.sin()) * e.hw);
            }
            pts.extend(s.iter().rev().map(|q| q.p - q.n * q.hw));
            let b = &s[0];
            let t_start = dir(b.p, s[1].p);
            for k in 1..8 {
                let a = PI * k as f32 / 8.0;
                pts.push(b.p + (-b.n * a.cos() - t_start * a.sin()) * b.hw);
            }
            let _ = writeln!(c, "{} {} m", f(pts[0].x), f(pts[0].y));
            for p in &pts[1..] {
                let _ = writeln!(c, "{} {} l", f(p.x), f(p.y));
            }
            c.push_str("h\n");
        }
    }
}

/// Círculo con 4 curvas de Bézier.
fn circle(c: &mut String, p: Pos2, r: f32) {
    let k = 0.5523 * r;
    let _ = writeln!(
        c,
        "{} {} m {} {} {} {} {} {} c {} {} {} {} {} {} c {} {} {} {} {} {} c {} {} {} {} {} {} c h",
        f(p.x + r), f(p.y),
        f(p.x + r), f(p.y + k), f(p.x + k), f(p.y + r), f(p.x), f(p.y + r),
        f(p.x - k), f(p.y + r), f(p.x - r), f(p.y + k), f(p.x - r), f(p.y),
        f(p.x - r), f(p.y - k), f(p.x - k), f(p.y - r), f(p.x), f(p.y - r),
        f(p.x + k), f(p.y - r), f(p.x + r), f(p.y - k), f(p.x + r), f(p.y),
    );
}

fn set_fill(c: &mut String, rgba: [u8; 4], alphas: &mut BTreeSet<u8>) {
    alphas.insert(rgba[3]);
    let _ = writeln!(c, "/PzGS{} gs {:.3} {:.3} {:.3} rg", rgba[3], rgba[0] as f32 / 255.0, rgba[1] as f32 / 255.0, rgba[2] as f32 / 255.0);
}

fn set_stroke(c: &mut String, rgba: [u8; 4], alphas: &mut BTreeSet<u8>) {
    alphas.insert(rgba[3]);
    let _ = writeln!(c, "/PzGS{} gs {:.3} {:.3} {:.3} RG", rgba[3], rgba[0] as f32 / 255.0, rgba[1] as f32 / 255.0, rgba[2] as f32 / 255.0);
}

fn f(v: f32) -> String {
    let s = format!("{v:.2}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.to_owned() }
}

/// Texto para Helvetica WinAnsi: Latin-1 directo (tildes, ñ, ¿, ¡…), el resto '?'.
fn pdf_text(s: &str) -> String {
    let mut out = String::new();
    for ch in s.chars() {
        let code = match ch {
            '€' => 0x80,
            '“' => 0x93,
            '”' => 0x94,
            '‘' => 0x91,
            '’' => 0x92,
            '–' => 0x96,
            '—' => 0x97,
            '…' => 0x85,
            c if (c as u32) < 0x100 => c as u32,
            _ => '?' as u32,
        };
        match code {
            0x28 | 0x29 | 0x5C => {
                out.push('\\');
                out.push(code as u8 as char);
            }
            0x20..=0x7E => out.push(code as u8 as char),
            _ => {
                let _ = write!(out, "\\{code:03o}");
            }
        }
    }
    out
}

/// Imagen → JPEG RGB (la transparencia se aplana sobre blanco).
fn to_jpeg(data: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let img = image::load_from_memory(data).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    let mut rgb = image::RgbImage::new(w, h);
    for (x, y, p) in img.enumerate_pixels() {
        let a = p[3] as u32;
        let mix = |c: u8| ((c as u32 * a + 255 * (255 - a)) / 255) as u8;
        rgb.put_pixel(x, y, image::Rgb([mix(p[0]), mix(p[1]), mix(p[2])]));
    }
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 90).encode_image(&rgb).ok()?;
    Some((w, h, out))
}

/// Escritor mínimo de PDF 1.4: objetos numerados + tabla xref.
#[derive(Default)]
struct Pdf {
    objs: Vec<Option<Vec<u8>>>,
}

impl Pdf {
    fn alloc(&mut self) -> usize {
        self.objs.push(None);
        self.objs.len()
    }
    fn set(&mut self, id: usize, data: Vec<u8>) {
        self.objs[id - 1] = Some(data);
    }
    fn finish(self, root: usize) -> Vec<u8> {
        let mut out = b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n".to_vec();
        let mut offsets = Vec::new();
        for (i, o) in self.objs.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
            out.extend_from_slice(o.as_deref().unwrap_or(b"null"));
            out.extend_from_slice(b"\nendobj\n");
        }
        let xref = out.len();
                out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", self.objs.len() + 1).as_bytes());
        for off in offsets {
            out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(format!("trailer\n<< /Size {} /Root {root} 0 R >>\nstartxref\n{xref}\n%%EOF\n", self.objs.len() + 1).as_bytes());
        out
    }
}

/// Anotar sobre un PDF que ya existe: se abre el original con `lopdf` y a
/// cada página anotada se le añade, al final, un trozo de contenido con los
/// trazos, textos e imágenes. Las páginas sin anotar no se tocan.
mod overlay {
    use super::*;
    use lopdf::{Dictionary, Document, Object, ObjectId, Stream, dictionary};

    /// Busca `key` en la página o, si no la tiene, en sus antepasados: en un
    /// PDF el tamaño, el giro y los recursos se pueden heredar del nodo padre.
    fn inherited(pdf: &Document, mut id: ObjectId, key: &[u8]) -> Option<Object> {
        // El tope evita un bucle infinito en un PDF con el árbol mal formado.
        for _ in 0..64 {
            let d = pdf.get_dictionary(id).ok()?;
            if let Ok(v) = d.get(key) {
                return pdf.dereference(v).ok().map(|(_, o)| o.clone());
            }
            id = d.get(b"Parent").ok()?.as_reference().ok()?;
        }
        None
    }

    /// Un rectángulo de PDF `[x0 y0 x1 y1]` (las esquinas pueden venir en cualquier orden).
    fn rect(pdf: &Document, o: &Object) -> Option<[f32; 4]> {
        let a = o.as_array().ok()?;
        if a.len() != 4 {
            return None;
        }
        let mut v = [0.0; 4];
        for (i, n) in a.iter().enumerate() {
            v[i] = pdf.dereference(n).ok()?.1.as_float().ok()?;
        }
        Some([v[0].min(v[2]), v[1].min(v[3]), v[0].max(v[2]), v[1].max(v[3])])
    }

    /// Caja visible de la página (CropBox recortada a MediaBox, como hace
    /// Quartz al dibujarla) y su giro en grados (0, 90, 180 o 270).
    fn geometry(pdf: &Document, id: ObjectId) -> Option<([f32; 4], i32)> {
        let media = rect(pdf, &inherited(pdf, id, b"MediaBox")?)?;
        let visible = match inherited(pdf, id, b"CropBox").and_then(|o| rect(pdf, &o)) {
            Some(c) => [c[0].max(media[0]), c[1].max(media[1]), c[2].min(media[2]), c[3].min(media[3])],
            None => media,
        };
        let visible = if visible[2] > visible[0] && visible[3] > visible[1] { visible } else { media };
        let rot = inherited(pdf, id, b"Rotate").and_then(|o| o.as_float().ok()).unwrap_or(0.0) as i32;
        Some((visible, rot.rem_euclid(360) / 90 * 90))
    }

    /// Matriz mundo → espacio de la página original.
    ///
    /// Va en dos pasos. Primero del mundo (Y hacia abajo) a la página *tal
    /// como se ve*, en puntos y con Y hacia arriba. Después se deshace el giro:
    /// una página con /Rotate 90 se muestra girada, pero su contenido se sigue
    /// escribiendo en el sistema sin girar, así que hay que "contragirar" lo
    /// que dibujamos para que al mostrarse quede donde el usuario lo pintó.
    pub(super) fn world_to_page(world: Rect, b: [f32; 4], rot: i32) -> [f32; 6] {
        let (bw, bh) = (b[2] - b[0], b[3] - b[1]);
        // Tamaño visible: con 90° o 270° ancho y alto se intercambian.
        let (dw, dh) = if rot == 90 || rot == 270 { (bh, bw) } else { (bw, bh) };
        let (sx, sy) = (dw / world.width(), dh / world.height());
        let d = [sx, 0.0, 0.0, -sy, -world.min.x * sx, world.max.y * sy];
        // Página vista (xd, yd) → espacio sin girar (x, y).
        let m = match rot {
            90 => [0.0, 1.0, -1.0, 0.0, b[2], b[1]],
            180 => [-1.0, 0.0, 0.0, -1.0, b[2], b[3]],
            270 => [0.0, -1.0, 1.0, 0.0, b[0], b[3]],
            _ => [1.0, 0.0, 0.0, 1.0, b[0], b[1]],
        };
        // Composición: primero `d`, luego `m`.
        [
            m[0] * d[0] + m[2] * d[1],
            m[1] * d[0] + m[3] * d[1],
            m[0] * d[2] + m[2] * d[3],
            m[1] * d[2] + m[3] * d[3],
            m[0] * d[4] + m[2] * d[5] + m[4],
            m[1] * d[4] + m[3] * d[5] + m[5],
        ]
    }

    /// Copia de un subdiccionario de recursos (/Font, /XObject…), esté escrito
    /// en línea o como referencia a otro objeto.
    fn sub_dict(pdf: &Document, res: &Dictionary, key: &[u8]) -> Dictionary {
        res.get(key).ok().and_then(|o| pdf.dereference(o).ok()).and_then(|(_, o)| o.as_dict().ok().cloned()).unwrap_or_default()
    }

    pub(super) fn render(doc: &Doc, source: &[u8], pages: &[Rect]) -> Result<Vec<u8>, String> {
        let mut pdf = Document::load_mem(source).map_err(|e| format!("no se pudo leer el PDF original: {e}"))?;
        if pdf.is_encrypted() {
            return Err("el PDF original está cifrado".into());
        }
        let ids: Vec<ObjectId> = pdf.get_pages().into_values().collect();
        if ids.len() != pages.len() {
            return Err("las páginas del PDF original no coinciden con las del proyecto".into());
        }

        // Objetos nuestros, compartidos por todas las páginas. Se crean la
        // primera vez que una página los necesita.
        let mut font: Option<ObjectId> = None;
        let mut states: BTreeMap<u8, ObjectId> = BTreeMap::new();
        let mut placed: BTreeMap<u64, ObjectId> = BTreeMap::new();
        let jpegs = doc_images(doc);
        let available: BTreeSet<u64> = jpegs.iter().map(|j| j.0).collect();

        for (id, world) in ids.into_iter().zip(pages) {
            let (visible, rot) = geometry(&pdf, id).ok_or("página sin tamaño en el PDF original")?;
            let mut alphas = BTreeSet::new();
            let (content, drawn) = page_content(doc, *world, world_to_page(*world, visible, rot), &available, &mut alphas, false);
            if drawn == 0 {
                continue;
            }

            // Recursos: los de la página (propios o heredados) más los nuestros.
            // Se copia el diccionario para no alterar uno compartido con otras páginas.
            let mut res = inherited(&pdf, id, b"Resources").and_then(|o| o.as_dict().ok().cloned()).unwrap_or_default();
            let mut fonts = sub_dict(&pdf, &res, b"Font");
            let font_id = *font.get_or_insert_with(|| {
                pdf.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica", "Encoding" => "WinAnsiEncoding" })
            });
            fonts.set("PzF1", font_id);
            res.set("Font", fonts);

            let mut gs = sub_dict(&pdf, &res, b"ExtGState");
            for a in alphas {
                let v = a as f32 / 255.0;
                let gid = *states.entry(a).or_insert_with(|| pdf.add_object(dictionary! { "ca" => v, "CA" => v }));
                gs.set(format!("PzGS{a}"), gid);
            }
            res.set("ExtGState", gs);

            let mut xobjects = sub_dict(&pdf, &res, b"XObject");
            for (key, w, h, jpeg) in &jpegs {
                if !content.contains(&format!("/PzIm{key} Do")) {
                    continue;
                }
                let xid = *placed.entry(*key).or_insert_with(|| {
                    let d = dictionary! {
                        "Type" => "XObject", "Subtype" => "Image", "Width" => *w as i64, "Height" => *h as i64,
                        "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8, "Filter" => "DCTDecode",
                    };
                    // Un JPEG ya va comprimido: volver a comprimirlo no ahorra nada.
                    pdf.add_object(Stream::new(d, jpeg.clone()).with_compression(false))
                });
                xobjects.set(format!("PzIm{key}"), xid);
            }
            res.set("XObject", xobjects);

            // Contenido: [ "q" · lo original · "Q" + nuestra capa ].
            // El q/Q (guardar/restaurar estado) aísla nuestra capa de lo que el
            // original haya dejado cambiado: matriz, recorte, colores…
            let old = pdf.get_page_contents(id);
            let open = pdf.add_object(Stream::new(Dictionary::new(), b"q\n".to_vec()));
            let mut layer = Stream::new(Dictionary::new(), format!("\nQ\n{content}").into_bytes());
            let _ = layer.compress();
            let layer = pdf.add_object(layer);
            let mut contents = vec![Object::Reference(open)];
            contents.extend(old.into_iter().map(Object::Reference));
            contents.push(Object::Reference(layer));

            let page = pdf.get_dictionary_mut(id).map_err(|e| e.to_string())?;
            page.set("Resources", res);
            page.set("Contents", contents);
        }

        let mut out = Vec::new();
        pdf.save_to(&mut out).map_err(|e| e.to_string())?;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Layout, Stroke, StrokePoint, TextBox};

    fn sample_doc(layout: Layout) -> Doc {
        let mut doc = Doc { layout, ..Default::default() };
        let points = (0..40).map(|i| StrokePoint { x: 100.0 + i as f32 * 10.0, y: 200.0 + (i as f32 * 0.3).sin() * 40.0, w: 4.0 }).collect();
        doc.items.push(Item::Stroke(Stroke { points, color: [20, 20, 20, 255], highlighter: false, cache: Default::default() }));
        doc.items.push(Item::Text(TextBox { pos: [100.0, 400.0], text: "Hola, ¿qué tal? (año 2026)".into(), size: 28.0, color: [10, 10, 10, 255] }));
        doc
    }

    #[test]
    fn a4_pdf_has_one_page_per_a4_and_valid_structure() {
        let pdf = render(&sample_doc(Layout::A4 { pages: 3, landscape: false })).unwrap();
        let s = String::from_utf8_lossy(&pdf);
        assert!(s.starts_with("%PDF-1.4"));
        assert!(s.contains("/Count 3"));
        assert!(s.contains("/MediaBox [0 0 595.27 841.88]") || s.contains("/MediaBox [0 0 595.28 841.88]"), "{}", &s[..400]);
        assert!(s.contains("(Hola, \\277qu\\351 tal? \\(a\\361o 2026\\)) Tj"));
        // La tabla xref apunta a donde empieza cada objeto.
        let xref_at: usize = s.rsplit("startxref\n").next().unwrap().lines().next().unwrap().parse().unwrap();
        assert!(pdf[xref_at..].starts_with(b"xref"));
        // Y cada entrada de la tabla apunta a "N 0 obj".
        let table = &s[s.rfind("xref\n").unwrap()..];
        for (i, line) in table.lines().skip(3).take_while(|l| l.ends_with(" n ")).enumerate() {
            let off: usize = line[..10].parse().unwrap();
            assert!(pdf[off..].starts_with(format!("{} 0 obj", i + 1).as_bytes()));
        }
    }

    #[test]
    fn infinite_canvas_exports_one_page_around_content() {
        let pdf = render(&sample_doc(Layout::Infinite)).unwrap();
        assert!(String::from_utf8_lossy(&pdf).contains("/Count 1"));
        assert!(render(&Doc::default()).is_err());
    }
}

#[cfg(test)]
mod overlay_tests {
    use super::*;
    use crate::model::{Layout, PdfSource, Stroke, StrokePoint, TextBox, A4_H, A4_W, PAGE_GAP};
    use std::sync::Arc;

    /// Un PDF de partida de `n` páginas A4, hecho con nuestro propio exportador.
    fn source(n: u32) -> Vec<u8> {
        let mut doc = Doc { layout: Layout::A4 { pages: n, landscape: false }, ..Default::default() };
        for i in 0..n {
            let y = i as f32 * (A4_H + PAGE_GAP) + 80.0;
            doc.items.push(Item::Text(TextBox { pos: [80.0, y], text: "ORIGINAL".into(), size: 30.0, color: [0, 0, 0, 255] }));
        }
        render(&doc).unwrap()
    }

    fn dot(x: f32, y: f32, w: f32, color: [u8; 4]) -> Item {
        let points = vec![StrokePoint { x: x - 1.0, y, w }, StrokePoint { x: x + 1.0, y, w }];
        Item::Stroke(Stroke { points, color, highlighter: color[3] < 255, cache: Default::default() })
    }

    /// Proyecto sobre `bytes` con las páginas del tamaño dado (mundo).
    fn project(bytes: Vec<u8>, sizes: Vec<[f32; 2]>) -> Doc {
        Doc { layout: Layout::Pdf { pages: sizes.len() as u32 }, pdf: Some(Arc::new(PdfSource { sizes, data: Arc::new(bytes) })), ..Default::default() }
    }

    #[test]
    fn overlay_keeps_the_original_pages_and_adds_a_layer_only_where_annotated() {
        let mut doc = project(source(3), vec![[A4_W, A4_H]; 3]);
        // Subrayado y nota en la página 2; las otras dos, sin tocar.
        let y2 = A4_H + PAGE_GAP;
        doc.items.push(dot(300.0, y2 + 200.0, 20.0, [255, 214, 10, 90]));
        doc.items.push(Item::Text(TextBox { pos: [100.0, y2 + 400.0], text: "nota".into(), size: 20.0, color: [200, 0, 0, 255] }));
        let out = render(&doc).unwrap();

        let pdf = lopdf::Document::load_mem(&out).expect("el PDF exportado debe ser válido");
        let pages = pdf.get_pages();
        assert_eq!(pages.len(), 3);
        let content = |n: u32| String::from_utf8_lossy(&pdf.get_page_content(pages[&n])).into_owned();
        // La página 2 conserva lo original y lleva encima lo anotado, aislado con q … Q.
        let c2 = content(2);
        let (orig, nota) = (c2.find("(ORIGINAL) Tj").unwrap(), c2.find("(nota) Tj").unwrap());
        assert!(orig < nota, "la anotación debe ir encima del original");
        assert!(c2.starts_with("q\n") && c2[orig..nota].contains("\nQ\n"));
        assert!(c2.contains("/PzGS90 gs"), "falta el subrayado semitransparente");
        // Las páginas sin anotar quedan exactamente como estaban.
        assert_eq!(pdf.get_page_contents(pages[&1]).len(), 1);
        assert!(!content(1).contains("nota") && !content(3).contains("nota"));
        // Los recursos de la página 2 declaran lo que usa la capa.
        let (res, _) = pdf.get_page_resources(pages[&2]).unwrap();
        let res = res.expect("recursos en la propia página");
        assert!(pdf.get_dict_in_dict(res, b"ExtGState").unwrap().has(b"PzGS90"));
        assert!(pdf.get_dict_in_dict(res, b"Font").unwrap().has(b"PzF1"));
    }

    #[test]
    fn world_to_page_undoes_rotation_and_crop() {
        // Caja visible de 400 × 600 pt con origen en (50, 100).
        let b = [50.0, 100.0, 450.0, 700.0];
        let apply = |m: [f32; 6], x: f32, y: f32| (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]);
        let near = |a: (f32, f32), e: (f32, f32)| (a.0 - e.0).abs() < 1e-2 && (a.1 - e.1).abs() < 1e-2;
        // Sin giro: la esquina superior izquierda del mundo es la superior izquierda de la caja.
        let w0 = Rect::from_min_size(pos2(10.0, 2000.0), vec2(400.0 / PT, 600.0 / PT));
        let m = overlay::world_to_page(w0, b, 0);
        assert!(near(apply(m, w0.min.x, w0.min.y), (50.0, 700.0)));
        assert!(near(apply(m, w0.max.x, w0.max.y), (450.0, 100.0)));
        // Girada 90° (se ve apaisada): lo que se ve arriba a la izquierda es
        // la esquina inferior izquierda de la caja sin girar.
        let w90 = Rect::from_min_size(pos2(0.0, 0.0), vec2(600.0 / PT, 400.0 / PT));
        let m = overlay::world_to_page(w90, b, 90);
        assert!(near(apply(m, 0.0, 0.0), (50.0, 100.0)));
        assert!(near(apply(m, w90.max.x, w90.max.y), (450.0, 700.0)));
        // Con cualquier giro, las cuatro esquinas del mundo caen en esquinas de la caja.
        for rot in [0, 90, 180, 270] {
            let w = if rot % 180 == 0 { w0 } else { w90 };
            let m = overlay::world_to_page(w, b, rot);
            for c in [w.left_top(), w.right_top(), w.left_bottom(), w.right_bottom()] {
                let (x, y) = apply(m, c.x, c.y);
                assert!(((x - 50.0).abs() < 1e-2 || (x - 450.0).abs() < 1e-2) && ((y - 100.0).abs() < 1e-2 || (y - 700.0).abs() < 1e-2), "giro {rot}: ({x}, {y})");
            }
        }
    }

    /// De punta a punta con Quartz: se importa un PDF girado y recortado, se
    /// pinta un punto, se exporta, y al dibujar el resultado el punto está
    /// exactamente donde se pintó (y el contenido original sigue ahí).
    #[cfg(target_os = "macos")]
    #[test]
    fn annotations_land_where_drawn_on_rotated_and_cropped_pages() {
        for rot in [0i64, 90, 180, 270] {
            // PDF original: una página con un punto negro "de fábrica", luego
            // girada y recortada a mano con lopdf.
            let mut base = Doc { layout: Layout::A4 { pages: 1, landscape: false }, ..Default::default() };
            base.background = Background { pattern: Pattern::Plain, paper: crate::background::Paper::White };
            base.items.push(dot(400.0, 500.0, 30.0, [0, 0, 0, 255]));
            let mut pdf = lopdf::Document::load_mem(&render(&base).unwrap()).unwrap();
            let id = pdf.get_pages()[&1];
            let page = pdf.get_dictionary_mut(id).unwrap();
            page.set("Rotate", rot);
            page.set("CropBox", vec![50.into(), 100.into(), 450.into(), 700.into()]);
            let mut bytes = Vec::new();
            pdf.save_to(&mut bytes).unwrap();

            let mut doc = crate::pdf_doc::import(bytes.clone()).unwrap();
            let size = doc.pages()[0].size();
            let expect = if rot % 180 == 0 { vec2(400.0 / PT, 600.0 / PT) } else { vec2(600.0 / PT, 400.0 / PT) };
            assert!((size - expect).length() < 0.5, "giro {rot}: tamaño {size:?}");

            // A 96 ppp un píxel es una unidad del mundo.
            let px = |rgba: &[u8], w: u32, x: u32, y: u32| rgba[((y * w + x) * 4) as usize];
            let (w, _, antes) = crate::pdf_doc::rasterize_page(&bytes, 0, 96.0).unwrap();
            assert_eq!(px(&antes, w, 150, 120), 255, "giro {rot}: ahí no había nada");

            doc.items.push(dot(150.0, 120.0, 24.0, [0, 0, 0, 255]));
            let out = render(&doc).unwrap();
            let (w2, _, despues) = crate::pdf_doc::rasterize_page(&out, 0, 96.0).unwrap();
            assert_eq!(w2, w);
            assert_eq!(px(&despues, w, 150, 120), 0, "giro {rot}: el punto no está donde se pintó");
            assert_eq!(px(&despues, w, 150, 160), 255, "giro {rot}: el punto se ha deformado");
            // Fuera del punto nuevo, la página es idéntica a la original.
            let iguales = antes.chunks_exact(4).zip(despues.chunks_exact(4)).enumerate().all(|(i, (a, b))| {
                let (x, y) = (i as u32 % w, i as u32 / w);
                a == b || ((x as f32 - 150.0).abs() < 16.0 && (y as f32 - 120.0).abs() < 16.0)
            });
            assert!(iguales, "giro {rot}: el original ha cambiado");
        }
    }

    /// Si `lopdf` no puede con el original, se exporta con las páginas como imagen.
    #[cfg(target_os = "macos")]
    #[test]
    fn falls_back_to_rasterized_pages_when_page_counts_disagree() {
        // Se fuerza el fallo diciendo que hay 1 página cuando el PDF tiene 2:
        // la capa vectorial se niega y entra el plan B.
        let doc = project(source(2), vec![[A4_W, A4_H]]);
        let out = render(&doc).unwrap();
        let s = String::from_utf8_lossy(&out);
        assert!(s.contains("/Count 1") && s.contains("/PzBg0 Do"));
        assert_eq!(crate::pdf_doc::page_sizes(&out).unwrap().len(), 1);
    }
}

#[cfg(test)]
mod sample {
    use super::*;
    use crate::background::{Paper, Pattern};
    use crate::model::{Layout, Stroke, StrokePoint, TextBox};

    /// Prueba con un PDF de verdad: lo importa, subraya y anota cada página,
    /// lo exporta a `PDF_SALIDA` y comprueba que el resultado se abre y
    /// conserva páginas y tamaños.
    /// `PDF_ENTRADA=a.pdf PDF_SALIDA=b.pdf cargo test -p pizarra pdf_anotado -- --ignored --nocapture`
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore]
    fn pdf_anotado() {
        let (Ok(input), Ok(output)) = (std::env::var("PDF_ENTRADA"), std::env::var("PDF_SALIDA")) else { return };
        let bytes = std::fs::read(input).unwrap();
        let mut doc = crate::pdf_doc::import(bytes.clone()).unwrap();
        for (i, page) in doc.pages().into_iter().enumerate() {
            let y = page.min.y + page.height() * 0.25;
            let hl = (0..30).map(|k| StrokePoint { x: page.min.x + page.width() * (0.15 + 0.7 * k as f32 / 29.0), y, w: 22.0 }).collect();
            doc.items.push(Item::Stroke(Stroke { points: hl, color: [255, 214, 10, 90], highlighter: true, cache: Default::default() }));
            let text = format!("Anotado · página {}", i + 1);
            doc.items.push(Item::Text(TextBox { pos: [page.min.x + 30.0, page.min.y + 30.0], text, size: 22.0, color: [220, 30, 30, 255] }));
        }
        let pages = page_rects(&doc);
        let vectorial = overlay::render(&doc, &bytes, &pages);
        println!("capa vectorial: {}", vectorial.as_ref().map(|b| format!("ok, {} bytes (original {})", b.len(), bytes.len())).unwrap_or_else(|e| format!("NO ({e}) → páginas como imagen")));
        let out = render(&doc).unwrap();
        std::fs::write(output, &out).unwrap();
        let (antes, despues) = (crate::pdf_doc::page_sizes(&bytes).unwrap(), crate::pdf_doc::page_sizes(&out).unwrap());
        assert_eq!(antes.len(), despues.len());
        for (a, b) in antes.iter().zip(&despues) {
            assert!((a[0] - b[0]).abs() < 1.0 && (a[1] - b[1]).abs() < 1.0, "{a:?} ≠ {b:?}");
        }
        println!("{} páginas", despues.len());
    }

    /// `PDF_MUESTRA=ruta.pdf cargo test -p pizarra pdf_muestra -- --ignored`
    #[test]
    #[ignore]
    fn pdf_muestra() {
        let Ok(path) = std::env::var("PDF_MUESTRA") else { return };
        let mut doc = Doc { layout: Layout::A4 { pages: 2, landscape: false }, ..Default::default() };
        doc.background = Background { pattern: Pattern::Grid, paper: Paper::Cream };
        // Una espiral con grosor variable (como la presión) y un subrayado de rotulador.
        let points = (0..400)
            .map(|i| {
                let t = i as f32 * 0.05;
                StrokePoint { x: 400.0 + t.cos() * (40.0 + t * 12.0), y: 420.0 + t.sin() * (40.0 + t * 12.0), w: 2.0 + 6.0 * (t * 0.7).sin().abs() }
            })
            .collect();
        doc.items.push(Item::Stroke(Stroke { points, color: [30, 30, 36, 255], highlighter: false, cache: Default::default() }));
        let hl = (0..30).map(|i| StrokePoint { x: 90.0 + i as f32 * 15.0, y: 150.0, w: 22.0 }).collect();
        doc.items.push(Item::Stroke(Stroke { points: hl, color: [255, 214, 10, 90], highlighter: true, cache: Default::default() }));
        doc.items.push(Item::Text(TextBox { pos: [90.0, 120.0], text: "Apuntes de Pizarra — ¿se lee bien?".into(), size: 30.0, color: [10, 90, 200, 255] }));
        doc.items.push(Item::Text(TextBox { pos: [90.0, 1300.0], text: "Página 2: añoranza, pingüino".into(), size: 24.0, color: [20, 20, 20, 255] }));
        std::fs::write(path, render(&doc).unwrap()).unwrap();
    }
}
