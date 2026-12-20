//! Dibujos SVG autocontenidos. La misma lectura se usa al validar,
//! reabrir el proyecto, ampliar la textura y exportar el documento.
use eframe::egui;
use resvg::{tiny_skia, usvg};
use std::sync::OnceLock;

pub const SYSTEM: &str = r##"Recibes la foto de un boceto hecho a mano en una pizarra. Tu trabajo es ENTENDERLO y dibujarlo de nuevo como un diagrama limpio y profesional en SVG, no calcarlo. Llama a la herramienta compilar con el SVG completo en «programa».

1. Interpreta. Antes de dibujar, decide qué significa cada cosa: un monigote es un actor o usuario; un rectángulo, un sistema o componente; un cilindro, una base de datos; una nube, Internet o la nube; una flecha, una relación con su sentido; lo escrito, el nombre o la etiqueta de lo que tiene al lado. Lee la letra a mano y escríbela como texto de verdad, corrigiendo solo la ortografía evidente («Usr 1» → «User 1»). Si algo no se entiende, haz tu mejor interpretación; no inventes elementos, nombres ni relaciones que no estén (un actor sin nombre escrito se queda sin nombre).
2. Redibuja con tu propia composición. NO copies las proporciones, los tamaños ni las posiciones exactas del boceto: el boceto solo te dice qué hay y, a grandes rasgos, qué va a la izquierda o a la derecha, arriba o abajo. Coloca los elementos en una rejilla, alineados y con separaciones iguales; todos los elementos del mismo tipo, del mismo tamaño; las flechas, rectas (o en codo), de borde a borde, con la punta como polígono relleno; las etiquetas de las flechas, centradas encima de la línea y sin tocarla.
3. Usa símbolos estándar limpios: actor UML (cabeza redonda, cuerpo, brazos y piernas simétricos) con su nombre debajo; rectángulos con esquinas redondeadas (rx 10) y el nombre centrado dentro; cilindro para bases de datos; nube con arcos; documento con la esquina doblada. Trazo uniforme de 2,5 px, letra de 18 px (títulos 22), márgenes de al menos 24 px alrededor.
4. Todo el texto con <text> (nunca letras dibujadas con path), con text-anchor="middle" y la y en la línea base. Ningún texto pisa otro texto, una figura ni una línea.

Formato: raíz <svg xmlns="http://www.w3.org/2000/svg" width="W" height="H" viewBox="0 0 W H"> con el tamaño que tú elijas (lo justo para el diagrama, entre 200 y 2000 px por lado); fondo transparente; usa el color de tinta indicado para trazos y textos (y "none" o ese mismo color para rellenos). Solo g, path, rect, line, polyline, polygon, circle, ellipse y text simple. Atributos geométricos, transform, fill, stroke, stroke-width, stroke-linecap, stroke-linejoin, stroke-dasharray, opacity, font-size, font-weight y text-anchor. Colores #RRGGBB o none. Sin estilos, referencias, marcadores, scripts ni imágenes. Las figuras grises de la imagen ya existen: no las copies.
Si la herramienta devuelve errores, corrige y manda el SVG entero otra vez. Cuando sea válido, termina."##;

/// Letras que pueden usar los SVG: las mismas de la app. La 0 es la normal,
/// la 1 la de ancho fijo (`font-family="monospace"`) y las demás solo sirven
/// de respaldo para lo que no tengan las primeras (símbolos y, si egui trae
/// las letras de emojis, emojis).
const FACES: [&str; 5] = ["Ubuntu-Light", "Hack", "egui-icons", "NotoEmoji-Regular", "emoji-icon-font"];

/// Bytes de la letra `i` de `FACES` (None si esta compilación de egui no la trae).
pub fn face(i: usize) -> Option<&'static [u8]> {
    static DEFS: OnceLock<egui::FontDefinitions> = OnceLock::new();
    Some(DEFS.get_or_init(egui::FontDefinitions::default).font_data.get(*FACES.get(i)?)?.font.as_ref().as_ref())
}

/// ¿Pide la letra de ancho fijo?
fn wants_mono(font: &usvg::Font) -> bool {
    font.families().iter().any(|f| match f {
        usvg::FontFamily::Monospace => true,
        usvg::FontFamily::Named(n) => n.eq_ignore_ascii_case("monospace") || n.eq_ignore_ascii_case("hack"),
        _ => false,
    })
}

struct Fonts;
impl usvg::FontResolver for Fonts {
    fn select_font(&self, font: &usvg::Font) -> Option<usvg::FontKey> {
        Some(usvg::FontKey(wants_mono(font) as u64))
    }
    fn select_fallback(&self, c: char, _: &usvg::Font, used: &[usvg::FontKey]) -> Option<usvg::FontKey> {
        use ab_glyph::Font as _;
        (0..FACES.len()).map(|i| usvg::FontKey(i as u64)).find(|k| {
            !used.contains(k) && face(k.0 as usize).and_then(|b| ab_glyph::FontRef::try_from_slice(b).ok()).is_some_and(|f| f.glyph_id(c).0 != 0)
        })
    }
    fn load(&self, key: usvg::FontKey) -> Option<usvg::FontData> {
        static DATA: OnceLock<Vec<usvg::FontData>> = OnceLock::new();
        DATA.get_or_init(|| (0..FACES.len()).map(|i| usvg::FontData::new(face(i).unwrap_or_default().to_vec(), 0)).collect())
            .get(key.0 as usize)
            .filter(|_| face(key.0 as usize).is_some())
            .cloned()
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

/// Comprueba un SVG de la IA y devuelve su tamaño (el que haya elegido).
pub fn check(source: &str) -> Result<[u32; 2], String> {
    let tree = parse(source.as_bytes())?;
    let (w, h) = (tree.size().width(), tree.size().height());
    if w < 64.0 || h < 64.0 || w > 4096.0 || h > 4096.0 {
        return Err(format!("El lienzo mide {w} × {h}: usa entre 200 y 2000 px por lado."));
    }
    let r = tree.root().abs_bounding_box().ok_or("El SVG está vacío.")?;
    if r.left() < -1. || r.top() < -1. || r.right() > w + 1. || r.bottom() > h + 1. {
        return Err("Hay elementos fuera del lienzo. Ajusta posiciones y texto, o agranda width, height y viewBox.".into());
    }
    if !raster(&tree, 384).is_some_and(|img| img.pixels().iter().any(|c| c.a() > 0)) {
        return Err("El SVG es invisible.".into());
    }
    // Textos que se pisan.
    let mut texts = Vec::new();
    collect_texts(tree.root(), &mut texts);
    for (i, (a, ra)) in texts.iter().enumerate() {
        for (b, rb) in &texts[i + 1..] {
            if let Some(x) = ra.intersect(rb) {
                if x.width() > 2.0 && x.height() > 2.0 {
                    return Err(format!("Los textos «{a}» y «{b}» se pisan: sepáralos."));
                }
            }
        }
    }
    Ok([w.round() as u32, h.round() as u32])
}

fn collect_texts(g: &usvg::Group, out: &mut Vec<(String, tiny_skia::Rect)>) {
    for n in g.children() {
        match n {
            usvg::Node::Group(g) => collect_texts(g, out),
            usvg::Node::Text(t) => {
                let s: String = t.chunks().iter().map(|c| c.text()).collect();
                out.push((s, t.abs_bounding_box()));
            }
            _ => {}
        }
    }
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
        assert_eq!(check(SAMPLE).unwrap(), [1304, 828]);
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
            assert!(check(&svg).is_err(), "{bad}");
        }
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
