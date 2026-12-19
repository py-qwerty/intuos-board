//! Fondos del lienzo infinito: color del papel + patrón que se adapta al zoom.

use eframe::egui::{Color32, Painter, Pos2, Rect, Stroke, Vec2, pos2};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Pattern {
    Plain,
    #[default]
    Dots,
    Grid,
    Lines,
}

impl Pattern {
    pub const ALL: [Pattern; 4] = [Pattern::Plain, Pattern::Dots, Pattern::Grid, Pattern::Lines];
    pub fn name(self) -> &'static str {
        match self {
            Pattern::Plain => "Liso",
            Pattern::Dots => "Puntos",
            Pattern::Grid => "Cuadrícula",
            Pattern::Lines => "Pautado",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Paper {
    #[default]
    Cream,
    White,
    Mist,
    Night,
    Slate,
}

impl Paper {
    pub const ALL: [Paper; 5] = [Paper::Cream, Paper::White, Paper::Mist, Paper::Night, Paper::Slate];
    pub fn name(self) -> &'static str {
        match self {
            Paper::Cream => "Papel",
            Paper::White => "Blanco",
            Paper::Mist => "Niebla",
            Paper::Night => "Noche",
            Paper::Slate => "Pizarra",
        }
    }
    pub fn color(self) -> Color32 {
        match self {
            Paper::Cream => Color32::from_rgb(250, 248, 243),
            Paper::White => Color32::from_rgb(255, 255, 255),
            Paper::Mist => Color32::from_rgb(236, 240, 245),
            Paper::Night => Color32::from_rgb(24, 26, 31),
            Paper::Slate => Color32::from_rgb(33, 47, 41),
        }
    }
    pub fn is_dark(self) -> bool {
        matches!(self, Paper::Night | Paper::Slate)
    }
    /// Color base de las líneas/puntos del patrón (se le aplica transparencia).
    pub fn pattern_ink(self) -> Color32 {
        self.ink()
    }
    fn ink(self) -> Color32 {
        match self {
            Paper::Cream => Color32::from_rgb(150, 140, 120),
            Paper::White => Color32::from_rgb(140, 150, 165),
            Paper::Mist => Color32::from_rgb(120, 135, 160),
            Paper::Night => Color32::from_rgb(200, 210, 230),
            Paper::Slate => Color32::from_rgb(200, 230, 210),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Background {
    pub pattern: Pattern,
    pub paper: Paper,
}

fn with_alpha(c: Color32, a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (a.clamp(0.0, 1.0) * 255.0) as u8)
}

/// Separación del patrón en el mundo, elegida para que en pantalla quede
/// entre `min_px` y `2 * min_px`. Devuelve (paso_mundo, mezcla 0..1).
fn adaptive_step(base: f32, zoom: f32, min_px: f32) -> (f32, f32) {
    let k = (min_px / (base * zoom)).log2().ceil();
    let step = base * 2f32.powf(k);
    let px = step * zoom;
    (step, ((px - min_px) / min_px).clamp(0.0, 1.0))
}

/// Pinta el fondo. `origin + offset` es dónde cae el (0,0) del mundo en pantalla.
pub fn paint(painter: &Painter, rect: Rect, origin: Pos2, offset: Vec2, zoom: f32, bg: Background) {
    painter.rect_filled(rect, 0.0, bg.paper.color());
    let ink = bg.paper.ink();
    let dark = bg.paper.is_dark();
    let strength = if dark { 0.16 } else { 0.28 };

    let to_world = |s: Pos2| ((s - origin - offset) / zoom).to_pos2();
    let to_screen = |w: f32, horizontal: bool| {
        if horizontal { origin.y + offset.y + w * zoom } else { origin.x + offset.x + w * zoom }
    };
    let wmin = to_world(rect.min);
    let wmax = to_world(rect.max);

    match bg.pattern {
        Pattern::Plain => {}
        Pattern::Grid => {
            let (step, fade) = adaptive_step(24.0, zoom, 16.0);
            let minor = Stroke::new(1.0, with_alpha(ink, strength * (0.35 + 0.4 * fade)));
            let major = Stroke::new(1.0, with_alpha(ink, strength * 1.6));
            let mut i = (wmin.x / step).floor() as i64;
            while (i as f32) * step <= wmax.x {
                let x = to_screen(i as f32 * step, false).round() + 0.5;
                let s = if i.rem_euclid(4) == 0 { major } else { minor };
                painter.line_segment([pos2(x, rect.min.y), pos2(x, rect.max.y)], s);
                i += 1;
            }
            let mut j = (wmin.y / step).floor() as i64;
            while (j as f32) * step <= wmax.y {
                let y = to_screen(j as f32 * step, true).round() + 0.5;
                let s = if j.rem_euclid(4) == 0 { major } else { minor };
                painter.line_segment([pos2(rect.min.x, y), pos2(rect.max.x, y)], s);
                j += 1;
            }
        }
        Pattern::Dots => {
            let (step, fade) = adaptive_step(24.0, zoom, 18.0);
            let c_minor = with_alpha(ink, strength * 1.6 * (0.45 + 0.55 * fade));
            let c_major = with_alpha(ink, strength * 2.4);
            let mut j = (wmin.y / step).floor() as i64;
            while (j as f32) * step <= wmax.y {
                let y = to_screen(j as f32 * step, true);
                let mut i = (wmin.x / step).floor() as i64;
                while (i as f32) * step <= wmax.x {
                    let x = to_screen(i as f32 * step, false);
                    let major = i.rem_euclid(4) == 0 && j.rem_euclid(4) == 0;
                    painter.circle_filled(pos2(x, y), if major { 1.6 } else { 1.1 }, if major { c_major } else { c_minor });
                    i += 1;
                }
                j += 1;
            }
        }
        Pattern::Lines => {
            let (step, fade) = adaptive_step(32.0, zoom, 20.0);
            let s = Stroke::new(1.0, with_alpha(ink, strength * (0.7 + 0.6 * fade)));
            let mut j = (wmin.y / step).floor() as i64;
            while (j as f32) * step <= wmax.y {
                let y = to_screen(j as f32 * step, true).round() + 0.5;
                painter.line_segment([pos2(rect.min.x, y), pos2(rect.max.x, y)], s);
                j += 1;
            }
        }
    }
}

/// Miniatura del fondo para el selector.
pub fn paint_preview(painter: &Painter, rect: Rect, bg: Background) {
    let clipped = painter.with_clip_rect(rect);
    paint(&clipped, rect, rect.min, Vec2::ZERO, 0.6, bg);
}
