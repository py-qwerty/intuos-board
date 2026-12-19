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

/// Formato del documento: lienzo infinito o páginas A4 apiladas en vertical.
#[derive(Clone, Copy, PartialEq, Debug, Default, Serialize, Deserialize)]
pub enum Layout {
    #[default]
    Infinite,
    A4 { pages: u32, landscape: bool },
}

impl Layout {
    pub fn is_pages(self) -> bool {
        matches!(self, Layout::A4 { .. })
    }
    pub fn page_size(self) -> eframe::egui::Vec2 {
        match self {
            Layout::A4 { landscape: true, .. } => eframe::egui::vec2(A4_H, A4_W),
            _ => eframe::egui::vec2(A4_W, A4_H),
        }
    }
    /// Rectángulos de las páginas en coordenadas del mundo (vacío si es infinito).
    pub fn pages(self) -> Vec<eframe::egui::Rect> {
        let Layout::A4 { pages, .. } = self else { return Vec::new() };
        let size = self.page_size();
        (0..pages.max(1))
            .map(|i| eframe::egui::Rect::from_min_size(eframe::egui::pos2(0.0, i as f32 * (size.y + PAGE_GAP)), size))
            .collect()
    }
    /// Cuántas páginas hacen falta para que quepa hasta la altura `bottom`.
    pub fn pages_for(self, bottom: f32) -> u32 {
        let h = self.page_size().y + PAGE_GAP;
        ((bottom.max(0.0) + PAGE_GAP) / h).ceil().max(1.0) as u32
    }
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
}

impl Doc {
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
                Item::Text(t) => {
                    let lines = t.text.lines().count().max(1) as f32;
                    let cols = t.text.lines().map(|l| l.chars().count()).max().unwrap_or(1).max(1) as f32;
                    Rect::from_min_size(pos2(t.pos[0], t.pos[1]), vec2(t.size * cols * 0.55, t.size * 1.3 * lines))
                }
                Item::Image(im) => Rect::from_min_size(pos2(im.pos[0], im.pos[1]), vec2(im.size[0], im.size[1])),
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
