//! El "documento" de la pizarra: trazos, textos e imágenes en coordenadas del
//! mundo (independientes del zoom). Se guarda como JSON (.pizarra).

use crate::background::Background;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Doc {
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
