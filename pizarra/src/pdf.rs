//! Exportación a PDF, escrita a mano (sin dependencias): todo en vectores.
//!
//! - Cada página A4 del documento es una página del PDF (595 × 842 pt). En el
//!   lienzo infinito se exporta una sola página del tamaño del contenido.
//! - Los trazos se exportan como su contorno relleno (el mismo grosor variable
//!   que se ve en pantalla), así que se pueden ampliar sin perder calidad.
//! - El texto va como texto real (Helvetica), se puede seleccionar y buscar.
//! - Las imágenes se incrustan como JPEG.
//! - Los iconos importados (AWS, Azure…; `iconpacks.rs`) van en vectores si
//!   su SVG se puede traducir tal cual; si no (degradados, recortes, o un
//!   icono que solo existe en PNG), como imagen con transparencia.
//! - Las figuras de diagrama (`nodes.rs`) van como vectores: las mismas
//!   polilíneas que se pintan en pantalla, con su relleno, sus rayas y su
//!   texto centrado. Las zonas, debajo de todo lo demás (como en pantalla).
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
use crate::edges::{self, Edge};
use crate::iconpacks::{self, VectorIcon};
use crate::ink;
use crate::model::{Doc, Item};
use crate::nodes::{self, Node, NodeKind};
use eframe::egui::{pos2, vec2, Pos2, Rect, Vec2};
use std::collections::{BTreeMap, BTreeSet};
use std::f32::consts::PI;
use std::fmt::Write as _;
use std::path::Path;
use std::sync::Arc;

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

/// De dónde salen los iconos importados al exportar: quién los da en
/// vectores y quién los dibuja a píxeles. La app usa el catálogo del usuario
/// (`PackSource::global`); los tests, uno fabricado en una carpeta temporal.
pub struct PackSource<'a> {
    pub vector: &'a dyn Fn(&str) -> Option<Arc<VectorIcon>>,
    pub raster: &'a dyn Fn(&str, u32) -> Option<Arc<eframe::egui::ColorImage>>,
}

impl PackSource<'static> {
    /// Los paquetes instalados en `~/Documents/Pizarra/Iconos`.
    pub fn global() -> Self {
        PackSource { vector: &iconpacks::vector, raster: &iconpacks::raster }
    }
}

/// Lado (en píxeles) al que se dibuja un icono que va al PDF como imagen:
/// a los 72 px que mide en el lienzo son unos 680 ppp, de sobra para imprimir.
const PACK_RASTER_PX: u32 = 512;

/// Un icono importado dibujado a píxeles, listo para el PDF: los colores
/// (RGB) y, aparte, la transparencia, comprimidos los dos con zlib.
struct PackImage {
    w: u32,
    h: u32,
    rgb: Vec<u8>,
    /// `None` si el icono es opaco entero (no hace falta máscara).
    alpha: Option<Vec<u8>>,
}

/// Cómo va al PDF cada icono importado que usa el documento.
enum PackArt {
    Vector(Arc<VectorIcon>),
    /// Índice en `Packs::images`; en el PDF se llama `/PzPk<índice>`.
    Image(usize),
}

/// Los iconos importados del documento, resueltos una sola vez. Los que no
/// se encuentran (paquete borrado, otro equipo) no están: saldrán como «?».
#[derive(Default)]
struct Packs {
    art: BTreeMap<String, PackArt>,
    images: Vec<PackImage>,
}

/// Comprime con zlib (el filtro `/FlateDecode` de PDF).
fn deflate(data: &[u8]) -> Vec<u8> {
    use std::io::Write as _;
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    // Escribir en un `Vec` en memoria no puede fallar.
    let _ = z.write_all(data);
    z.finish().unwrap_or_default()
}

fn pack_image(img: &eframe::egui::ColorImage) -> Option<PackImage> {
    let [w, h] = img.resolution();
    if w == 0 || h == 0 || img.pixels().len() != w * h {
        return None;
    }
    let mut rgb = Vec::with_capacity(w * h * 3);
    let mut alpha = Vec::with_capacity(w * h);
    for px in img.pixels() {
        // egui guarda el color ya multiplicado por su transparencia; el PDF
        // lo quiere sin multiplicar (la máscara va aparte).
        let [r, g, b, a] = px.to_srgba_unmultiplied();
        rgb.extend_from_slice(&[r, g, b]);
        alpha.push(a);
    }
    let opaque = alpha.iter().all(|a| *a == 255);
    Some(PackImage { w: w as u32, h: h as u32, rgb: deflate(&rgb), alpha: (!opaque).then(|| deflate(&alpha)) })
}

/// Resuelve los iconos importados que aparecen en `doc`.
///
/// En vectores siempre que se pueda. Si el SVG no se ha podido traducir con
/// exactitud (`approximate`: degradados, recortes…) o no hay SVG (un PNG), se
/// incrusta dibujado a píxeles: mejor una imagen fiel que un vector distinto
/// del icono oficial.
fn pack_art(doc: &Doc, src: &PackSource) -> Packs {
    let mut packs = Packs::default();
    for it in &doc.items {
        let Item::Node(n) = it else { continue };
        let Some(id) = n.pack.as_deref().filter(|_| n.kind == NodeKind::PackIcon) else { continue };
        if packs.art.contains_key(id) {
            continue;
        }
        let exact = (src.vector)(id).filter(|v| !v.approximate && !v.shapes.is_empty());
        let art = match exact {
            Some(v) => Some(PackArt::Vector(v)),
            None => (src.raster)(id, PACK_RASTER_PX).and_then(|img| pack_image(&img)).map(|img| {
                packs.images.push(img);
                PackArt::Image(packs.images.len() - 1)
            }),
        };
        if let Some(art) = art {
            packs.art.insert(id.to_owned(), art);
        }
    }
    packs
}

/// Objeto imagen comprimido con zlib. `space` es `DeviceRGB` (3 bytes por
/// píxel) o `DeviceGray` (1). `smask` es el número del objeto que hace de
/// máscara de transparencia (otra imagen, en grises: 0 = invisible).
fn flate_image_object(w: u32, h: u32, space: &str, data: &[u8], smask: Option<usize>) -> Vec<u8> {
    let mask = smask.map(|id| format!(" /SMask {id} 0 R")).unwrap_or_default();
    let mut out = format!(
        "<< /Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /{space} /BitsPerComponent 8 /Filter /FlateDecode{mask} /Length {} >>\nstream\n",
        data.len()
    )
    .into_bytes();
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
    out
}

/// Genera el PDF en memoria (con los iconos importados del usuario).
pub fn render(doc: &Doc) -> Result<Vec<u8>, String> {
    render_with(doc, &PackSource::global())
}

/// Igual, pero diciendo de dónde salen los iconos importados.
pub fn render_with(doc: &Doc, src: &PackSource) -> Result<Vec<u8>, String> {
    let pages = page_rects(doc);
    if pages.is_empty() {
        return Err("el lienzo está vacío".into());
    }
    let packs = &pack_art(doc, src);
    match doc.pdf.as_ref().filter(|_| doc.layout.is_pdf()) {
        // Sobre un PDF: el original + una capa de anotaciones por página.
        // Si `lopdf` no puede con él (cifrado, dañado…), plan B: cada página
        // como imagen de fondo. Se pierde el texto seleccionable, no el aspecto.
        Some(src) => overlay::render(doc, &src.data, &pages, packs).or_else(|e| render_rasterized(doc, &src.data, &pages, packs).map_err(|_| e)),
        None => render_own(doc, &pages, &[], packs),
    }
}

/// Plan B para documentos sobre PDF: páginas dibujadas a 200 ppp como fondo.
fn render_rasterized(doc: &Doc, source: &[u8], pages: &[Rect], packs: &Packs) -> Result<Vec<u8>, String> {
    let mut fondos = Vec::new();
    for i in 0..pages.len() {
        let (w, h, rgba) = crate::pdf_doc::rasterize_page(source, i, 200.0)?;
        let rgb: Vec<u8> = rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
        let img = image::RgbImage::from_raw(w, h, rgb).ok_or("imagen de página no válida")?;
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 88).encode_image(&img).map_err(|e| e.to_string())?;
        fondos.push((w, h, jpeg));
    }
    render_own(doc, pages, &fondos, packs)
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
            if !crate::svg::is_svg(&im.data) && seen.insert(im.id) {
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
fn render_own(doc: &Doc, pages: &[Rect], fondos: &[(u32, u32, Vec<u8>)], packs: &Packs) -> Result<Vec<u8>, String> {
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
    // Iconos importados que van como imagen: primero su máscara de
    // transparencia (si tiene) y luego la imagen, que apunta a ella.
    let mut pack_ids = Vec::new();
    for img in &packs.images {
        let smask = img.alpha.as_ref().map(|a| {
            let id = pdf.alloc();
            pdf.set(id, flate_image_object(img.w, img.h, "DeviceGray", a, None));
            id
        });
        let id = pdf.alloc();
        pdf.set(id, flate_image_object(img.w, img.h, "DeviceRGB", &img.rgb, smask));
        pack_ids.push(id);
    }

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
        content.push_str(&page_content(doc, *page, m, &visible, packs, &mut alphas, fondos.get(i).is_none()).0);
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
    if !images.is_empty() || !fondo_ids.is_empty() || !pack_ids.is_empty() {
        res.push_str(" /XObject <<");
        for (k, id) in pack_ids.iter().enumerate() {
            let _ = write!(res, " /PzPk{k} {id} 0 R");
        }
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
fn page_content(doc: &Doc, page: Rect, m: [f32; 6], images: &BTreeSet<u64>, packs: &Packs, alphas: &mut BTreeSet<u8>, paper: bool) -> (String, usize) {
    let mut c = String::new();
    let mut drawn = 0;
    let _ = writeln!(c, "q {} {} {} {} {:.3} {:.3} cm", m[0], m[1], m[2], m[3], m[4], m[5]);
    // Recorte a la página.
    let _ = writeln!(c, "{} {} {} {} re W n", f(page.min.x), f(page.min.y), f(page.width()), f(page.height()));
    if paper {
        background(&mut c, page, doc.background, alphas);
    }

    // Tres pasadas, como en pantalla: primero las zonas (DMZ, LAN…), que son
    // el "suelo" del diagrama; después los conectores (así las flechas acaban
    // en el borde de las figuras, que se pintan encima); y después todo lo
    // demás en su orden.
    let layer = |it: &Item| match it {
        Item::Node(n) if n.is_zone() => 0,
        Item::Edge(_) => 1,
        _ => 2,
    };
    // Fondo de las etiquetas de los conectores: el color del papel (blanco
    // si debajo va la página de un PDF importado).
    let paper_color = if paper {
        let p = doc.background.paper.color();
        [p.r(), p.g(), p.b(), 255]
    } else {
        [255, 255, 255, 255]
    };
    for pass in 0..3 {
        for it in doc.items.iter().filter(|it| layer(it) == pass) {
            match it {
                Item::Node(n) => {
                    if !n.bounds().intersects(page) {
                        continue;
                    }
                    node(&mut c, n, packs, alphas);
                    drawn += 1;
                }
                Item::Edge(e) => {
                    let Some(r) = edges::route(e, &doc.items) else { continue };
                    if !edges::bounds(e, &r).intersects(page) {
                        continue;
                    }
                    edge(&mut c, e, &r, paper_color, alphas);
                    drawn += 1;
                }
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
                    if crate::svg::is_svg(&im.data) {
                        if let Ok(tree) = crate::svg::parse(&im.data) {
                            let (ops,used)=iconpacks::pdf_ops(&iconpacks::vector_from_tree(&tree),[im.pos[0],im.pos[1],im.size[0],im.size[1]]);
                            c.push_str(&ops);
                            alphas.extend(used);
                            drawn+=1;
                        }
                    } else if images.contains(&im.id) {
                        c.push_str("/PzGS255 gs\n");
                        alphas.insert(255);
                        let _ = writeln!(c, "q {} 0 0 {} {} {} cm /PzIm{} Do Q", f(r.width()), f(-r.height()), f(r.min.x), f(r.max.y), im.id);
                        drawn += 1;
                    }
                }
            }
        }
    }
    c.push_str("Q\n");
    (c, drawn)
}

/// Una figura de diagrama: sus polilíneas (relleno y borde) y su texto.
///
/// Va entre `q` y `Q` (guardar/restaurar estado) para que las rayas y las
/// uniones redondeadas no se le peguen a lo que se dibuje después.
fn node(c: &mut String, n: &Node, packs: &Packs, alphas: &mut BTreeSet<u8>) {
    c.push_str("q 1 j 1 J\n");
    paths(c, &nodes::node_paths(n), alphas);
    if n.kind == NodeKind::PackIcon {
        pack_icon(c, n, packs, alphas);
    }
    node_text(c, n, alphas);
    c.push_str("Q\n");
}

/// El dibujo de un icono importado, en el mayor cuadrado que cabe en la caja
/// de la figura: sus vectores, su imagen o, si no se ha encontrado, el mismo
/// recuadro «?» que en pantalla. Nunca se deforma ni se tiñe.
fn pack_icon(c: &mut String, n: &Node, packs: &Packs, alphas: &mut BTreeSet<u8>) {
    let sq = n.icon_square();
    match n.pack.as_deref().and_then(|id| packs.art.get(id)) {
        Some(PackArt::Vector(v)) => {
            let (ops, used) = iconpacks::pdf_ops(v, [sq.min.x, sq.min.y, sq.width(), sq.height()]);
            c.push_str(&ops);
            alphas.extend(used);
        }
        Some(PackArt::Image(k)) => {
            let Some(img) = packs.images.get(*k) else { return };
            // Encajada sin deformar y centrada (no todos los iconos son cuadrados).
            let s = (sq.width() / img.w as f32).min(sq.height() / img.h as f32);
            let r = Rect::from_center_size(sq.center(), vec2(img.w as f32 * s, img.h as f32 * s));
            alphas.insert(255);
            // Una imagen ocupa el cuadrado 0–1 con la Y hacia arriba: de ahí
            // el alto en negativo y que se coloque por su borde de abajo.
            let _ = writeln!(c, "/PzGS255 gs q {} 0 0 {} {} {} cm /PzPk{k} Do Q", f(r.width()), f(-r.height()), f(r.min.x), f(r.max.y));
        }
        None => paths(c, &nodes::pack_placeholder_paths(sq), alphas),
    }
}

/// Un conector: su línea y sus puntas (las mismas polilíneas que en
/// pantalla, de `edges::edge_paths`) y, encima, su etiqueta sobre una
/// pastilla del color del papel para que la línea no la tache.
///
/// `1 j 0 J`: uniones redondeadas pero extremos cortados a ras, para que la
/// línea no se meta en la figura en la que acaba.
fn edge(c: &mut String, e: &Edge, r: &edges::Routed, paper: [u8; 4], alphas: &mut BTreeSet<u8>) {
    c.push_str("q 1 j 0 J\n");
    paths(c, &edges::edge_paths(e, r), alphas);
    let text = e.label_line();
    if !text.is_empty() {
        let size = e.label_size;
        let w = helvetica_width(&text, size);
        let pill = edges::label_pill(e, r, w);
        let pts = nodes::round_rect_pts(pill, pill.height() * 0.3);
        paths(c, &[nodes::PathDraw { pts, closed: true, fill: Some(paper), stroke: None, width: 0.0, dashed: false, hub: None }], alphas);
        set_fill(c, e.text_color(), alphas);
        // Centrado: la línea base queda algo por debajo del centro de la pastilla.
        let (x, baseline) = (pill.center().x - w / 2.0, pill.center().y + size * 0.35);
        let _ = writeln!(c, "BT /PzF1 {} Tf 1 0 0 -1 {} {} Tm ({}) Tj ET", f(size), f(x), f(baseline), pdf_text(&text));
    }
    c.push_str("Q\n");
}

/// Escribe una lista de polilíneas (relleno y/o línea, con sus rayas).
fn paths(c: &mut String, list: &[nodes::PathDraw], alphas: &mut BTreeSet<u8>) {
    for p in list {
        if p.pts.len() < 2 {
            continue;
        }
        let trace = |c: &mut String| {
            let _ = writeln!(c, "{} {} m", f(p.pts[0].x), f(p.pts[0].y));
            for q in &p.pts[1..] {
                let _ = writeln!(c, "{} {} l", f(q.x), f(q.y));
            }
            if p.closed {
                c.push_str("h\n");
            }
        };
        if let Some(fill) = p.fill.filter(|_| p.closed && p.pts.len() >= 3) {
            set_fill(c, fill, alphas);
            trace(c);
            c.push_str("f\n");
        }
        if let Some(stroke) = p.stroke.filter(|_| p.width > 0.0) {
            set_stroke(c, stroke, alphas);
            let _ = writeln!(c, "{} w", f(p.width));
            if p.dashed {
                // Operador `d`: [raya hueco] y por dónde empieza el patrón.
                let (dash, gap) = nodes::dash_pattern(p.width);
                let _ = writeln!(c, "[{} {}] 0 d", f(dash), f(gap));
            }
            trace(c);
            c.push_str("S\n");
            if p.dashed {
                c.push_str("[] 0 d\n");
            }
        }
    }
}

/// Texto de una figura: partido en líneas al ancho disponible y centrado
/// (o arriba a la izquierda en las zonas), midiendo con los anchos de Helvetica.
fn node_text(c: &mut String, n: &Node, alphas: &mut BTreeSet<u8>) {
    if n.text.trim().is_empty() {
        return;
    }
    let area = n.text_area();
    let size = n.text_size;
    let lines = nodes::wrap_text(&n.text, area.rect.width(), |s| helvetica_width(s, size));
    let line_h = size * 1.2;
    let top = if area.center_v { area.rect.center().y - line_h * lines.len() as f32 / 2.0 } else { area.rect.min.y };
    // Nota inclinada: el texto gira con el papel alrededor de su centro. La
    // matriz `cm` es ese giro (horario, con la Y del mundo hacia abajo).
    let ang = n.rotation();
    if ang != 0.0 {
        let (sin, cos) = ang.sin_cos();
        let k = n.rect().center();
        let _ = writeln!(c, "{cos:.5} {sin:.5} {:.5} {cos:.5} {} {} cm", -sin, f(k.x - cos * k.x + sin * k.y), f(k.y - sin * k.x - cos * k.y));
    }
    set_fill(c, n.text_color(), alphas);
    for (i, line) in lines.iter().enumerate() {
        if line.is_empty() {
            continue;
        }
        let x = if area.center_h { area.rect.center().x - helvetica_width(line, size) / 2.0 } else { area.rect.min.x };
        // La línea base queda a ~0,86 del alto de letra desde arriba del renglón.
        let baseline = top + line_h * i as f32 + size * 0.86;
        let _ = writeln!(c, "BT /PzF1 {} Tf 1 0 0 -1 {} {} Tm ({}) Tj ET", f(size), f(x), f(baseline), pdf_text(line));
    }
}

/// Ancho de un texto en Helvetica al tamaño `size`.
///
/// Un PDF con las fuentes estándar no trae sus medidas: hay que saberlas.
/// La tabla son los anchos oficiales (en milésimas del tamaño de letra) de
/// los caracteres ASCII del 32 (espacio) al 126 (~). Las letras con tilde
/// miden lo mismo que sin ella.
pub fn helvetica_width(s: &str, size: f32) -> f32 {
    #[rustfmt::skip]
    const W: [u16; 95] = [
        278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278, // espacio ! " # $ % & ' ( ) * + , - . /
        556, 556, 556, 556, 556, 556, 556, 556, 556, 556, 278, 278, 584, 584, 584, 556, // 0-9 : ; < = > ?
        1015, 667, 667, 722, 722, 667, 611, 778, 722, 278, 500, 667, 556, 833, 722, 778, // @ A-O
        667, 778, 722, 667, 611, 722, 667, 944, 667, 667, 611, 278, 278, 278, 469, 556, // P-Z [ \ ] ^ _
        333, 556, 556, 500, 556, 556, 278, 556, 556, 222, 222, 500, 222, 833, 556, 556, // ` a-o
        556, 556, 333, 500, 278, 556, 500, 722, 500, 500, 500, 334, 260, 334, 584,      // p-z { | } ~
    ];
    let units: u32 = s
        .chars()
        .map(|ch| {
            // Letra con tilde o diéresis → la letra base.
            let base = match ch {
                'á' | 'à' | 'ä' | 'â' | 'ã' => 'a',
                'é' | 'è' | 'ë' | 'ê' => 'e',
                'í' | 'ì' | 'ï' | 'î' => '\u{131}', // la i sin punto mide 278
                'ó' | 'ò' | 'ö' | 'ô' | 'õ' => 'o',
                'ú' | 'ù' | 'ü' | 'û' => 'u',
                'ñ' => 'n',
                'ç' => 'c',
                'Á' | 'À' | 'Ä' | 'Â' | 'Ã' => 'A',
                'É' | 'È' | 'Ë' | 'Ê' => 'E',
                'Í' | 'Ì' | 'Ï' | 'Î' => 'I',
                'Ó' | 'Ò' | 'Ö' | 'Ô' | 'Õ' => 'O',
                'Ú' | 'Ù' | 'Ü' | 'Û' => 'U',
                'Ñ' => 'N',
                'Ç' => 'C',
                other => other,
            };
            match base {
                '\u{131}' => 278,
                '¿' => 611,
                '¡' => 333,
                '·' | '•' => 278,
                '–' => 556,
                '—' | '…' => 1000,
                '€' => 556,
                c if (' '..='~').contains(&c) => W[c as usize - 32] as u32,
                _ => 556, // desconocido: un ancho medio
            }
        })
        .sum();
    units as f32 * size / 1000.0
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

    pub(super) fn render(doc: &Doc, source: &[u8], pages: &[Rect], packs: &Packs) -> Result<Vec<u8>, String> {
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
        let mut placed_packs: BTreeMap<usize, ObjectId> = BTreeMap::new();
        let jpegs = doc_images(doc);
        let available: BTreeSet<u64> = jpegs.iter().map(|j| j.0).collect();

        for (id, world) in ids.into_iter().zip(pages) {
            let (visible, rot) = geometry(&pdf, id).ok_or("página sin tamaño en el PDF original")?;
            let mut alphas = BTreeSet::new();
            let (content, drawn) = page_content(doc, *world, world_to_page(*world, visible, rot), &available, packs, &mut alphas, false);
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
            // Iconos importados que van como imagen (zlib + máscara de transparencia).
            for (k, img) in packs.images.iter().enumerate() {
                if !content.contains(&format!("/PzPk{k} Do")) {
                    continue;
                }
                let xid = *placed_packs.entry(k).or_insert_with(|| {
                    let image = |space: &str| {
                        dictionary! {
                            "Type" => "XObject", "Subtype" => "Image", "Width" => img.w as i64, "Height" => img.h as i64,
                            "ColorSpace" => space, "BitsPerComponent" => 8, "Filter" => "FlateDecode",
                        }
                    };
                    let mut d = image("DeviceRGB");
                    if let Some(a) = &img.alpha {
                        let mask = pdf.add_object(Stream::new(image("DeviceGray"), a.clone()).with_compression(false));
                        d.set("SMask", mask);
                    }
                    // Ya va comprimida: que `lopdf` no la comprima otra vez.
                    pdf.add_object(Stream::new(d, img.rgb.clone()).with_compression(false))
                });
                xobjects.set(format!("PzPk{k}"), xid);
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
        doc.items.push(Item::Stroke(Stroke { points, color: [20, 20, 20, 255], highlighter: false, cache: Default::default(), parent: None }));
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
mod node_tests {
    use super::*;
    use crate::icons::IconKind;
    use crate::model::{Layout, A4_H, PAGE_GAP};
    use crate::nodes::NodeKind;

    /// Un diagrama pequeño: una zona DMZ con un servidor dentro, una nube y un rombo.
    fn diagram(layout: Layout) -> Doc {
        let mut doc = Doc { layout, ..Default::default() };
        let mut add = |kind: NodeKind, x: f32, y: f32, text: &str, tweak: &dyn Fn(&mut Node)| {
            let id = doc.new_id();
            let mut n = Node::new(id, kind, pos2(x, y), [200, 30, 30, 255]);
            n.text = text.into();
            tweak(&mut n);
            doc.items.push(Item::Node(n));
        };
        add(NodeKind::Icon(IconKind::Server), 300.0, 300.0, "Servidor web", &|_| {});
        add(NodeKind::Cloud, 600.0, 200.0, "Internet", &|n| n.fill = Some(nodes::tint(n.stroke)));
        add(NodeKind::Diamond, 600.0, 400.0, "¿Permitido?", &|n| n.rect[2] = 260.0);
        // La zona se añade la última, pero debe dibujarse la primera.
        add(NodeKind::Zone, 320.0, 320.0, "DMZ", &|_| {});
        doc
    }

    #[test]
    fn nodes_are_exported_as_vectors_with_fill_dashes_and_text() {
        let doc = diagram(Layout::A4 { pages: 1, landscape: false });
        let pdf = render(&doc).unwrap();
        let s = String::from_utf8_lossy(&pdf);
        // Estructura válida: lopdf lo abre y tiene su página.
        let parsed = lopdf::Document::load_mem(&pdf).expect("PDF válido");
        assert_eq!(parsed.get_pages().len(), 1);
        // Relleno translúcido (y declarado en los recursos), rayas y texto.
        let gs = format!("/PzGS{}", nodes::TINT_ALPHA);
        assert!(s.contains(&format!("{gs} gs")) && s.contains(&format!("{gs} <<")), "falta el relleno suave");
        assert!(s.contains("] 0 d\n") && s.contains("[] 0 d"), "la zona va a rayas y luego se quitan");
        for text in ["(DMZ) Tj", "(Servidor web) Tj", "(Internet) Tj", "(\\277Permitido?) Tj"] {
            assert!(s.contains(text), "falta {text}");
        }
        // La zona, aunque sea el último elemento, va debajo: sale antes en el contenido.
        assert!(s.find("(DMZ) Tj").unwrap() < s.find("(Servidor web) Tj").unwrap());
        // Cada figura va aislada entre q y Q.
        assert_eq!(s.matches("q 1 j 1 J").count(), 4);
    }

    #[test]
    fn node_text_is_centered_with_helvetica_metrics() {
        // "Hola": H 722 + o 556 + l 222 + a 556 = 2056 milésimas.
        assert!((helvetica_width("Hola", 10.0) - 20.56).abs() < 1e-3);
        // Las tildes no cambian el ancho; la í mide como la i sin punto.
        assert_eq!(helvetica_width("añó", 10.0), helvetica_width("ano", 10.0));
        assert!((helvetica_width("í", 1000.0) - 278.0).abs() < 1e-2);
        // Un rectángulo de 200 de ancho centrado en x = 500: el texto empieza
        // en 500 - ancho/2.
        let mut doc = Doc::default();
        let mut n = Node::new(1, NodeKind::Rect, pos2(500.0, 300.0), [0, 0, 0, 255]);
        n.rect = [400.0, 250.0, 200.0, 100.0];
        n.text = "Hola".into();
        n.text_size = 20.0;
        doc.items.push(Item::Node(n));
        let s = String::from_utf8_lossy(&render(&doc).unwrap()).into_owned();
        let x = 500.0 - helvetica_width("Hola", 20.0) / 2.0;
        assert!(s.contains(&format!("Tm (Hola) Tj")) && s.contains(&format!("1 0 0 -1 {} ", f(x))), "x esperada {}", f(x));
    }

    #[test]
    fn long_text_wraps_inside_the_shape() {
        let mut doc = Doc::default();
        let mut n = Node::new(1, NodeKind::Rect, pos2(0.0, 0.0), [0, 0, 0, 255]);
        n.text = "Servidor de correo interno".into();
        doc.items.push(Item::Node(n));
        let s = String::from_utf8_lossy(&render(&doc).unwrap()).into_owned();
        assert!(s.matches(" Tj ET").count() >= 2, "debía partirse en varias líneas");
        assert!(!s.contains("(Servidor de correo interno)"));
    }

    #[test]
    fn infinite_canvas_page_wraps_the_nodes_and_each_a4_page_gets_only_its_own() {
        // Lienzo infinito: una página alrededor de las figuras.
        let pdf = render(&diagram(Layout::Infinite)).unwrap();
        assert!(String::from_utf8_lossy(&pdf).contains("/Count 1"));
        // A4 de dos páginas con una figura en la segunda: solo sale allí.
        let mut doc = Doc { layout: Layout::A4 { pages: 2, landscape: false }, ..Default::default() };
        let mut n = Node::new(1, NodeKind::Ellipse, pos2(300.0, A4_H + PAGE_GAP + 300.0), [0, 0, 0, 255]);
        n.text = "segunda".into();
        doc.items.push(Item::Node(n));
        let pdf = render(&doc).unwrap();
        let parsed = lopdf::Document::load_mem(&pdf).unwrap();
        let pages = parsed.get_pages();
        let content = |k: u32| String::from_utf8_lossy(&parsed.get_page_content(pages[&k])).into_owned();
        assert!(!content(1).contains("(segunda)") && content(2).contains("(segunda)"));
    }

    /// De punta a punta con Quartz: el PDF se dibuja y cada cosa está en su
    /// sitio, con la zona por debajo de la figura que contiene.
    #[cfg(target_os = "macos")]
    #[test]
    fn exported_nodes_render_where_they_are_and_zones_stay_behind() {
        use crate::background::Paper;
        let mut doc = Doc { layout: Layout::A4 { pages: 1, landscape: false }, ..Default::default() };
        doc.background = Background { pattern: Pattern::Plain, paper: Paper::White };
        // Caja roja maciza de (100,100) a (200,160)…
        let mut caja = Node::new(1, NodeKind::Rect, pos2(150.0, 130.0), [255, 0, 0, 255]);
        caja.rect = [100.0, 100.0, 100.0, 60.0];
        caja.fill = Some([255, 0, 0, 255]);
        doc.items.push(Item::Node(caja));
        // …y, añadida DESPUÉS, una zona azul maciza que la envuelve.
        let mut zona = Node::new(2, NodeKind::Zone, pos2(200.0, 200.0), [0, 0, 255, 255]);
        zona.rect = [50.0, 50.0, 300.0, 300.0];
        zona.fill = Some([0, 0, 255, 255]);
        doc.items.push(Item::Node(zona));
        let (w, _, rgba) = crate::pdf_doc::rasterize_page(&render(&doc).unwrap(), 0, 96.0).unwrap();
        let px = |x: u32, y: u32| {
            let i = ((y * w + x) * 4) as usize;
            [rgba[i], rgba[i + 1], rgba[i + 2]]
        };
        let near = |a: [u8; 3], b: [u8; 3]| a.iter().zip(&b).all(|(x, y)| x.abs_diff(*y) < 40);
        assert!(near(px(150, 130), [255, 0, 0]), "la caja roja, encima de la zona: {:?}", px(150, 130));
        assert!(near(px(300, 300), [0, 0, 255]), "la zona azul: {:?}", px(300, 300));
        assert!(near(px(500, 500), [255, 255, 255]), "fuera, papel: {:?}", px(500, 500));
    }

    /// Nota adhesiva con algo escrito encima: en el PDF va primero el papel
    /// (opaco, con su sombra translúcida) y después el trazo; el texto gira
    /// con la nota. Y la opacidad elegida para un relleno llega al PDF.
    #[test]
    fn notes_export_under_their_strokes_and_fill_opacity_is_honoured() {
        use crate::model::{Stroke, StrokePoint};
        let mut doc = Doc { layout: Layout::A4 { pages: 1, landscape: false }, ..Default::default() };
        let id = doc.new_id();
        let mut note = Node::new(id, NodeKind::Note, pos2(300.0, 300.0), [0, 0, 0, 255]);
        note.tilt = 2.0;
        note.text = "comprar pan".into();
        doc.items.push(Item::Node(note));
        let points = (0..10).map(|k| StrokePoint { x: 260.0 + k as f32 * 8.0, y: 330.0, w: 3.0 }).collect();
        let mut st = Stroke { points, color: [200, 0, 0, 255], highlighter: false, cache: Default::default(), parent: None };
        nodes::attach_stroke(&doc.items, &mut st);
        assert_eq!(st.parent, Some(id));
        doc.items.push(Item::Stroke(st));
        // Una caja con relleno verde al 40 % (102 de 255) y borde al 50 % (128).
        let mut caja = Node::new(doc.new_id(), NodeKind::Rect, pos2(600.0, 600.0), [0, 0, 0, 128]);
        caja.fill = Some([0, 200, 0, 102]);
        doc.items.push(Item::Node(caja));

        let s = String::from_utf8_lossy(&render(&doc).unwrap()).into_owned();
        let paper = s.find("/PzGS255 gs 1.000 0.941 0.620 rg").expect("el papel amarillo, opaco");
        let ink = s.find("/PzGS255 gs 0.784 0.000 0.000 rg").expect("el trazo rojo");
        assert!(paper < ink, "el trazo va encima de su nota");
        assert!(s.contains("/PzGS13 gs 0.000 0.000 0.000 rg"), "sombra translúcida");
        assert!(s.contains(" cm\n/PzGS255 gs 0.102 0.102 0.102 rg\nBT"), "texto girado con la nota");
        assert!(s.contains("/PzGS102 gs 0.000 0.784 0.000 rg") && s.contains("/PzGS128 gs 0.000 0.000 0.000 RG"), "opacidades de relleno y borde");
        for a in [13, 102, 128, 255] {
            assert!(s.contains(&format!("/PzGS{a} << /ca {:.3}", a as f32 / 255.0)), "falta el estado gráfico de {a}");
        }
    }

    /// Un diagrama de muestra con todas las figuras, para verlo con los ojos:
    /// `DIAGRAMA_MUESTRA=ruta.pdf cargo test -p pizarra diagrama_muestra -- --ignored`
    #[test]
    #[ignore]
    fn diagrama_muestra() {
        let Ok(path) = std::env::var("DIAGRAMA_MUESTRA") else { return };
        let mut doc = Doc { layout: Layout::A4 { pages: 1, landscape: true }, ..Default::default() };
        let kinds = [
            NodeKind::Rect, NodeKind::RoundRect, NodeKind::Ellipse, NodeKind::Diamond,
            NodeKind::Cylinder, NodeKind::Document, NodeKind::Note, NodeKind::Cloud,
        ];
        let colors = [[28, 28, 30, 255], [10, 132, 255, 255], [255, 69, 58, 255], [40, 180, 80, 255]];
        for (k, kind) in kinds.into_iter().enumerate() {
            let c = pos2(160.0 + (k % 4) as f32 * 230.0, 120.0 + (k / 4) as f32 * 160.0);
            let mut n = Node::new(k as u64 + 1, kind, c, colors[k % 4]);
            n.text = format!("{kind:?} con un texto algo largo");
            if k % 2 == 1 && n.fill.is_none() {
                n.fill = Some(nodes::tint(n.stroke));
            }
            n.dashed = k == 2;
            doc.items.push(Item::Node(n));
        }
        for (k, info) in crate::icons::catalog().iter().enumerate() {
            let c = pos2(160.0 + (k % 8) as f32 * 110.0, 520.0 + (k / 8) as f32 * 120.0);
            doc.items.push(Item::Node(Node::new(100 + k as u64, NodeKind::Icon(info.kind), c, [28, 28, 30, 255])));
        }
        // Notas de colores, torcidas, una con algo escrito encima a mano.
        for (k, paper) in nodes::NOTE_PAPERS.into_iter().enumerate().skip(1) {
            let mut n = Node::new(200 + k as u64, NodeKind::Note, pos2(600.0 + k as f32 * 100.0, 480.0 + (k % 2) as f32 * 120.0), [0, 0, 0, 255]);
            n.rect[2] = 90.0;
            n.rect[3] = 90.0;
            n.fill = Some([paper[0], paper[1], paper[2], 255]);
            n.text = if k == 2 { String::new() } else { "Revisar reglas".into() };
            n.text_size = 13.0;
            doc.items.push(Item::Node(n));
            if k == 2 {
                let points = (0..40).map(|i| crate::model::StrokePoint { x: 770.0 + i as f32 * 1.5, y: 610.0 + (i as f32 * 0.6).sin() * 12.0, w: 2.5 }).collect();
                let mut st = crate::model::Stroke { points, color: [200, 30, 30, 255], highlighter: false, cache: Default::default(), parent: None };
                nodes::attach_stroke(&doc.items, &mut st);
                doc.items.push(Item::Stroke(st));
            }
        }
        let mut zona = Node::new(99, NodeKind::Zone, pos2(0.0, 0.0), [255, 149, 0, 255]);
        zona.rect = [90.0, 440.0, 500.0, 190.0];
        zona.text = "DMZ".into();
        doc.items.push(Item::Node(zona));
        std::fs::write(path, render(&doc).unwrap()).unwrap();
    }

    /// Sobre un PDF importado, las figuras van en la capa de anotaciones.
    #[test]
    fn nodes_go_into_the_overlay_of_a_pdf_backed_project() {
        use crate::model::{PdfSource, A4_W};
        use std::sync::Arc;
        let base = render(&diagram(Layout::A4 { pages: 1, landscape: false })).unwrap();
        let mut doc = Doc { layout: Layout::Pdf { pages: 1 }, pdf: Some(Arc::new(PdfSource { sizes: vec![[A4_W, A4_H]], data: Arc::new(base) })), ..Default::default() };
        let mut n = Node::new(1, NodeKind::Note, pos2(200.0, 200.0), [0, 0, 0, 255]);
        n.text = "revisar".into();
        doc.items.push(Item::Node(n));
        let out = render(&doc).unwrap();
        let parsed = lopdf::Document::load_mem(&out).unwrap();
        let page = parsed.get_pages()[&1];
        let c = String::from_utf8_lossy(&parsed.get_page_content(page)).into_owned();
        assert!(c.contains("(revisar) Tj") && c.contains("(DMZ) Tj"), "original + nota");
        let (res, _) = parsed.get_page_resources(page).unwrap();
        assert!(parsed.get_dict_in_dict(res.unwrap(), b"ExtGState").unwrap().has(b"PzGS255"));
    }
}

#[cfg(test)]
mod edge_tests {
    use super::*;
    use crate::edges::{Cap, End, Route};
    use crate::model::{Layout, A4_H, PAGE_GAP};
    use crate::nodes::{NodeKind, Side};

    /// Zona DMZ con dos cajas dentro unidas por un conector con etiqueta.
    fn diagram() -> Doc {
        let mut doc = Doc { layout: Layout::A4 { pages: 2, landscape: false }, ..Default::default() };
        // El conector va el PRIMERO en la lista y la zona la ÚLTIMA: el orden
        // de dibujo no depende de eso.
        let mut e = Edge::new(10, End::Node { node: 1, side: Some(Side::Right) }, End::Node { node: 2, side: None }, [10, 132, 255, 255]);
        e.label = "HTTPS 443".into();
        e.dashed = true;
        doc.items.push(Item::Edge(e));
        for (id, x, text) in [(1, 150.0, "Cliente"), (2, 500.0, "Servidor")] {
            let mut n = Node::new(id, NodeKind::Rect, pos2(x, 300.0), [28, 28, 30, 255]);
            n.text = text.into();
            doc.items.push(Item::Node(n));
        }
        let mut zona = Node::new(3, NodeKind::Zone, pos2(330.0, 300.0), [255, 149, 0, 255]);
        zona.rect = [40.0, 200.0, 620.0, 220.0];
        zona.text = "DMZ".into();
        doc.items.push(Item::Node(zona));
        doc.next_id = 10;
        doc
    }

    #[test]
    fn edges_are_exported_as_vectors_between_zones_and_nodes() {
        let doc = diagram();
        let pdf = render(&doc).unwrap();
        let s = String::from_utf8_lossy(&pdf);
        let parsed = lopdf::Document::load_mem(&pdf).expect("PDF válido");
        assert_eq!(parsed.get_pages().len(), 2);
        // Un conector, con su etiqueta; solo en la página donde está.
        assert_eq!(s.matches("q 1 j 0 J").count(), 1);
        assert_eq!(s.matches("(HTTPS 443) Tj").count(), 1);
        // Orden: zona → conector → figuras.
        let at = |needle: &str| s.find(needle).unwrap_or_else(|| panic!("falta {needle}"));
        assert!(at("(DMZ) Tj") < at("q 1 j 0 J"));
        assert!(at("(HTTPS 443) Tj") < at("(Cliente) Tj") && at("(HTTPS 443) Tj") < at("(Servidor) Tj"));
        // El conector: color propio, a rayas, de borde a borde de las cajas.
        let edge = &s[at("q 1 j 0 J")..at("(HTTPS 443) Tj")];
        assert!(edge.contains("0.039 0.518 1.000 RG"), "color de la línea");
        assert!(edge.contains("] 0 d\n") && edge.contains("[] 0 d"), "a rayas, y luego se quitan");
        assert!(edge.contains("230 300 m") && edge.contains("420 300 l"), "sale del borde derecho de una caja y llega al izquierdo de la otra:\n{edge}");
        // La pastilla de la etiqueta, del color del papel, va después de la línea.
        let paper = doc.background.paper.color();
        let fill = format!("{:.3} {:.3} {:.3} rg", paper.r() as f32 / 255.0, paper.g() as f32 / 255.0, paper.b() as f32 / 255.0);
        assert!(edge.rfind(&fill).unwrap() > edge.find("S\n").unwrap());
    }

    #[test]
    fn every_route_and_cap_exports_and_free_edges_size_the_infinite_page() {
        let mut doc = Doc::default();
        let mut y = 100.0;
        for route in Route::ALL {
            for cap in Cap::ALL {
                let mut e = Edge::new(doc.new_id(), End::free(pos2(100.0, y)), End::free(pos2(400.0, y + 60.0)), [200, 30, 30, 128]);
                e.route = route;
                e.start_cap = cap;
                e.end_cap = cap;
                doc.items.push(Item::Edge(e));
                y += 100.0;
            }
        }
        let pdf = render(&doc).unwrap();
        let s = String::from_utf8_lossy(&pdf);
        assert_eq!(lopdf::Document::load_mem(&pdf).expect("PDF válido").get_pages().len(), 1);
        assert_eq!(s.matches("q 1 j 0 J").count(), 15);
        // Línea translúcida: su opacidad está declarada en los recursos.
        assert!(s.contains("/PzGS128 gs") && s.contains("/PzGS128 <<"));
        // La página del lienzo infinito envuelve los conectores.
        let b = doc.content_bounds().unwrap();
        assert!(b.contains(pos2(100.0, 100.0)) && b.contains(pos2(400.0, 1560.0)));
    }

    #[test]
    fn an_edge_on_the_second_page_is_drawn_only_there() {
        let mut doc = Doc { layout: Layout::A4 { pages: 2, landscape: false }, ..Default::default() };
        let y = A4_H + PAGE_GAP + 300.0;
        let mut e = Edge::new(1, End::free(pos2(100.0, y)), End::free(pos2(400.0, y)), [0, 0, 0, 255]);
        e.label = "VPN IPsec".into();
        doc.items.push(Item::Edge(e));
        let pdf = render(&doc).unwrap();
        let parsed = lopdf::Document::load_mem(&pdf).expect("PDF válido");
        let pages: Vec<_> = parsed.get_pages().into_values().collect();
        let content = |k: usize| String::from_utf8_lossy(&parsed.get_page_content(pages[k])).into_owned();
        assert!(!content(0).contains("VPN IPsec"));
        assert!(content(1).contains("(VPN IPsec) Tj"));
    }

    /// Un diagrama de red de muestra con conectores de todo tipo, para verlo
    /// con los ojos:
    /// `CONECTORES_MUESTRA=ruta.pdf cargo test -p pizarra conectores_muestra -- --ignored`
    #[test]
    #[ignore]
    fn conectores_muestra() {
        use crate::icons::IconKind;
        let Ok(path) = std::env::var("CONECTORES_MUESTRA") else { return };
        let mut doc = Doc { layout: Layout::A4 { pages: 1, landscape: true }, ..Default::default() };
        let ink = [28, 28, 30, 255];
        let mut node = |id: u64, kind: NodeKind, x: f32, y: f32, text: &str| {
            let mut n = Node::new(id, kind, pos2(x, y), ink);
            n.text = text.into();
            doc.items.push(Item::Node(n));
        };
        node(1, NodeKind::Cloud, 140.0, 160.0, "Internet");
        node(2, NodeKind::Icon(IconKind::Firewall), 400.0, 160.0, "Cortafuegos");
        node(3, NodeKind::Icon(IconKind::Server), 640.0, 160.0, "Servidor web");
        node(4, NodeKind::Cylinder, 900.0, 330.0, "BD");
        node(5, NodeKind::Rect, 400.0, 480.0, "Puesto de trabajo");
        node(6, NodeKind::Diamond, 140.0, 480.0, "¿VPN?");
        node(7, NodeKind::Ellipse, 640.0, 620.0, "Auditor");
        node(8, NodeKind::Document, 900.0, 620.0, "Registro");
        let mut zona = Node::new(20, NodeKind::Zone, pos2(0.0, 0.0), [255, 149, 0, 255]);
        zona.rect = [540.0, 60.0, 460.0, 360.0];
        zona.text = "DMZ".into();
        doc.items.push(Item::Node(zona));
        let auto = |node: u64| End::Node { node, side: None };
        let side = |node: u64, s: Side| End::Node { node, side: Some(s) };
        let mut edge = |id: u64, from: End, to: End, label: &str, tweak: &dyn Fn(&mut Edge)| {
            let mut e = Edge::new(id, from, to, [10, 132, 255, 255]);
            e.label = label.into();
            tweak(&mut e);
            doc.items.push(Item::Edge(e));
        };
        edge(30, auto(1), auto(2), "HTTPS 443", &|_| {});
        edge(31, auto(2), auto(3), "", &|e| e.end_cap = Cap::FilledArrow);
        edge(32, side(3, Side::Right), side(4, Side::Top), "SQL 5432", &|e| e.dashed = true);
        edge(33, side(2, Side::Bottom), side(5, Side::Top), "LAN", &|e| e.start_cap = Cap::Circle);
        edge(34, auto(6), side(1, Side::Bottom), "VPN IPsec", &|e| {
            e.route = Route::Curved;
            e.stroke = [200, 30, 30, 255];
        });
        edge(35, side(5, Side::Right), side(4, Side::Bottom), "", &|e| {
            e.end_cap = Cap::Diamond;
            e.line_width = 4.0;
        });
        edge(36, side(7, Side::Center), side(4, Side::Center), "recta al centro", &|e| e.route = Route::Straight);
        edge(37, side(5, Side::Left), side(6, Side::Left), "rodeo", &|_| {});
        edge(38, side(7, Side::Right), side(8, Side::Bottom), "", &|e| e.start_cap = Cap::Arrow);
        edge(39, End::free(pos2(60.0, 700.0)), End::free(pos2(300.0, 640.0)), "suelto", &|e| e.bend = Some(30.0));
        std::fs::write(path, render(&doc).unwrap()).unwrap();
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
        Item::Stroke(Stroke { points, color, highlighter: color[3] < 255, cache: Default::default(), parent: None })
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
            doc.items.push(Item::Stroke(Stroke { points: hl, color: [255, 214, 10, 90], highlighter: true, cache: Default::default(), parent: None }));
            let text = format!("Anotado · página {}", i + 1);
            doc.items.push(Item::Text(TextBox { pos: [page.min.x + 30.0, page.min.y + 30.0], text, size: 22.0, color: [220, 30, 30, 255] }));
        }
        let pages = page_rects(&doc);
        let vectorial = overlay::render(&doc, &bytes, &pages, &Packs::default());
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
        doc.items.push(Item::Stroke(Stroke { points, color: [30, 30, 36, 255], highlighter: false, cache: Default::default(), parent: None }));
        let hl = (0..30).map(|i| StrokePoint { x: 90.0 + i as f32 * 15.0, y: 150.0, w: 22.0 }).collect();
        doc.items.push(Item::Stroke(Stroke { points: hl, color: [255, 214, 10, 90], highlighter: true, cache: Default::default(), parent: None }));
        doc.items.push(Item::Text(TextBox { pos: [90.0, 120.0], text: "Apuntes de Pizarra — ¿se lee bien?".into(), size: 30.0, color: [10, 90, 200, 255] }));
        doc.items.push(Item::Text(TextBox { pos: [90.0, 1300.0], text: "Página 2: añoranza, pingüino".into(), size: 24.0, color: [20, 20, 20, 255] }));
        std::fs::write(path, render(&doc).unwrap()).unwrap();
    }
}

#[cfg(test)]
mod pack_tests {
    //! Iconos importados en el PDF. Los oficiales no pueden estar en el
    //! repositorio: aquí se fabrican tres de mentira en una carpeta temporal.

    use super::*;
    use crate::iconpacks::IconPacks;
    use crate::model::{Layout, PdfSource, A4_H, A4_W};
    use std::cell::RefCell;

    struct Lib {
        packs: RefCell<IconPacks>,
        /// Colores planos: se puede exportar en vectores tal cual.
        flat: String,
        /// Con degradado y esquinas transparentes: solo aproximable → imagen.
        gradient: String,
        /// Solo existe en PNG (con un trozo transparente) → imagen.
        png: String,
        _tmp: tempfile::TempDir,
    }

    fn library() -> Lib {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("origen");
        let put = |rel: &str, data: &[u8]| {
            let p = src.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, data).unwrap();
        };
        let svg = |body: &str| format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64" viewBox="0 0 64 64">{body}</svg>"#);
        put("Arch_Storage/64/Arch_Amazon-Simple-Storage-Service_64.svg", svg(r##"<rect width="64" height="64" fill="#ff9900"/><path d="M16 16 L48 16 L32 48 Z" fill="#ffffff"/>"##).as_bytes());
        put(
            "databases/10121-icon-service-Azure-Cosmos-DB.svg",
            svg(r##"<defs><linearGradient id="g"><stop offset="0" stop-color="#0078d4"/><stop offset="1" stop-color="#5ea0ef"/></linearGradient></defs><circle cx="32" cy="32" r="30" fill="url(#g)"/>"##).as_bytes(),
        );
        let mut img = image::RgbaImage::from_pixel(40, 20, image::Rgba([0, 120, 212, 255]));
        for x in 0..10 {
            img.put_pixel(x, 0, image::Rgba([0, 0, 0, 0]));
        }
        let mut png = std::io::Cursor::new(Vec::new());
        img.write_to(&mut png, image::ImageFormat::Png).unwrap();
        put("otros/Logo-Propio.png", &png.into_inner());

        let mut packs = IconPacks::new(tmp.path().join("Iconos"));
        packs.import(&src, Some("Nube")).unwrap();
        let cat = packs.scan();
        let id = |part: &str| cat.iter().find(|i| i.id.contains(part)).unwrap_or_else(|| panic!("falta {part}")).id.clone();
        Lib { flat: id("Simple-Storage"), gradient: id("Cosmos"), png: id("Logo-Propio"), packs: RefCell::new(packs), _tmp: tmp }
    }

    fn render_lib(doc: &Doc, lib: &Lib) -> Vec<u8> {
        let vector = |id: &str| lib.packs.borrow_mut().vector(id);
        let raster = |id: &str, px: u32| lib.packs.borrow_mut().raster(id, px);
        render_with(doc, &PackSource { vector: &vector, raster: &raster }).unwrap()
    }

    fn pack_node(doc: &mut Doc, pack: &str, name: &str, x: f32) {
        let id = doc.new_id();
        doc.items.push(Item::Node(Node::new_pack(id, pack, name, pos2(x, 200.0), [28, 28, 30, 255])));
    }

    /// La tabla xref apunta al principio de cada objeto.
    fn assert_valid_xref(pdf: &[u8]) {
        let s = String::from_utf8_lossy(pdf);
        assert!(s.starts_with("%PDF-1.4"));
        let xref_at: usize = s.rsplit("startxref\n").next().unwrap().lines().next().unwrap().parse().unwrap();
        assert!(pdf[xref_at..].starts_with(b"xref"));
        let table = String::from_utf8_lossy(&pdf[xref_at..]).into_owned();
        let mut n = 0;
        for (i, line) in table.lines().skip(3).take_while(|l| l.ends_with(" n ")).enumerate() {
            let off: usize = line[..10].parse().unwrap();
            assert!(pdf[off..].starts_with(format!("{} 0 obj", i + 1).as_bytes()), "objeto {}", i + 1);
            n += 1;
        }
        assert!(n >= 6, "{n} objetos");
    }

    /// Los bytes (ya descomprimidos) de la imagen `/PzPk<k>` y los de su máscara.
    fn pack_image_of(parsed: &lopdf::Document, k: usize) -> (i64, i64, Vec<u8>, Option<Vec<u8>>) {
        let page = parsed.get_pages()[&1];
        // Los recursos van dentro de la página (capa sobre un PDF importado)
        // o en un objeto aparte (PDF propio).
        let (res, ids) = parsed.get_page_resources(page).unwrap();
        let res = res.or_else(|| ids.first().and_then(|id| parsed.get_dictionary(*id).ok())).unwrap();
        let xo = parsed.get_dict_in_dict(res, b"XObject").unwrap();
        let stream = |o: &lopdf::Object| parsed.get_object(o.as_reference().unwrap()).unwrap().as_stream().unwrap().clone();
        let img = stream(xo.get(format!("PzPk{k}").as_bytes()).unwrap());
        assert_eq!(img.dict.get(b"Filter").unwrap().as_name().unwrap(), b"FlateDecode");
        let (w, h) = (img.dict.get(b"Width").unwrap().as_i64().unwrap(), img.dict.get(b"Height").unwrap().as_i64().unwrap());
        let mask = img.dict.get(b"SMask").ok().map(|m| {
            let m = stream(m);
            assert_eq!(m.dict.get(b"ColorSpace").unwrap().as_name().unwrap(), b"DeviceGray");
            m.decompressed_content().unwrap()
        });
        (w, h, img.decompressed_content().unwrap(), mask)
    }

    #[test]
    fn pack_icons_export_as_vectors_or_as_images_with_transparency() {
        let lib = library();
        // La premisa del test: uno es exacto en vectores y el otro no.
        assert!(!lib.packs.borrow_mut().vector(&lib.flat).unwrap().approximate);
        assert!(lib.packs.borrow_mut().vector(&lib.gradient).unwrap().approximate);
        assert!(lib.packs.borrow_mut().vector(&lib.png).is_none());

        let mut doc = Doc { layout: Layout::A4 { pages: 1, landscape: false }, ..Default::default() };
        pack_node(&mut doc, &lib.flat, "S3", 120.0);
        pack_node(&mut doc, &lib.gradient, "Cosmos DB", 300.0);
        pack_node(&mut doc, &lib.png, "Logo propio", 480.0);
        pack_node(&mut doc, &lib.gradient, "Otra Cosmos", 660.0); // el mismo icono, dos veces
        let pdf = render_lib(&doc, &lib);
        assert_valid_xref(&pdf);

        let parsed = lopdf::Document::load_mem(&pdf).unwrap();
        let c = String::from_utf8_lossy(&parsed.get_page_content(parsed.get_pages()[&1])).into_owned();
        // El de colores planos, en vectores: su naranja y su triángulo blanco.
        assert!(c.contains("1.000 0.600 0.000 rg") && c.contains("1.000 1.000 1.000 rg"), "{c}");
        // Los otros dos, como imagen; el repetido reutiliza la misma.
        assert_eq!(c.matches("/PzPk0 Do").count(), 2);
        assert_eq!(c.matches("/PzPk1 Do").count(), 1);
        assert!(!c.contains("/PzPk2"));
        for label in ["(S3) Tj", "(Cosmos DB) Tj", "(Logo propio) Tj"] {
            assert!(c.contains(label), "{label}");
        }
        // Nada del recuadro «?»: todos existen.
        assert!(!c.contains("0.557 0.573 0.612 RG"));

        // Degradado → 512 × 512, con máscara: esquinas invisibles, centro opaco.
        let (w, h, rgb, mask) = pack_image_of(&parsed, 0);
        assert_eq!((w, h, rgb.len()), (512, 512, 512 * 512 * 3));
        let mask = mask.expect("un círculo tiene esquinas transparentes");
        assert_eq!((mask.len(), mask[0], mask[256 * 512 + 256]), (512 * 512, 0, 255));
        // Colores sin multiplicar por la transparencia: el centro es azul.
        let mid = &rgb[(256 * 512 + 256) * 3..][..3];
        assert!(mid[2] > 180 && mid[0] < 120, "{mid:?}");
        // PNG apaisado: conserva su proporción (2:1) y se dibuja sin deformar.
        let (w, h, _, mask) = pack_image_of(&parsed, 1);
        assert_eq!(w, 2 * h);
        assert!(mask.is_some());
        let do_line = c.lines().find(|l| l.contains("/PzPk1 Do")).unwrap();
        let nums: Vec<f32> = do_line.split_whitespace().filter_map(|t| t.parse().ok()).collect();
        assert!((nums[0] - 72.0).abs() < 0.01 && (nums[3] + 36.0).abs() < 0.01, "72 de ancho por 36 de alto: {do_line}");

        // La prueba de fuego: el motor de PDF de macOS lo abre y lo pinta
        // como debe (a 96 ppp un píxel es una unidad del mundo).
        #[cfg(target_os = "macos")]
        {
            let (w, _, rgba) = crate::pdf_doc::rasterize_page(&pdf, 0, 96.0).unwrap();
            let at = |x: u32, y: u32| {
                let i = ((y * w + x) * 4) as usize;
                [rgba[i], rgba[i + 1], rgba[i + 2]]
            };
            let near = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(p, q)| p.abs_diff(q) <= 12);
            let paper = at(40, 40);
            assert!(near(at(90, 170), [255, 153, 0]), "S3 en vectores, naranja: {:?}", at(90, 170));
            assert!(near(at(120, 190), [255, 255, 255]), "su triángulo blanco: {:?}", at(120, 190));
            let blue = at(300, 200);
            assert!(blue[2] > 180 && blue[0] < 120, "centro del círculo (imagen): {blue:?}");
            assert!(near(at(267, 167), paper), "esquina transparente: se ve el papel, no un cuadro negro: {:?}", at(267, 167));
            assert!(near(at(480, 200), [0, 120, 212]), "el PNG: {:?}", at(480, 200));
            assert!(near(at(480, 175), paper), "el PNG no se estira a lo alto: {:?}", at(480, 175));
        }
    }

    #[test]
    fn missing_pack_icons_become_a_placeholder_and_keep_their_label() {
        let lib = library();
        let mut doc = Doc { layout: Layout::Infinite, ..Default::default() };
        pack_node(&mut doc, "AWS/paquete-borrado/Arch_Amazon-EKS_64.svg", "Amazon Elastic Kubernetes Service", 100.0);
        // Un proyecto estropeado a mano: icono importado sin identificador.
        let mut roto = Node::new(doc.new_id(), NodeKind::PackIcon, pos2(400.0, 200.0), [0, 0, 0, 255]);
        roto.text = "Sin icono".into();
        roto.rect = [380.0, 180.0, 0.0, 0.0]; // y, de paso, sin tamaño
        doc.items.push(Item::Node(roto));
        let pdf = render_lib(&doc, &lib);
        assert_valid_xref(&pdf);
        let s = String::from_utf8_lossy(&pdf);
        // El recuadro gris a rayas, dos veces, y ninguna imagen.
        assert_eq!(s.matches("0.557 0.573 0.612 RG").count(), 4, "recuadro e interrogación de cada uno");
        assert!(!s.contains("/PzPk") && !s.contains("NaN") && !s.contains("inf"));
        // La etiqueta sigue ahí, partida en renglones bajo el icono.
        assert!(s.contains("(Amazon Elastic Kubernetes) Tj") && s.contains("(Service) Tj"), "{s}");
        assert!(s.contains("(Sin icono) Tj"));
        // Sin ningún paquete instalado (otro equipo) tampoco pasa nada.
        let nothing = PackSource { vector: &|_| None, raster: &|_, _| None };
        assert_valid_xref(&render_with(&doc, &nothing).unwrap());
    }

    #[test]
    fn pack_icons_also_go_into_the_overlay_of_a_pdf_backed_project() {
        let lib = library();
        let base = render(&Doc { layout: Layout::A4 { pages: 1, landscape: false }, items: vec![Item::Text(crate::model::TextBox { pos: [80.0, 80.0], text: "ORIGINAL".into(), size: 30.0, color: [0, 0, 0, 255] })], ..Default::default() }).unwrap();
        let mut doc = Doc { layout: Layout::Pdf { pages: 1 }, pdf: Some(Arc::new(PdfSource { sizes: vec![[A4_W, A4_H]], data: Arc::new(base) })), ..Default::default() };
        pack_node(&mut doc, &lib.flat, "S3", 120.0);
        pack_node(&mut doc, &lib.gradient, "Cosmos DB", 300.0);
        pack_node(&mut doc, "Nube/no-existe.svg", "Perdido", 480.0);
        let out = render_lib(&doc, &lib);
        let parsed = lopdf::Document::load_mem(&out).unwrap();
        let page = parsed.get_pages()[&1];
        let c = String::from_utf8_lossy(&parsed.get_page_content(page)).into_owned();
        assert!(c.contains("ORIGINAL") && c.contains("1.000 0.600 0.000 rg") && c.contains("/PzPk0 Do") && c.contains("(Perdido) Tj"));
        let (w, h, rgb, mask) = pack_image_of(&parsed, 0);
        assert_eq!((w, h, rgb.len(), mask.map(|m| m.len())), (512, 512, 512 * 512 * 3, Some(512 * 512)));
        let (res, _) = parsed.get_page_resources(page).unwrap();
        assert!(parsed.get_dict_in_dict(res.unwrap(), b"ExtGState").unwrap().has(b"PzGS255"));
    }
}
