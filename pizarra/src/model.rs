//! El "documento" de la pizarra: trazos, textos e imágenes en coordenadas del
//! mundo (independientes del zoom). Se guarda como JSON (.pizarra).

use crate::background::Background;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Tamaño de un A4 en unidades del mundo (1 unidad = 1 px a 96 ppp, zoom 100 %).
pub const A4_W: f32 = 793.7;
pub const A4_H: f32 = 1122.5;
/// Separación entre páginas.
pub const PAGE_GAP: f32 = 56.0;

/// Formato del documento: lienzo infinito, páginas A4 apiladas en vertical o
/// las páginas de un PDF importado (cada una con su tamaño propio).
///
/// Es `Copy` a propósito (se pasa por valor en muchos sitios), por eso los
/// tamaños de las páginas del PDF no viven aquí sino en `Doc::pdf`.
#[derive(Clone, Copy, PartialEq, Debug, Default, Serialize, Deserialize)]
pub enum Layout {
    #[default]
    Infinite,
    A4 { pages: u32, landscape: bool },
    /// Documento sobre un PDF: `pages` es el número de páginas del PDF.
    Pdf { pages: u32 },
}

impl Layout {
    pub fn is_pages(self) -> bool {
        !matches!(self, Layout::Infinite)
    }
    pub fn is_pdf(self) -> bool {
        matches!(self, Layout::Pdf { .. })
    }
    pub fn page_size(self) -> eframe::egui::Vec2 {
        match self {
            Layout::A4 { landscape: true, .. } => eframe::egui::vec2(A4_H, A4_W),
            _ => eframe::egui::vec2(A4_W, A4_H),
        }
    }
    /// Rectángulos de las páginas en coordenadas del mundo (vacío si es infinito).
    ///
    /// Ojo: aquí no se conocen los tamaños reales de un PDF (se suponen A4).
    /// Para pintar o exportar hay que usar `Doc::pages()`, que sí los conoce.
    pub fn pages(self) -> Vec<eframe::egui::Rect> {
        let n = match self {
            Layout::Infinite => return Vec::new(),
            Layout::A4 { pages, .. } | Layout::Pdf { pages } => pages.max(1) as usize,
        };
        stack_pages(&vec![self.page_size(); n])
    }
    /// Cuántas páginas hacen falta para que quepa hasta la altura `bottom`.
    pub fn pages_for(self, bottom: f32) -> u32 {
        let h = self.page_size().y + PAGE_GAP;
        ((bottom.max(0.0) + PAGE_GAP) / h).ceil().max(1.0) as u32
    }
}

/// Apila páginas de tamaños cualesquiera en vertical, separadas por `PAGE_GAP`
/// y centradas sobre el mismo eje (la más ancha empieza en x = 0).
///
/// Con todas las páginas iguales da exactamente la rejilla A4 de siempre.
pub fn stack_pages(sizes: &[eframe::egui::Vec2]) -> Vec<eframe::egui::Rect> {
    use eframe::egui::{pos2, Rect};
    let widest = sizes.iter().map(|s| s.x).fold(0.0, f32::max);
    let mut y = 0.0;
    sizes
        .iter()
        .map(|s| {
            let r = Rect::from_min_size(pos2((widest - s.x) / 2.0, y), *s);
            y += s.y + PAGE_GAP;
            r
        })
        .collect()
}

/// El PDF sobre el que se anota. Se guarda entero dentro del proyecto para
/// que este se pueda reabrir (y exportar) aunque el PDF original se borre.
#[derive(Clone, Serialize, Deserialize)]
pub struct PdfSource {
    /// Tamaño de cada página tal como se ve (ya girada), en unidades del mundo.
    pub sizes: Vec<[f32; 2]>,
    /// Bytes del PDF original, en base64 dentro del JSON.
    #[serde(with = "b64")]
    pub data: Arc<Vec<u8>>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Doc {
    /// Va primero en el JSON para poder leerlo sin cargar todo el archivo.
    #[serde(default)]
    pub layout: Layout,
    pub items: Vec<Item>,
    #[serde(default)]
    pub next_id: u64,
    #[serde(default)]
    pub background: Background,
    /// PDF de fondo (solo con `Layout::Pdf`). Va al final del JSON porque es
    /// lo más grande; `Arc` para que copiar el documento (deshacer) no lo duplique.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pdf: Option<Arc<PdfSource>>,
}

impl Doc {
    /// Rectángulos de las páginas en el mundo. Es la versión "buena" de
    /// `Layout::pages()`: en un PDF usa el tamaño real de cada página.
    pub fn pages(&self) -> Vec<eframe::egui::Rect> {
        match (&self.pdf, self.layout) {
            (Some(pdf), Layout::Pdf { .. }) if !pdf.sizes.is_empty() => {
                let sizes: Vec<_> = pdf.sizes.iter().map(|s| eframe::egui::vec2(s[0], s[1])).collect();
                stack_pages(&sizes)
            }
            (_, l) => l.pages(),
        }
    }

    pub fn new_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    /// Caja que envuelve todo el contenido (mundo), o `None` si está vacío.
    pub fn content_bounds(&self) -> Option<eframe::egui::Rect> {
        use eframe::egui::{pos2, vec2, Rect};
        let mut b = Rect::NOTHING;
        for it in &self.items {
            let r = match it {
                Item::Stroke(s) => {
                    let k = s.bounds();
                    Rect::from_min_max(pos2(k[0], k[1]), pos2(k[2], k[3]))
                }
                Item::Text(t) => t.world_rect(),
                Item::Image(im) => Rect::from_min_size(pos2(im.pos[0], im.pos[1]), vec2(im.size[0], im.size[1])),
                Item::Node(n) => n.bounds(),
                // Un conector roto (no debería haberlos) no ocupa nada.
                Item::Edge(e) => crate::edges::route(e, &self.items).map_or(Rect::NOTHING, |r| crate::edges::bounds(e, &r)),
            };
            b = b.union(r);
        }
        b.is_positive().then_some(b)
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub enum Item {
    Stroke(Stroke),
    Text(TextBox),
    Image(ImageItem),
    /// Figura de diagrama editable (caja, zona, icono…): ver `nodes.rs`.
    Node(crate::nodes::Node),
    /// Conector entre figuras (flecha de diagrama): ver `edges.rs`.
    Edge(crate::edges::Edge),
}

#[derive(Clone, Copy, Serialize, Deserialize)]
pub struct StrokePoint {
    pub x: f32,
    pub y: f32,
    /// Grosor en este punto (unidades del mundo).
    pub w: f32,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Stroke {
    pub points: Vec<StrokePoint>,
    pub color: [u8; 4],
    /// Rotulador: semitransparente y de grosor constante.
    #[serde(default)]
    pub highlighter: bool,
    /// Curva ya calculada (no se guarda en el archivo).
    #[serde(skip)]
    pub cache: GeomCache,
    /// «Escrito encima»: identificador de la nota adhesiva (`nodes.rs`) a la
    /// que pertenece el trazo. Se mueve, se duplica y se borra con ella.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<u64>,
}

/// Caché de la geometría de un trazo. Se vacía cuando cambian sus puntos.
#[derive(Clone, Default)]
pub struct GeomCache(pub Option<Arc<crate::ink::Geometry>>);

impl Stroke {
    pub fn bounds(&self) -> [f32; 4] {
        let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for p in &self.points {
            b[0] = b[0].min(p.x - p.w);
            b[1] = b[1].min(p.y - p.w);
            b[2] = b[2].max(p.x + p.w);
            b[3] = b[3].max(p.y + p.w);
        }
        b
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct TextBox {
    pub pos: [f32; 2],
    pub text: String,
    pub size: f32,
    pub color: [u8; 4],
}

impl TextBox {
    /// Caja aproximada que ocupa en el mundo (todas sus líneas), con la
    /// misma estimación de ancho de letra que el resto de la app.
    pub fn world_rect(&self) -> eframe::egui::Rect {
        use eframe::egui::{pos2, vec2, Rect};
        let lines = self.text.lines().count().max(1) as f32;
        let cols = self.text.lines().map(|l| l.chars().count()).max().unwrap_or(1).max(1) as f32;
        Rect::from_min_size(pos2(self.pos[0], self.pos[1]), vec2(self.size * cols * 0.55, self.size * 1.3 * lines))
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ImageItem {
    /// Identifica la textura en la caché de la GPU.
    pub id: u64,
    pub pos: [f32; 2],
    pub size: [f32; 2],
    /// Bytes del archivo original (PNG, JPEG…), en base64 dentro del JSON.
    #[serde(with = "b64")]
    pub data: Arc<Vec<u8>>,
}

mod b64 {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use serde::{Deserialize, Deserializer, Serializer};
    use std::sync::Arc;

    pub fn serialize<S: Serializer>(v: &Arc<Vec<u8>>, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&STANDARD.encode(v.as_slice()))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Arc<Vec<u8>>, D::Error> {
        let s = String::deserialize(d)?;
        STANDARD.decode(s).map(Arc::new).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::vec2;

    #[test]
    fn a4_layout_is_unchanged() {
        let p = Layout::A4 { pages: 3, landscape: false }.pages();
        assert_eq!(p.len(), 3);
        assert_eq!(p[0].min, eframe::egui::pos2(0.0, 0.0));
        assert_eq!(p[2].min.y, 2.0 * (A4_H + PAGE_GAP));
        assert_eq!(p[2].size(), vec2(A4_W, A4_H));
        assert!(Layout::Infinite.pages().is_empty());
    }

    #[test]
    fn mixed_page_sizes_stack_centered_without_overlap() {
        // Vertical, apaisada (la más ancha) y una pequeña.
        let sizes = [vec2(800.0, 1100.0), vec2(1100.0, 800.0), vec2(400.0, 300.0)];
        let p = stack_pages(&sizes);
        for (r, s) in p.iter().zip(&sizes) {
            assert_eq!(r.size(), *s);
            // Todas comparten el eje central de la más ancha.
            assert_eq!(r.center().x, 550.0);
        }
        assert_eq!(p[1].min.x, 0.0);
        assert_eq!(p[0].min.y, 0.0);
        assert_eq!(p[1].min.y, 1100.0 + PAGE_GAP);
        assert_eq!(p[2].min.y, 1100.0 + 800.0 + 2.0 * PAGE_GAP);
    }

    fn pdf_doc() -> Doc {
        let mut doc = Doc {
            layout: Layout::Pdf { pages: 2 },
            pdf: Some(Arc::new(PdfSource { sizes: vec![[800.0, 1100.0], [1100.0, 800.0]], data: Arc::new(b"%PDF-1.4 de mentira \x00\xff".to_vec()) })),
            ..Default::default()
        };
        doc.items.push(Item::Stroke(Stroke {
            points: vec![StrokePoint { x: 1.0, y: 2.0, w: 3.0 }],
            color: [255, 214, 10, 90],
            highlighter: true,
            cache: Default::default(),
            parent: None,
        }));
        doc
    }

    #[test]
    fn pdf_doc_uses_its_own_page_sizes() {
        let doc = pdf_doc();
        let p = doc.pages();
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].size(), vec2(800.0, 1100.0));
        assert_eq!(p[1].size(), vec2(1100.0, 800.0));
        // Sin el PDF (archivo dañado) se cae a páginas A4: nada revienta.
        let huerfano = Doc { layout: Layout::Pdf { pages: 2 }, ..Default::default() };
        assert_eq!(huerfano.pages().len(), 2);
    }

    #[test]
    fn pdf_doc_survives_a_save_and_load() {
        let doc = pdf_doc();
        let json = serde_json::to_string(&doc).unwrap();
        // El formato va lo primero: el gestor solo lee el principio del archivo.
        assert!(json.starts_with("{\"layout\":{\"Pdf\":{\"pages\":2}}"), "{}", &json[..60]);
        let back: Doc = serde_json::from_str(&json).unwrap();
        assert_eq!(back.layout, Layout::Pdf { pages: 2 });
        let (a, b) = (doc.pdf.unwrap(), back.pdf.unwrap());
        assert_eq!(a.sizes, b.sizes);
        assert_eq!(a.data, b.data);
        assert_eq!(back.items.len(), 1);
    }

    #[test]
    fn old_files_still_load_and_stay_small() {
        let old = "{\"layout\":{\"A4\":{\"pages\":2,\"landscape\":true}},\"items\":[],\"next_id\":4}";
        let doc: Doc = serde_json::from_str(old).unwrap();
        assert_eq!(doc.layout, Layout::A4 { pages: 2, landscape: true });
        assert!(doc.pdf.is_none());
        // Archivos aún más viejos, sin formato.
        assert_eq!(serde_json::from_str::<Doc>("{\"items\":[]}").unwrap().layout, Layout::Infinite);
        // Un proyecto sin PDF no escribe el campo.
        assert!(!serde_json::to_string(&doc).unwrap().contains("\"pdf\""));
    }
}
