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
        doc.layout.pages()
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
    let mut pdf = Pdf::default();
    let catalog = pdf.alloc();
    let pages_id = pdf.alloc();
    let font = pdf.alloc();
    let resources = pdf.alloc();
    pdf.set(font, b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".to_vec());

    // Imágenes (una vez cada una).
    let mut images: BTreeMap<u64, usize> = BTreeMap::new();
    for it in &doc.items {
        if let Item::Image(im) = it {
            if images.contains_key(&im.id) {
                continue;
            }
            if let Some((w, h, jpeg)) = to_jpeg(&im.data) {
                let id = pdf.alloc();
                let mut data = format!(
                    "<< /Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode /Length {} >>\nstream\n",
                    jpeg.len()
                )
                .into_bytes();
                data.extend_from_slice(&jpeg);
                data.extend_from_slice(b"\nendstream");
                pdf.set(id, data);
                images.insert(im.id, id);
            }
        }
    }

    let mut alphas: BTreeSet<u8> = BTreeSet::new();
    let mut kids = Vec::new();
    for page in &pages {
        let content = page_content(doc, *page, &images, &mut alphas);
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

    let mut res = format!("<< /Font << /F1 {font} 0 R >>");
    if !alphas.is_empty() {
        res.push_str(" /ExtGState <<");
        for a in &alphas {
            let v = *a as f32 / 255.0;
            let _ = write!(res, " /GS{a} << /ca {v:.3} /CA {v:.3} >>");
        }
        res.push_str(" >>");
    }
    if !images.is_empty() {
        res.push_str(" /XObject <<");
        for (k, id) in &images {
            let _ = write!(res, " /Im{k} {id} 0 R");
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

/// Contenido de una página, en coordenadas del mundo: la matriz inicial
/// convierte mundo → PDF (escala 0,75 y eje Y hacia arriba).
fn page_content(doc: &Doc, page: Rect, images: &BTreeMap<u64, usize>, alphas: &mut BTreeSet<u8>) -> String {
    let mut c = String::new();
    let h = page.height() * PT;
    let _ = writeln!(c, "q {PT} 0 0 {} {:.3} {:.3} cm", -PT, -page.min.x * PT, h + page.min.y * PT);
    // Recorte a la página.
    let _ = writeln!(c, "{} {} {} {} re W n", f(page.min.x), f(page.min.y), f(page.width()), f(page.height()));
    background(&mut c, page, doc.background, alphas);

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
            }
            Item::Text(t) => {
                set_fill(&mut c, t.color, alphas);
                for (i, line) in t.text.lines().enumerate() {
                    let baseline = t.pos[1] + t.size * (0.8 + 1.2 * i as f32);
                    let _ = writeln!(
                        c,
                        "BT /F1 {} Tf 1 0 0 -1 {} {} Tm ({}) Tj ET",
                        f(t.size),
                        f(t.pos[0]),
                        f(baseline),
                        pdf_text(line)
                    );
                }
            }
            Item::Image(im) => {
                let r = Rect::from_min_size(pos2(im.pos[0], im.pos[1]), vec2(im.size[0], im.size[1]));
                if !r.intersects(page) {
                    continue;
                }
                if images.contains_key(&im.id) {
                    c.push_str("/GS255 gs\n");
                    alphas.insert(255);
                    let _ = writeln!(c, "q {} 0 0 {} {} {} cm /Im{} Do Q", f(r.width()), f(-r.height()), f(r.min.x), f(r.max.y), im.id);
                }
            }
        }
    }
    c.push_str("Q\n");
    c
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
    let _ = writeln!(c, "/GS{} gs {:.3} {:.3} {:.3} rg", rgba[3], rgba[0] as f32 / 255.0, rgba[1] as f32 / 255.0, rgba[2] as f32 / 255.0);
}

fn set_stroke(c: &mut String, rgba: [u8; 4], alphas: &mut BTreeSet<u8>) {
    alphas.insert(rgba[3]);
    let _ = writeln!(c, "/GS{} gs {:.3} {:.3} {:.3} RG", rgba[3], rgba[0] as f32 / 255.0, rgba[1] as f32 / 255.0, rgba[2] as f32 / 255.0);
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
mod sample {
    use super::*;
    use crate::background::{Paper, Pattern};
    use crate::model::{Layout, Stroke, StrokePoint, TextBox};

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
