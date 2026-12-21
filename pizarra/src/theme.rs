//! Estilo "cristal": paneles flotantes translúcidos, botones redondos e iconos
//! dibujados a mano (sin fuentes de iconos externas).

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Frame, Margin, Painter, Pos2, Rect, Response, Sense,
    Shadow, Shape, Stroke, Vec2, pos2, vec2,
};

pub const ACCENT: Color32 = Color32::from_rgb(10, 132, 255);

/// Hueco a la izquierda del primer panel de arriba. En macOS el lienzo llega
/// hasta el borde superior de la ventana y ahí están los tres botones de
/// cerrar/minimizar/ampliar ("semáforos"): hay que dejarles sitio. En Windows
/// la barra de título es la normal del sistema y no hay nada que esquivar.
pub const TITLE_INSET: f32 = if cfg!(target_os = "macos") { 84.0 } else { 14.0 };

/// Adapta al sistema un texto que nombra teclas con los símbolos del Mac
/// (⌘ ⇧ ⌥). En macOS lo deja igual; en Windows escribe «Ctrl», «Mayús» y
/// «Alt». Los atajos en sí no cambian de código: egui llama `command` a ⌘ en
/// Mac y a Ctrl en Windows, y la app siempre pregunta por `command`.
pub fn keys(text: &str) -> String {
    keys_for(text, cfg!(target_os = "macos"))
}

/// Como [`keys`], diciendo el sistema a mano (así se prueba en cualquiera).
fn keys_for(text: &str, mac: bool) -> String {
    if mac {
        return text.to_owned();
    }
    // Primero la pareja, para que «⇧⌘Z» quede «Ctrl+Mayús+Z» y no «MayúsCtrl+Z».
    text.replace("⇧⌘", "Ctrl+Mayús+").replace('⌘', "Ctrl+").replace('⇧', "Mayús").replace('⌥', "Alt")
}

#[derive(Clone, Copy)]
pub struct Glass {
    pub dark: bool,
}

impl Glass {
    pub fn frame(self) -> Frame {
        let (fill, border) = if self.dark {
            (Color32::from_rgba_unmultiplied(40, 43, 51, 244), Color32::from_rgba_unmultiplied(255, 255, 255, 28))
        } else {
            (Color32::from_rgba_unmultiplied(252, 252, 253, 244), Color32::from_rgba_unmultiplied(0, 0, 0, 20))
        };
        Frame::new()
            .fill(fill)
            .stroke(Stroke::new(1.0, border))
            .corner_radius(CornerRadius::same(16))
            .inner_margin(Margin::symmetric(8, 6))
            .shadow(Shadow {
                offset: [0, 10],
                blur: 32,
                spread: 0,
                color: Color32::from_black_alpha(if self.dark { 90 } else { 34 }),
            })
    }

    pub fn fg(self) -> Color32 {
        if self.dark { Color32::from_rgb(232, 234, 240) } else { Color32::from_rgb(40, 42, 48) }
    }
    pub fn dim(self) -> Color32 {
        if self.dark { Color32::from_rgb(150, 155, 168) } else { Color32::from_rgb(120, 124, 134) }
    }
    fn hover(self) -> Color32 {
        if self.dark { Color32::from_white_alpha(22) } else { Color32::from_black_alpha(14) }
    }

    /// Botón redondo con icono. `selected` lo pinta con el color de acento.
    pub fn icon_button(self, ui: &mut egui::Ui, selected: bool, tip: &str, icon: Icon) -> Response {
        let (rect, resp) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::click());
        let p = ui.painter();
        let fg = if selected {
            p.rect_filled(rect.shrink(1.0), 10.0, ACCENT);
            Color32::WHITE
        } else {
            if resp.hovered() {
                p.rect_filled(rect.shrink(1.0), 10.0, self.hover());
            }
            self.fg()
        };
        icon.paint(p, rect.shrink(8.0), fg);
        resp.on_hover_text(tip)
    }

    pub fn text_button(self, ui: &mut egui::Ui, text: &str) -> Response {
        let font = FontId::proportional(13.0);
        let w = ui.painter().layout_no_wrap(text.to_owned(), font.clone(), self.fg()).size().x + 18.0;
        let (rect, resp) = ui.allocate_exact_size(vec2(w, 30.0), Sense::click());
        if resp.hovered() {
            ui.painter().rect_filled(rect, 8.0, self.hover());
        }
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, text, font, self.fg());
        resp
    }

    pub fn separator(self, ui: &mut egui::Ui) {
        let (rect, _) = ui.allocate_exact_size(vec2(9.0, 22.0), Sense::hover());
        let c = if self.dark { Color32::from_white_alpha(30) } else { Color32::from_black_alpha(22) };
        ui.painter().line_segment([rect.center_top(), rect.center_bottom()], Stroke::new(1.0, c));
    }
}

#[derive(Clone, Copy)]
pub enum Icon {
    Pen,
    Highlighter,
    Eraser,
    Text,
    Select,
    Shapes,
    /// Figuras de diagrama (panel «Figuras»).
    Nodes,
    /// Herramienta «Conector».
    Connector,
    /// «Pasar a limpio con IA»: chispas.
    Magic,
    Undo,
    Redo,
    Image,
    Background,
    Menu,
    /// Ajustes: rueda dentada.
    Settings,
    Plus,
    Minus,
    Fit,
    Folder,
    /// Chat con Claude: bocadillo con tres puntos.
    Chat,
}

impl Icon {
    pub fn paint(self, p: &Painter, r: Rect, c: Color32) {
        let s = Stroke::new(1.7, c);
        let at = |x: f32, y: f32| pos2(r.min.x + x * r.width(), r.min.y + y * r.height());
        match self {
            Icon::Pen => {
                p.line_segment([at(0.25, 0.75), at(0.85, 0.15)], Stroke::new(2.6, c));
                p.add(Shape::convex_polygon(vec![at(0.08, 0.92), at(0.2, 0.65), at(0.35, 0.8)], c, Stroke::NONE));
            }
            Icon::Highlighter => {
                let soft = Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), 150);
                p.line_segment([at(0.2, 0.8), at(0.8, 0.2)], Stroke::new(6.0, soft));
                p.line_segment([at(0.05, 0.98), at(0.6, 0.98)], Stroke::new(2.0, c));
            }
            Icon::Eraser => {
                let pts = vec![at(0.1, 0.62), at(0.5, 0.2), at(0.9, 0.55), at(0.55, 0.92), at(0.38, 0.92)];
                p.add(Shape::closed_line(pts, s));
                p.line_segment([at(0.28, 0.44), at(0.7, 0.78)], s);
                p.line_segment([at(0.38, 0.92), at(0.95, 0.92)], s);
            }
            Icon::Text => {
                p.text(r.center(), Align2::CENTER_CENTER, "T", FontId::proportional(r.height() * 1.15), c);
            }
            Icon::Select => {
                let pts = vec![at(0.2, 0.05), at(0.2, 0.85), at(0.42, 0.65), at(0.58, 0.98), at(0.7, 0.92), at(0.55, 0.6), at(0.82, 0.6)];
                p.add(Shape::closed_line(pts, s));
            }
            Icon::Shapes => {
                // Un cuadrado y, montado encima, un círculo.
                p.rect_stroke(Rect::from_min_max(at(0.04, 0.36), at(0.62, 0.96)), 2.0, s, egui::StrokeKind::Middle);
                p.circle_stroke(at(0.66, 0.34), r.width() * 0.3, s);
            }
            Icon::Nodes => {
                // Dos cajas unidas por una línea: un diagrama en pequeño.
                p.rect_stroke(Rect::from_min_max(at(0.0, 0.04), at(0.46, 0.4)), 2.0, s, egui::StrokeKind::Middle);
                p.rect_stroke(Rect::from_min_max(at(0.54, 0.6), at(1.0, 0.96)), 2.0, s, egui::StrokeKind::Middle);
                p.add(Shape::line(vec![at(0.23, 0.4), at(0.23, 0.78), at(0.54, 0.78)], s));
            }
            Icon::Magic => {
                // Una chispa grande de cuatro puntas y dos pequeñas.
                // (La estrella no es convexa: se pinta como dos rombos cruzados.)
                let spark = |cx: f32, cy: f32, rad: f32| {
                    let k = rad * 0.3;
                    p.add(Shape::convex_polygon(vec![at(cx, cy - rad), at(cx + k, cy), at(cx, cy + rad), at(cx - k, cy)], c, Stroke::NONE));
                    p.add(Shape::convex_polygon(vec![at(cx - rad, cy), at(cx, cy - k), at(cx + rad, cy), at(cx, cy + k)], c, Stroke::NONE));
                };
                spark(0.42, 0.58, 0.42);
                spark(0.82, 0.18, 0.18);
                spark(0.86, 0.8, 0.12);
            }
            Icon::Connector => {
                // Un conector en codo: sale de un punto, gira dos veces y
                // acaba en punta de flecha.
                p.circle_filled(at(0.1, 0.2), 2.4, c);
                p.add(Shape::line(vec![at(0.1, 0.2), at(0.5, 0.2), at(0.5, 0.8), at(0.8, 0.8)], s));
                p.add(Shape::convex_polygon(vec![at(1.0, 0.8), at(0.72, 0.62), at(0.72, 0.98)], c, Stroke::NONE));
            }
            Icon::Undo | Icon::Redo => {
                let flip = matches!(self, Icon::Redo);
                let fx = |x: f32| if flip { 1.0 - x } else { x };
                let mut arc = Vec::new();
                for k in 0..=12 {
                    let a = std::f32::consts::PI * (1.0 - k as f32 / 12.0);
                    arc.push(at(fx(0.5 + 0.32 * a.cos()), 0.62 - 0.3 * a.sin()));
                }
                arc.push(at(fx(0.82), 0.85));
                p.add(Shape::line(arc, s));
                p.add(Shape::line(vec![at(fx(0.06), 0.42), at(fx(0.18), 0.66), at(fx(0.38), 0.52)], s));
            }
            Icon::Image => {
                p.rect_stroke(r.shrink(1.0), 3.0, s, egui::StrokeKind::Inside);
                p.add(Shape::line(vec![at(0.1, 0.85), at(0.38, 0.5), at(0.6, 0.72), at(0.72, 0.6), at(0.92, 0.82)], s));
                p.circle_filled(at(0.7, 0.3), 2.0, c);
            }
            Icon::Background => {
                for y in [0.15, 0.5, 0.85] {
                    for x in [0.15, 0.5, 0.85] {
                        p.circle_filled(at(x, y), 1.7, c);
                    }
                }
            }
            Icon::Menu => {
                for y in [0.25, 0.5, 0.75] {
                    p.line_segment([at(0.12, y), at(0.88, y)], s);
                }
            }
            Icon::Settings => {
                // Rueda dentada: ocho dientes y un agujero en el centro.
                let c0 = r.center();
                let rad = r.width().min(r.height()) * 0.5;
                for k in 0..8 {
                    let a = k as f32 * std::f32::consts::TAU / 8.0;
                    let d = egui::vec2(a.cos(), a.sin());
                    p.line_segment([c0 + d * rad * 0.55, c0 + d * rad * 0.95], Stroke::new(2.6, c));
                }
                p.circle_stroke(c0, rad * 0.55, s);
                p.circle_stroke(c0, rad * 0.2, s);
            }
            Icon::Plus => {
                p.line_segment([at(0.2, 0.5), at(0.8, 0.5)], s);
                p.line_segment([at(0.5, 0.2), at(0.5, 0.8)], s);
            }
            Icon::Minus => {
                p.line_segment([at(0.2, 0.5), at(0.8, 0.5)], s);
            }
            Icon::Folder => {
                let body = Rect::from_min_max(at(0.08, 0.3), at(0.92, 0.85));
                p.add(Shape::convex_polygon(vec![at(0.08, 0.3), at(0.08, 0.18), at(0.4, 0.18), at(0.48, 0.3)], c, Stroke::NONE));
                p.rect_stroke(body, 2.0, s, egui::StrokeKind::Middle);
            }
            Icon::Chat => {
                let body = Rect::from_min_max(at(0.04, 0.12), at(0.96, 0.72));
                p.rect_stroke(body, r.height() * 0.2, s, egui::StrokeKind::Middle);
                p.add(Shape::line(vec![at(0.24, 0.72), at(0.18, 0.95), at(0.46, 0.72)], s));
                for x in [0.3, 0.5, 0.7] {
                    p.circle_filled(at(x, 0.42), r.width() * 0.055, c);
                }
            }
            Icon::Fit => {
                for (x, y, dx, dy) in [(0.1, 0.1, 1.0, 1.0), (0.9, 0.1, -1.0, 1.0), (0.1, 0.9, 1.0, -1.0), (0.9, 0.9, -1.0, -1.0)] {
                    let o = at(x, y);
                    let l = r.width() * 0.28;
                    p.add(Shape::line(vec![o + vec2(0.0, dy * l), o, o + vec2(dx * l, 0.0)], s));
                }
            }
        }
    }
}

/// Muestra de color redonda; anillo de acento si está elegida.
pub fn swatch(ui: &mut egui::Ui, color: Color32, selected: bool, dark: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(24.0, 34.0), Sense::click());
    let c = rect.center();
    let p = ui.painter();
    let r = if resp.hovered() { 8.5 } else { 7.5 };
    p.circle_filled(c, r, color);
    let edge = if dark { Color32::from_white_alpha(40) } else { Color32::from_black_alpha(35) };
    p.circle_stroke(c, r, Stroke::new(1.0, edge));
    if selected {
        p.circle_stroke(c, 11.0, Stroke::new(2.0, ACCENT));
    }
    resp
}

/// Deslizador de grosor continuo: una cuña que va de fina a gruesa con un
/// tirador. Se arrastra (o se hace clic, o se usa la rueda / dos dedos encima)
/// para cambiar `value` entre `min` y `max`.
///
/// La escala es logarítmica: entre 1 y 2 px hay tanto recorrido como entre 10
/// y 20 px, que es como se percibe el grosor a simple vista.
pub fn width_slider(ui: &mut egui::Ui, value: &mut f32, min: f32, max: f32, width: f32, g: Glass) -> Response {
    let (rect, mut resp) = ui.allocate_exact_size(vec2(width, 34.0), Sense::click_and_drag());
    let span = (max / min).ln();
    let to_t = |v: f32| ((v.clamp(min, max) / min).ln() / span).clamp(0.0, 1.0);
    let from_t = |t: f32| min * (span * t.clamp(0.0, 1.0)).exp();
    let track = rect.shrink2(vec2(10.0, 0.0));
    let mut t = to_t(*value);
    let before = *value;
    if resp.is_pointer_button_down_on() || resp.dragged() {
        if let Some(p) = resp.interact_pointer_pos() {
            t = ((p.x - track.min.x) / track.width()).clamp(0.0, 1.0);
        }
    } else if resp.hovered() {
        let dy = ui.input(|i| i.smooth_scroll_delta.y + i.smooth_scroll_delta.x);
        if dy != 0.0 {
            t = (t + dy * 0.002).clamp(0.0, 1.0);
        }
    }
    let new = (from_t(t) * 10.0).round() / 10.0;
    if (new - before).abs() > 0.001 && (t - to_t(before)).abs() > 0.0005 {
        *value = new;
        resp.mark_changed();
    }
    // Dibujo: la cuña (fina a la izquierda, gruesa a la derecha) y el tirador.
    let p = ui.painter();
    let active = resp.hovered() || resp.dragged();
    let dim = if g.dark { Color32::from_white_alpha(if active { 90 } else { 60 }) } else { Color32::from_black_alpha(if active { 70 } else { 45 }) };
    let cy = rect.center().y;
    let (h0, h1) = (0.6, 5.5);
    p.add(egui::Shape::convex_polygon(
        vec![pos2(track.min.x, cy - h0), pos2(track.max.x, cy - h1), pos2(track.max.x, cy + h1), pos2(track.min.x, cy + h0)],
        dim,
        Stroke::NONE,
    ));
    let x = track.min.x + to_t(*value) * track.width();
    let filled = h0 + (h1 - h0) * to_t(*value);
    p.add(egui::Shape::convex_polygon(
        vec![pos2(track.min.x, cy - h0), pos2(x, cy - filled), pos2(x, cy + filled), pos2(track.min.x, cy + h0)],
        ACCENT.linear_multiply(0.85),
        Stroke::NONE,
    ));
    p.circle_filled(pos2(x, cy), 7.0, if g.dark { Color32::from_gray(235) } else { Color32::WHITE });
    p.circle_stroke(pos2(x, cy), 7.0, Stroke::new(1.5, ACCENT));
    resp
}

pub fn chip(painter: &Painter, at: Pos2, text: &str, g: Glass, dot: Option<Color32>) -> Rect {
    let font = FontId::proportional(12.0);
    let galley = painter.layout_no_wrap(text.to_owned(), font, g.fg());
    let pad = vec2(12.0, 7.0);
    let extra = if dot.is_some() { 14.0 } else { 0.0 };
    let rect = Rect::from_min_size(at, galley.size() + pad * 2.0 + Vec2::new(extra, 0.0));
    let f = g.frame();
    painter.add(f.shadow.as_shape(rect, CornerRadius::same(12)));
    painter.rect(rect, 12.0, f.fill, f.stroke, egui::StrokeKind::Inside);
    if let Some(c) = dot {
        painter.circle_filled(pos2(rect.min.x + pad.x + 3.0, rect.center().y), 3.5, c);
    }
    painter.galley(rect.min + pad + vec2(extra, 0.0), galley, g.fg());
    rect
}

/// Familia de letra "a mano" (la de las notas adhesivas).
pub const HAND: &str = "mano";

/// Letra a mano del tamaño `size`.
pub fn hand_font(size: f32) -> FontId {
    FontId::new(size, egui::FontFamily::Name(HAND.into()))
}

/// Letras "a mano" que trae Windows, por orden de preferencia: Segoe Print,
/// Ink Free (Windows 10 y 11) y Comic Sans. `windir` es la carpeta de Windows
/// (normalmente `C:\Windows`).
fn windows_hand_fonts(windir: &std::path::Path) -> Vec<std::path::PathBuf> {
    ["segoepr.ttf", "Inkfree.ttf", "comic.ttf"].iter().map(|f| windir.join("Fonts").join(f)).collect()
}

/// Dónde buscar la letra a mano en este sistema, por orden de preferencia.
fn hand_font_paths() -> Vec<std::path::PathBuf> {
    if cfg!(windows) {
        // La carpeta de Windows no siempre es C:\Windows: se pregunta al sistema.
        let windir = std::env::var_os("WINDIR").or_else(|| std::env::var_os("SystemRoot")).unwrap_or_else(|| "C:\\Windows".into());
        windows_hand_fonts(std::path::Path::new(&windir))
    } else {
        // macOS: Chalkboard SE, la letra de "pizarra". En otros sistemas estas
        // rutas no existen y se usa la letra normal.
        ["/System/Library/Fonts/Supplemental/ChalkboardSE.ttc", "/System/Library/Fonts/Supplemental/Chalkboard.ttc"].iter().map(Into::into).collect()
    }
}

/// Carga la letra a mano del sistema (Chalkboard SE en macOS, Segoe Print en
/// Windows) como familia propia. Si no está, la familia usa la letra normal,
/// así la app nunca se queda sin letra (egui se cierra si se le pide una
/// familia que no existe).
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let mut family = Vec::new();
    for path in hand_font_paths() {
        if let Ok(bytes) = std::fs::read(path) {
            fonts.font_data.insert(HAND.into(), std::sync::Arc::new(egui::FontData { index: 0, ..egui::FontData::from_owned(bytes) }));
            family.push(HAND.to_owned());
            break;
        }
    }
    family.extend(fonts.families.get(&egui::FontFamily::Proportional).cloned().unwrap_or_default());
    fonts.families.insert(egui::FontFamily::Name(HAND.into()), family);
    ctx.set_fonts(fonts);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// La letra a mano se carga y no es la normal: el mismo texto ocupa
    /// distinto ancho. (Si el sistema no la tuviera, la familia existe igual.)
    #[test]
    fn hand_font_loads() {
        let ctx = egui::Context::default();
        install_fonts(&ctx);
        let mut widths = (0.0, 0.0);
        let mut out = ctx.run_ui(Default::default(), |ui| {
            let p = ui.painter();
            let a = p.layout_no_wrap("Revisar reglas".into(), hand_font(20.0), Color32::BLACK).size().x;
            let b = p.layout_no_wrap("Revisar reglas".into(), FontId::proportional(20.0), Color32::BLACK).size().x;
            widths = (a, b);
        });
        out.textures_delta.clear();
        // Solo se puede exigir si este sistema tiene alguna de las letras.
        if hand_font_paths().iter().any(|p| p.exists()) {
            assert!((widths.0 - widths.1).abs() > 1.0, "{widths:?}");
        }
    }

    #[test]
    fn windows_font_candidates_hang_from_the_windows_folder() {
        let v = windows_hand_fonts(std::path::Path::new("D:\\WinNT"));
        let names: Vec<_> = v.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["segoepr.ttf", "Inkfree.ttf", "comic.ttf"]);
        assert!(v.iter().all(|p| p.starts_with("D:\\WinNT") && p.parent().unwrap().ends_with("Fonts")));
        // En este sistema siempre hay alguna candidata que probar.
        assert!(!hand_font_paths().is_empty());
    }

    #[test]
    fn shortcut_texts_follow_the_system() {
        assert_eq!(keys_for("Rehacer  (⇧⌘Z)", true), "Rehacer  (⇧⌘Z)");
        assert_eq!(keys_for("Rehacer  (⇧⌘Z)", false), "Rehacer  (Ctrl+Mayús+Z)");
        assert_eq!(keys_for("⌘P", false), "Ctrl+P");
        assert_eq!(keys_for("⇧ regular  ·  ⌥ desde el centro", false), "Mayús regular  ·  Alt desde el centro");
    }
}
