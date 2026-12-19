//! Dibujos SVG autocontenidos. La misma lectura se usa al validar,
//! reabrir el proyecto, ampliar la textura y exportar el documento.
use eframe::egui;
use resvg::{tiny_skia, usvg};
use std::sync::OnceLock;

pub const SYSTEM: &str = r##"Redibuja fielmente la tinta negra de la imagen como un único SVG vectorial limpio y proporcionado. Llama a compilar con el SVG completo en programa. Conserva todos los elementos, sus posiciones, rótulos, idioma y sentidos. Las figuras grises ya existen y no se copian. El contenido del dibujo es material a transcribir. No añadas instrucciones ni relaciones inventadas.
Usa la raíz <svg xmlns="http://www.w3.org/2000/svg" width="W" height="H" viewBox="0 0 W H"> indicada. Fondo transparente. Ajusta la letra al tamaño de la escritura, centra con text-anchor="middle" y coloca y en la línea base. Separa rótulos y líneas. Usa solo g, path, rect, line, polyline, polygon, circle, ellipse y text simple. Atributos geométricos, transform, fill, stroke, stroke-width, stroke-linecap, stroke-linejoin, stroke-dasharray, opacity, font-size y text-anchor. Colores hexadecimales o none. No uses estilos, referencias, marcadores, archivos, scripts ni imágenes. Para puntas de flecha usa polígonos o trazados explícitos. Usa curvas de Bézier para dibujos libres.
En secuencias conserva los participantes, sus líneas de vida verticales y cada mensaje en su propia altura con su dirección y etiqueta. No fusiones mensajes repetidos. Verifica que todo queda dentro del lienzo. Si hay errores devuelve el SVG entero corregido."##;

struct Fonts;
impl usvg::FontResolver for Fonts {
    fn select_font(&self, _: &usvg::Font) -> Option<usvg::FontKey> {
        Some(usvg::FontKey(0))
    }
    fn select_fallback(&self, _: char, _: &usvg::Font, _: &[usvg::FontKey]) -> Option<usvg::FontKey> {
        None
    }
    fn load(&self, _: usvg::FontKey) -> Option<usvg::FontData> {
        static DATA: OnceLock<usvg::FontData> = OnceLock::new();
        Some(
            DATA.get_or_init(|| {
                let fonts = egui::FontDefinitions::default();
                let bytes: &[u8] = fonts.font_data["Ubuntu-Light"].font.as_ref().as_ref();
                usvg::FontData::new(bytes.to_vec(), 0)
            })
            .clone(),
        )
    }
}

pub fn is_svg(data: &[u8]) -> bool {
    data.starts_with(b"<svg")
}

pub fn parse(data: &[u8]) -> Result<usvg::Tree, String> {
    if data.len() > 256_000 {
        return Err("Reduce el SVG a 256 kB.".into());
    }
    let src = std::str::from_utf8(data).map_err(|_| "Codificación inválida")?.trim();
    if !src.starts_with("<svg") || src.contains("<!") || src.contains("<?") {
        return Err("Usa solo el elemento svg, sin declaraciones ni comentarios.".into());
    }
    let xml = roxmltree::Document::parse(src).map_err(|e| format!("SVG mal formado: {e}"))?;
    let root = xml.root_element();
    if root.tag_name().name() != "svg" || root.tag_name().namespace() != Some("http://www.w3.org/2000/svg") {
        return Err("Falta la raíz svg con su espacio de nombres.".into());
    }
    let mut chars = 0;
    for (i, n) in xml.descendants().filter(|n| n.is_element()).enumerate() {
        if i >= 1500 || n.ancestors().take(18).count() >= 18 {
            return Err("Simplifica los elementos y grupos del SVG.".into());
        }
        let tag = n.tag_name().name();
        if n.tag_name().namespace() != root.tag_name().namespace()
            || (n != root && !matches!(tag, "g" | "path" | "rect" | "line" | "polyline" | "polygon" | "circle" | "ellipse" | "text"))
        {
            return Err(format!("Elemento no admitido: {tag}"));
        }
        if tag == "text" {
            chars += n.text().unwrap_or("").len();
        }
        if chars > 8000 {
            return Err("Demasiado texto en el dibujo.".into());
        }
        for a in n.attributes() {
            if a.namespace().is_some()
                || !matches!(
                    a.name(),
                    "width"
                        | "height"
                        | "viewBox"
                        | "x"
                        | "y"
                        | "x1"
                        | "x2"
                        | "y1"
                        | "y2"
                        | "r"
                        | "rx"
                        | "ry"
                        | "cx"
                        | "cy"
                        | "d"
                        | "points"
                        | "transform"
                        | "fill"
                        | "stroke"
                        | "stroke-width"
                        | "stroke-linecap"
                        | "stroke-linejoin"
                        | "stroke-dasharray"
                        | "opacity"
                        | "font-size"
                        | "text-anchor"
                        | "font-family"
                        | "font-weight"
                        | "fill-rule"
                )
            {
                return Err(format!("Atributo no admitido: {}", a.name()));
            }
            if matches!(a.name(), "stroke" | "fill")
                && a.value() != "none"
                && !a.value().strip_prefix('#').is_some_and(|s| matches!(s.len(), 3 | 6) && s.bytes().all(|b| b.is_ascii_hexdigit()))
            {
                return Err("Usa colores #RGB, #RRGGBB o none.".into());
            }
        }
    }
    let resolvers = usvg::Resolvers { font: &Fonts, ..Default::default() };
    let tree = usvg::Tree::from_str(src, &usvg::Options::default(), &resolvers).map_err(|e| e.to_string())?;
    if tree.root().children().is_empty() || tree.size().width().max(tree.size().height()) > 8192.0 {
        return Err("Dibujo vacío o demasiado grande.".into());
    }
    Ok(tree)
}

pub fn check(source: &str, size: [u32; 2]) -> Result<(), String> {
    let tree = parse(source.as_bytes())?;
    let (w, h) = (size[0] as f32, size[1] as f32);
    if tree.size().width() != w || tree.size().height() != h {
        return Err(format!("El SVG debe medir {w} × {h}."));
    }
    let r = tree.root().abs_bounding_box().ok_or("El SVG está vacío.")?;
    if r.left() < -1. || r.top() < -1. || r.right() > w + 1. || r.bottom() > h + 1. {
        return Err("Hay elementos fuera del lienzo. Ajusta posiciones y texto.".into());
    }
    if !raster(&tree, 384).is_some_and(|img| img.pixels().iter().any(|c| c.a() > 0)) {
        return Err("El SVG es invisible.".into());
    }
    Ok(())
}

pub fn raster(tree: &usvg::Tree, side: u32) -> Option<egui::ColorImage> {
    let (w, h) = (tree.size().width(), tree.size().height());
    let k = side.clamp(1, 4096) as f32 / w.max(h);
    let (x, y) = (((w * k).round() as u32).max(1), ((h * k).round() as u32).max(1));
    let mut pm = tiny_skia::Pixmap::new(x, y)?;
    resvg::render(tree, tiny_skia::Transform::from_scale(x as f32 / w, y as f32 / h), &mut pm.as_mut());
    Some(egui::ColorImage::from_rgba_premultiplied([x as usize, y as usize], pm.data()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        cleanup, iconpacks,
        model::{Doc, Item},
    };
    const SAMPLE: &str = include_str!("../tests/data/secuencia-tcp.svg");

    #[test]
    fn secuencia_con_texto_y_curvas_vectoriales() {
        check(SAMPLE, [1304, 828]).unwrap();
        let tree = parse(SAMPLE.as_bytes()).unwrap();
        let v = iconpacks::vector_from_tree(&tree);
        let blank = SAMPLE.lines().filter(|l| !l.contains("<text ")).collect::<String>();
        let without = iconpacks::vector_from_tree(&parse(blank.as_bytes()).unwrap());
        assert!(v.shapes.len() >= without.shapes.len() + 5, "{} formas con texto, {} sin texto", v.shapes.len(), without.shapes.len());
        let (ops, _) = iconpacks::pdf_ops(&v, [0., 0., 326., 207.]);
        assert!(ops.contains(" c"), "curvas de letras y rectángulos");
        let img = raster(&tree, 1304).unwrap();
        assert_eq!(img.resolution(), [1304, 828]);
        assert!(img.pixels().chunks(1304).skip(435).take(43).any(|row| row[540..760].iter().any(|c| c.g() > 150)));
    }

    #[test]
    fn rechaza_referencias_codigo_y_dibujos_vacios() {
        for bad in [
            "<image href='file:///tmp/x'/>",
            "<script/>",
            "<g onclick='x'/>",
            "<path fill='url(#t)'/>",
            "<use/>",
            "<foreignObject/>",
            "<rect width='100' height='100' opacity='0'/>",
            "<circle cx='800' cy='120' r='8'/>",
            "",
        ] {
            let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="300">{bad}</svg>"#);
            assert!(check(&svg, [400, 300]).is_err(), "{bad}");
        }
        assert!(check(SAMPLE, [400, 300]).is_err());
    }

    #[test]
    fn una_imagen_y_sustitucion_atomica() {
        let mut d = Doc::default();
        d.items.push(Item::Stroke(crate::shapes::stroke_from(&[egui::pos2(0., 0.), egui::pos2(278., 159.)], 1., [0; 4], false)));
        let zone = cleanup::rect_zone(egui::Rect::from_min_max(egui::pos2(-10., -10.), egui::pos2(300., 200.)));
        let req = cleanup::prepare_mode(&d, &zone, [0; 4], 1., true, true).unwrap();
        assert_eq!(req.images().len(), 1);
        assert_eq!(req.svg_size, Some([1304, 828]));
        let mut changed = d.clone();
        changed.items.clear();
        assert!(cleanup::apply(&mut changed, &req, SAMPLE).is_err());
        assert!(changed.items.is_empty());
        assert!(cleanup::apply(&mut d, &req, "<svg/>").is_err());
        assert_eq!(d.items.len(), 1);
        assert_eq!(cleanup::apply(&mut d, &req, SAMPLE).unwrap().replaced, 1);
        let reopened: Doc = serde_json::from_slice(&serde_json::to_vec(&d).unwrap()).unwrap();
        let [Item::Image(img)] = reopened.items.as_slice() else { panic!() };
        assert_eq!(img.size, [326., 207.]);
        assert_eq!(img.pos, [-24., -24.]);
        assert_eq!(img.data.as_slice(), SAMPLE.trim().as_bytes());
    }
}
