//! Chat con Claude: panel a la derecha de la pizarra (el motor está en
//! `crate::chat`).
//!
//! - Intro envía; ⇧Intro (Mayús+Intro en Windows), salto de línea. ⌘J
//!   (Ctrl+J en Windows) abre y cierra el panel.
//! - «Ver la pizarra»: cada mensaje lleva una captura de lo que se ve (sin
//!   el propio panel ni las barras), para que «esto» o «el diagrama de la
//!   izquierda» tengan sentido.
//! - Lo que Claude inserta (notas en Markdown y dibujos SVG) entra como un
//!   dibujo SVG normal: se mueve, se escala, se borra seleccionándolo y con
//!   ⌫ (la goma no lo toca), se deshace con ⌘Z y se exporta al PDF. Si en una misma respuesta inserta
//!   varias cosas, cada una va debajo de la anterior.

use super::*;
use crate::ai::{self, Provider};
use crate::chat::{self, ChatEvent};
use crate::markdown::{self, Kind, Marker, Span};
use anthropic::types::beta::messages::BetaMessageParam;
use std::sync::mpsc;

const PANEL_W: f32 = 380.0;
/// Naranja de Claude (botón de enviar y chispa de «Pensando»).
const CLAUDE: Color32 = Color32::from_rgb(217, 119, 87);
const PANEL_MARGIN: f32 = 14.0;
/// Espacio de arriba (barra de acciones) y de abajo (zoom).
const PANEL_TOP: f32 = 60.0;
const PANEL_BOTTOM: f32 = 62.0;
/// Lado mayor de la captura que se manda (px).
const CAPTURE_MAX: u32 = 1280;

const SUGGESTIONS: [&str; 3] = [
    "Haz un diagrama de la arquitectura de una web con frontend, API y base de datos",
    "Explícame lo que hay en la pizarra",
    "Pon una nota con una tabla que compare SQL y NoSQL",
];

#[derive(Default)]
struct Msg {
    user: bool,
    text: String,
    thinking: String,
    /// Lo que ha puesto en la pizarra («Nota», «Dibujo: …»).
    inserted: Vec<String>,
    /// Intentos de herramienta que no valieron (los corrige solo).
    retries: usize,
    /// Por qué no valió el último intento.
    retry_why: String,
    error: Option<String>,
    /// El mensaje del usuario llevaba la captura de la pizarra.
    capture: bool,
    cost: f64,
    /// Cuándo empezó y cuánto tardó (para «Pensando 4 s»).
    started: f64,
    took: Option<f64>,
    show_thinking: bool,
}

struct Running {
    rx: mpsc::Receiver<ChatEvent>,
    cancel: ai::Cancel,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.cancel.stop();
    }
}

/// Conversación de ejemplo para `PIZARRA_DEMO_CHAT=1` (verla sin gastar saldo).
const DEMO_REPLY: &str = "Te he puesto una nota con el **plan** a la derecha de lo que tenías.\n\n\
Resumen rápido:\n\n1. **Frontend** en *React*\n2. API con `axum`\n   - autenticación\n   - pagos\n\n\
| Pieza | Coste |\n|---|---|\n| API | 10 € |\n| BD | 25 € |\n\n> Si quieres, lo paso también a diagrama.\n\n```sh\ncargo run --release\n```";
const DEMO_NOTE: &str = "# Plan\n\n- [x] Boceto\n- [ ] **API** con `axum`\n- [ ] Base de datos\n\n> Revisar costes el lunes.";

pub(super) struct ChatState {
    pub(super) open: bool,
    input: String,
    see_board: bool,
    messages: Vec<Msg>,
    /// Conversación para la API (con los bloques tal cual llegaron).
    history: Vec<BetaMessageParam>,
    running: Option<Running>,
    /// Mensaje esperando la captura de la pizarra (texto, cuándo se pidió).
    pending: Option<(String, f64)>,
    /// Donde deja la captura el sistema cuando la tiene.
    shot: Arc<std::sync::Mutex<Option<Arc<egui::ColorImage>>>>,
    /// Dónde quedó (mundo) lo último que insertó esta respuesta.
    last_insert: Option<Rect>,
    /// Rectángulo del panel en pantalla (para no capturarlo ni tapar con él).
    panel: Rect,
    focus_input: bool,
}

impl Default for ChatState {
    fn default() -> Self {
        Self {
            open: false,
            input: String::new(),
            see_board: true,
            messages: Vec::new(),
            history: Vec::new(),
            running: None,
            pending: None,
            shot: Default::default(),
            last_insert: None,
            panel: Rect::NOTHING,
            focus_input: false,
        }
    }
}

fn hex(c: Color32) -> String {
    format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b())
}

impl Pizarra {
    pub(super) fn toggle_chat(&mut self) {
        self.chat.open = !self.chat.open;
        self.chat.focus_input = self.chat.open;
    }

    /// Ancho que ocupa el panel abierto a la derecha (para apartar otras cosas).
    pub(super) fn chat_inset(&self) -> f32 {
        if self.chat.open && !self.focus { PANEL_W + PANEL_MARGIN } else { 0.0 }
    }

    /// Parte de la pizarra que se ve (pantalla), sin el panel ni las barras.
    fn board_view(&self) -> Rect {
        let mut r = self.canvas_rect;
        r.max.x -= self.chat_inset();
        r.min.y += 56.0;
        r
    }

    fn chat_model(&self) -> &'static ai::ClaudeModel {
        if self.ink.ai_auto { &ai::CLAUDE_MODELS[0] } else { ai::claude_model(&self.ink.ai_claude_model) }
    }

    fn chat_ready(&self) -> Result<String, String> {
        if self.ink.ai_provider != Provider::Anthropic {
            return Err("El chat usa Claude: activa Anthropic en «IA: proveedor y token…».".into());
        }
        ai::load_token(Provider::Anthropic).ok_or_else(|| "Para usar el chat, guarda el token de Anthropic.".into())
    }

    fn chat_send(&mut self, ctx: &egui::Context, now: f64) {
        let text = self.chat.input.trim().to_owned();
        if text.is_empty() || self.chat.running.is_some() || self.chat.pending.is_some() {
            return;
        }
        if self.chat_ready().is_err() {
            return;
        }
        self.chat.input.clear();
        if self.chat.see_board {
            // La captura llega en un frame próximo (`chat_tick`).
            self.chat.pending = Some((text, now));
            let slot = self.chat.shot.clone();
            *slot.lock().unwrap_or_else(|e| e.into_inner()) = None;
            let c = ctx.clone();
            ctx.request_screenshot(move |img| {
                *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(img);
                c.request_repaint();
            });
        } else {
            self.chat_start(ctx, text, None, now);
        }
    }

    fn chat_start(&mut self, ctx: &egui::Context, text: String, png: Option<Vec<u8>>, now: f64) {
        let token = match self.chat_ready() {
            Ok(t) => t,
            Err(e) => {
                self.chat.messages.push(Msg { error: Some(e), ..Default::default() });
                return;
            }
        };
        let mut history = self.chat.history.clone();
        history.push(chat::user_message(&text, png.as_deref()));
        self.chat.messages.push(Msg { user: true, text, capture: png.is_some(), ..Default::default() });
        self.chat.messages.push(Msg { started: now, ..Default::default() });
        let setup = chat::Setup { ink: hex(self.color), dark: self.doc.background.paper.is_dark() };
        let cancel = ai::Cancel::default();
        let c = ctx.clone();
        let rx = chat::send(token, self.chat_model(), history, setup, cancel.clone(), move || c.request_repaint());
        self.chat.running = Some(Running { rx, cancel });
        self.chat.last_insert = None;
    }

    /// Recorta la captura a la pizarra visible y la reduce a PNG.
    fn capture_png(&self, shot: &egui::ColorImage, ppp: f32) -> Option<Vec<u8>> {
        let view = self.board_view();
        if !view.is_positive() {
            return None;
        }
        let part = shot.region(&view, Some(ppp));
        let [w, h] = part.resolution();
        let mut rgba = Vec::with_capacity(w * h * 4);
        for c in part.pixels() {
            rgba.extend_from_slice(&c.to_srgba_unmultiplied());
        }
        let mut img = image::RgbaImage::from_raw(w as u32, h as u32, rgba)?;
        let side = img.width().max(img.height());
        if side > CAPTURE_MAX {
            let k = CAPTURE_MAX as f32 / side as f32;
            let (nw, nh) = (((img.width() as f32 * k) as u32).max(1), ((img.height() as f32 * k) as u32).max(1));
            img = image::imageops::resize(&img, nw, nh, image::imageops::FilterType::Triangle);
        }
        let mut png = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).ok()?;
        Some(png)
    }

    /// Recoge lo que llega de Claude y la captura pendiente. Se llama en
    /// cada frame, aunque el panel esté cerrado.
    pub(super) fn chat_tick(&mut self, ctx: &egui::Context, now: f64) {
        static DEMO: std::sync::Once = std::sync::Once::new();
        if std::env::var_os("PIZARRA_DEMO_CHAT").is_some() && !DEMO.is_completed() && self.canvas_rect.is_positive() {
            DEMO.call_once(|| {});
            self.chat.open = true;
            self.popup = Popup::None;
            self.chat.messages = vec![
                Msg { user: true, text: "Hazme un plan del proyecto y ponlo en la pizarra".into(), capture: true, ..Default::default() },
                Msg {
                    text: DEMO_REPLY.into(),
                    thinking: "Quiere un plan. Una nota con tareas y una tabla de costes.".into(),
                    inserted: vec!["Nota".into()],
                    cost: 0.0012,
                    started: now - 6.0,
                    took: Some(6.0),
                    ..Default::default()
                },
                Msg { user: true, text: "¿Y un diagrama?".into(), ..Default::default() },
                Msg { thinking: "Cajas: navegador, API, base de datos.".into(), started: now - 3.0, ..Default::default() },
            ];
            if let Ok(svg) = markdown::to_svg(DEMO_NOTE, &hex(self.color)) {
                self.chat_insert(svg.into_bytes());
            }
            self.chat.pending = Some((String::new(), f64::INFINITY));
        }
        if self.chat.pending.as_ref().is_some_and(|p| p.1.is_infinite()) {
            // Demo: «pensando» para siempre, sin pedir captura.
            return;
        }
        if let Some((text, asked)) = self.chat.pending.clone() {
            let shot = self.chat.shot.lock().unwrap_or_else(|e| e.into_inner()).take();
            if let Some(shot) = shot {
                self.chat.pending = None;
                let png = self.capture_png(&shot, ctx.pixels_per_point());
                self.chat_start(ctx, text, png, now);
            } else if now - asked > 2.0 {
                // La captura no llega: se manda sin ella.
                self.chat.pending = None;
                self.chat_start(ctx, text, None, now);
            } else {
                ctx.request_repaint_after(super::TICK);
            }
        }
        let Some(run) = &self.chat.running else { return };
        let mut events = Vec::new();
        while let Ok(ev) = run.rx.try_recv() {
            events.push(ev);
        }
        let mut finished = false;
        for ev in events {
            match ev {
                ChatEvent::Text(t) => self.chat_reply().text = t,
                ChatEvent::Thinking(t) => self.chat_reply().thinking = t,
                ChatEvent::Retry(why) => {
                    let m = self.chat_reply();
                    m.retries += 1;
                    m.retry_why = why;
                }
                ChatEvent::Cost(c) => self.chat_reply().cost = c,
                ChatEvent::Insert(item) => {
                    if self.chat_insert(item.svg.into_bytes()) {
                        self.chat_reply().inserted.push(item.what);
                    } else {
                        self.chat_reply().error = Some("No se pudo poner en la pizarra.".into());
                    }
                }
                ChatEvent::Done(res) => {
                    match res {
                        Ok(h) => self.chat.history = h,
                        Err(e) => self.chat_reply().error = Some(e),
                    }
                    let m = self.chat_reply();
                    m.took = Some(now - m.started);
                    finished = true;
                }
            }
        }
        if finished || self.chat.running.as_ref().is_some_and(|r| matches!(r.rx.try_recv(), Err(mpsc::TryRecvError::Disconnected))) {
            self.chat.running = None;
        }
    }

    fn chat_reply(&mut self) -> &mut Msg {
        if self.chat.messages.last().is_none_or(|m| m.user) {
            self.chat.messages.push(Msg::default());
        }
        self.chat.messages.last_mut().expect("hay respuesta")
    }

    /// Pone un SVG en la pizarra: en el centro de lo que se ve o, si esta
    /// respuesta ya insertó algo, debajo de ello. Si queda fuera, se mueve la vista.
    fn chat_insert(&mut self, svg: Vec<u8>) -> bool {
        let Ok(tree) = crate::svg::parse(&svg) else { return false };
        let (w, h) = (tree.size().width(), tree.size().height());
        let view = self.board_view();
        let origin = self.canvas_rect.min;
        let view_w = view.width() / self.zoom;
        // El mismo tamaño que pondrá `add_image`.
        let mut size = vec2(w, h) / self.zoom;
        if size.x > view_w * 0.6 {
            size *= view_w * 0.6 / size.x;
        }
        let at = match self.chat.last_insert {
            Some(r) => pos2(r.center().x, r.max.y + 32.0 / self.zoom + size.y / 2.0),
            None => self.to_world(origin, view.center()),
        };
        self.add_image(Arc::new(svg), w, h, at, view_w);
        let placed = Rect::from_center_size(at, size);
        self.chat.last_insert = Some(placed);
        // Que se vea: si se sale por abajo, la vista baja.
        let screen = Rect::from_min_max(self.to_screen(origin, placed.min), self.to_screen(origin, placed.max));
        if screen.max.y > view.max.y {
            // Sin que se pierda por arriba lo de arriba.
            let dy = (screen.max.y - view.max.y + 24.0).min((screen.min.y - view.min.y - 24.0).max(0.0));
            self.offset.y -= dy;
        }
        true
    }

    /// Panel del chat (dentro de la interfaz flotante: no sale en modo foco).
    pub(super) fn chat_panel(&mut self, ctx: &egui::Context, now: f64) {
        if !self.chat.open {
            self.chat.panel = Rect::NOTHING;
            return;
        }
        let g = self.glass();
        let screen = ctx.content_rect();
        let rect = Rect::from_min_max(
            pos2(screen.max.x - PANEL_W - PANEL_MARGIN, screen.min.y + PANEL_TOP),
            pos2(screen.max.x - PANEL_MARGIN, (screen.max.y - PANEL_BOTTOM).max(screen.min.y + PANEL_TOP + 260.0)),
        );
        self.chat.panel = rect;
        let margin = 12.0;
        let ready = self.chat_ready();
        let busy = self.chat.running.is_some() || self.chat.pending.is_some();
        let model = self.chat_model();
        let mut close = false;
        let mut clear = false;
        let mut send = false;
        let mut stop = false;
        let mut settings = false;
        let mut to_board: Option<String> = None;
        let mut toggle_thinking: Option<usize> = None;
        let bubble = if g.dark { Color32::from_rgb(58, 58, 62) } else { Color32::from_rgb(238, 236, 230) };
        let fg = g.fg();
        let dim = g.dim();
        let green = Color32::from_rgb(48, 209, 88);
        let red = Color32::from_rgb(255, 69, 58);
        let code_bg = if g.dark { Color32::from_white_alpha(18) } else { Color32::from_black_alpha(14) };

        egui::Area::new(egui::Id::unique("chat-panel")).fixed_pos(rect.min).order(egui::Order::Foreground).show(ctx, |ui| {
            g.frame().inner_margin(egui::Margin::same(margin as i8)).show(ui, |ui| {
                let inner = rect.size() - vec2(2.0 * margin, 2.0 * margin);
                ui.set_width(inner.x);
                ui.set_height(inner.y);
                // Cabecera.
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Chat").size(14.0).strong().color(fg));
                    ui.label(egui::RichText::new(format!("Claude {}", model.name)).size(11.5).color(dim))
                        .on_hover_text("El modelo se cambia en «IA: proveedor y token…»");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if g.text_button(ui, "×").on_hover_text(theme::keys("Cerrar  (⌘J)")).clicked() {
                            close = true;
                        }
                        if !self.chat.messages.is_empty() && !busy && g.text_button(ui, "Nueva").on_hover_text("Empezar otra conversación").clicked() {
                            clear = true;
                        }
                    });
                });
                ui.add_space(2.0);
                let input_h = if self.chat.see_board { 146.0 } else { 100.0 };
                egui::ScrollArea::vertical()
                    .id_salt("chat-scroll")
                    .stick_to_bottom(true)
                    .auto_shrink([false, false])
                    .max_height((ui.available_height() - input_h).max(80.0))
                    .show(ui, |ui| {
                        ui.set_width(inner.x - 8.0);
                        ui.spacing_mut().item_spacing.y = 6.0;
                        if let Err(e) = &ready {
                            ui.add_space(8.0);
                            ui.label(egui::RichText::new(e).color(dim));
                            if ui.button("Configurar la IA…").clicked() {
                                settings = true;
                            }
                        } else if self.chat.messages.is_empty() {
                            ui.add_space(8.0);
                            ui.label(
                                egui::RichText::new("Pregunta lo que quieras o pide algo para la pizarra: notas en Markdown, diagramas, esquemas…")
                                    .color(dim),
                            );
                            ui.add_space(6.0);
                            for s in SUGGESTIONS {
                                let r = ui.add(egui::Button::new(egui::RichText::new(s).size(12.5)).wrap().corner_radius(8.0));
                                if r.clicked() {
                                    self.chat.input = s.to_owned();
                                    self.chat.focus_input = true;
                                }
                            }
                        }
                        let last = self.chat.messages.len().saturating_sub(1);
                        for (i, m) in self.chat.messages.iter().enumerate() {
                            ui.add_space(6.0);
                            if m.user {
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                                    egui::Frame::new().fill(bubble).corner_radius(14.0).inner_margin(egui::Margin::symmetric(12, 8)).show(ui, |ui| {
                                        ui.set_max_width(inner.x * 0.82);
                                        ui.vertical(|ui| {
                                            if m.capture {
                                                attachment(ui, fg, dim, false);
                                                ui.add_space(2.0);
                                            }
                                            ui.label(egui::RichText::new(&m.text).size(13.5).color(fg));
                                        });
                                    });
                                });
                                continue;
                            }
                            let live = busy && i == last;
                            // «Pensando 4 s ›» mientras piensa; luego «Pensó 4 s ›», que despliega el razonamiento.
                            if live || !m.thinking.is_empty() {
                                let secs = m.took.unwrap_or(now - m.started).max(0.0);
                                let label = if live && m.text.is_empty() { format!("Pensando  {secs:.0} s") } else { format!("Pensó {secs:.0} s") };
                                let arrow = if m.show_thinking { "⌄" } else { "›" };
                                let r = ui.horizontal(|ui| {
                                    let (sr, _) = ui.allocate_exact_size(vec2(16.0, 18.0), Sense::hover());
                                    spark(ui.painter(), sr.center(), 6.5, if live { now } else { 0.0 }, CLAUDE);
                                    ui.add(egui::Label::new(egui::RichText::new(format!("{label}  {arrow}")).size(12.5).color(dim)).sense(Sense::click()))
                                });
                                if r.inner.on_hover_cursor(CursorIcon::PointingHand).clicked() && !m.thinking.is_empty() {
                                    toggle_thinking = Some(i);
                                }
                                if m.show_thinking && !m.thinking.is_empty() {
                                    egui::Frame::new().inner_margin(egui::Margin { left: 22, right: 0, top: 0, bottom: 4 }).show(ui, |ui| {
                                        ui.label(egui::RichText::new(&m.thinking).size(12.0).color(dim));
                                    });
                                }
                                if live {
                                    ui.ctx().request_repaint();
                                }
                            }
                            if !m.text.is_empty() {
                                md_ui(ui, &m.text, fg, dim, code_bg, ("chat-md", i));
                            }
                            for what in &m.inserted {
                                ui.label(egui::RichText::new(format!("✓ {what} · en la pizarra")).size(12.0).color(green));
                            }
                            if m.retries > 0 {
                                let s = if m.retries == 1 { "corregido 1 dibujo que no valía".to_owned() } else { format!("corregidos {} intentos que no valían", m.retries) };
                                ui.label(egui::RichText::new(s).size(11.0).color(dim)).on_hover_text(format!("El último fallo: {}", m.retry_why));
                            }
                            if let Some(e) = &m.error {
                                ui.label(egui::RichText::new(e).color(red));
                            }
                            if !live && !m.text.trim().is_empty() {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 12.0;
                                    let small = |t: &str| egui::Button::new(egui::RichText::new(t).size(11.5).color(dim)).frame(false);
                                    if ui.add(small("A la pizarra")).on_hover_text("Pone esta respuesta como nota en la pizarra").clicked() {
                                        to_board = Some(m.text.clone());
                                    }
                                    if ui.add(small("Copiar")).clicked() {
                                        ui.ctx().copy_text(m.text.clone());
                                    }
                                    if m.cost > 0.0 {
                                        ui.label(egui::RichText::new(format!("≈ {:.4} $", m.cost)).size(10.5).color(dim))
                                            .on_hover_text("Coste estimado de esta respuesta");
                                    }
                                });
                            }
                        }
                    });
                ui.add_space(8.0);
                // Cuadro de escritura al estilo de Claude: adjunto, texto, «+» y enviar.
                let id = egui::Id::unique("chat-input");
                let had_focus = ui.memory(|m| m.has_focus(id));
                // Intro envía; ⇧Intro hace salto de línea.
                if had_focus && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Enter)) {
                    send = true;
                }
                let (box_fill, box_line) = if g.dark {
                    (Color32::from_rgb(48, 48, 50), Color32::from_white_alpha(34))
                } else {
                    (Color32::WHITE, Color32::from_black_alpha(30))
                };
                egui::Frame::new()
                    .fill(box_fill)
                    .stroke(EStroke::new(1.0, box_line))
                    .corner_radius(18.0)
                    .inner_margin(egui::Margin { left: 12, right: 10, top: 10, bottom: 8 })
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        if self.chat.see_board && attachment(ui, fg, dim, true) {
                            self.chat.see_board = false;
                        }
                        let te = ui.add_enabled(
                            ready.is_ok(),
                            egui::TextEdit::multiline(&mut self.chat.input)
                                .id(id)
                                .frame(egui::Frame::NONE)
                                .desired_rows(2)
                                .desired_width(f32::INFINITY)
                                .font(FontId::proportional(14.0))
                                .hint_text(egui::RichText::new("Escribe a Claude…").size(14.0).color(dim)),
                        );
                        if std::mem::take(&mut self.chat.focus_input) {
                            te.request_focus();
                        }
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            let plus = round_button(ui, 30.0, Color32::TRANSPARENT, box_line);
                            paint_plus(ui.painter(), plus.rect.center(), 6.5, fg);
                            let tip = if self.chat.see_board { "Quitar la captura de la pizarra" } else { "Adjuntar lo que se ve en la pizarra" };
                            if plus.on_hover_text(tip).clicked() {
                                self.chat.see_board = !self.chat.see_board;
                            }
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if busy {
                                    let b = round_button(ui, 30.0, fg, Color32::TRANSPARENT);
                                    let c = b.rect.center();
                                    ui.painter().rect_filled(Rect::from_center_size(c, vec2(9.0, 9.0)), 1.5, box_fill);
                                    if b.on_hover_text("Parar").clicked() {
                                        stop = true;
                                    }
                                } else {
                                    let can = ready.is_ok() && !self.chat.input.trim().is_empty();
                                    let fill = if can { CLAUDE } else { CLAUDE.linear_multiply(0.4) };
                                    let b = round_button(ui, 30.0, fill, Color32::TRANSPARENT);
                                    paint_up_arrow(ui.painter(), b.rect.center(), Color32::WHITE);
                                    let newline = if cfg!(target_os = "macos") { "⇧Intro" } else { "Mayús+Intro" };
                                    if b.on_hover_text(format!("Enviar  (Intro · {newline}: nueva línea)")).clicked() && can {
                                        send = true;
                                    }
                                }
                            });
                        });
                    });
            });
        });

        if let Some(i) = toggle_thinking {
            if let Some(m) = self.chat.messages.get_mut(i) {
                m.show_thinking = !m.show_thinking;
            }
        }
        if close {
            self.chat.open = false;
        }
        if clear {
            self.chat.messages.clear();
            self.chat.history.clear();
        }
        if settings {
            self.open_ai_panel();
        }
        if stop {
            if let Some(r) = &self.chat.running {
                r.cancel.stop();
            }
            self.chat.pending = None;
        }
        if send {
            self.chat_send(ctx, now);
        }
        if let Some(md) = to_board {
            self.chat.last_insert = None;
            match markdown::to_svg(&md, &hex(self.color)) {
                Ok(svg) => {
                    self.chat_insert(svg.into_bytes());
                }
                Err(e) => self.flash(e, now),
            }
        }
    }
}

// ============================================================ Markdown en egui

/// Un párrafo con sus estilos, para un `Label`.
fn job(spans: &[Span], size: f32, fg: Color32, code_bg: Color32, strong: bool) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    // Sin letra negrita en egui: lo fuerte va en el color más intenso.
    let bright = if fg.r() > 128 { Color32::WHITE } else { Color32::BLACK };
    for s in spans {
        let mut f = egui::TextFormat {
            font_id: if s.code { FontId::monospace(size * 0.9) } else { FontId::proportional(size) },
            color: if s.bold || strong { bright } else { fg },
            italics: s.italic,
            ..Default::default()
        };
        if s.code {
            f.background = code_bg;
        }
        if s.strike {
            f.strikethrough = EStroke::new(1.0, fg);
        }
        if s.link {
            f.color = ACCENT;
            f.underline = EStroke::new(1.0, ACCENT);
        }
        job.append(&s.text, 0.0, f);
    }
    job
}

/// Pinta Markdown en el chat.
fn md_ui(ui: &mut egui::Ui, md: &str, fg: Color32, dim: Color32, code_bg: Color32, salt: (&str, usize)) {
    const SIZE: f32 = 13.5;
    for (bi, b) in markdown::parse(md).iter().enumerate() {
        let color = if b.quote { dim } else { fg };
        let indent = if b.quote { 12.0 } else { 0.0 };
        ui.horizontal_top(|ui| {
            ui.add_space(indent);
            ui.vertical(|ui| match &b.kind {
                Kind::Heading(level) => {
                    let size = [19.0, 16.5, 15.0, 14.0][(*level as usize).clamp(1, 4) - 1];
                    ui.add_space(2.0);
                    ui.label(job(&b.spans, size, color, code_bg, true));
                }
                Kind::Paragraph => {
                    ui.label(job(&b.spans, SIZE, color, code_bg, false));
                }
                Kind::Item(depth, marker) => {
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        ui.add_space(*depth as f32 * 14.0);
                        let mark = match marker {
                            Marker::Bullet => "•".to_owned(),
                            Marker::Number(n) => format!("{n}."),
                            Marker::Task(true) => "☑".to_owned(),
                            Marker::Task(false) => "☐".to_owned(),
                            Marker::None => String::new(),
                        };
                        let (r, _) = ui.allocate_exact_size(vec2(16.0, SIZE * 1.2), Sense::hover());
                        ui.painter().text(r.right_top() + vec2(-2.0, 0.0), Align2::RIGHT_TOP, mark, FontId::proportional(SIZE), color);
                        ui.vertical(|ui| {
                            ui.label(job(&b.spans, SIZE, color, code_bg, false));
                        });
                    });
                }
                Kind::Code(text) => {
                    egui::Frame::new().fill(code_bg).corner_radius(6.0).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(egui::RichText::new(text).monospace().size(12.0).color(color));
                    });
                }
                Kind::Rule => {
                    ui.separator();
                }
                Kind::Table(rows) => {
                    egui::ScrollArea::horizontal().id_salt((salt, bi)).show(ui, |ui| {
                        egui::Grid::new((salt, bi, "tabla")).striped(true).spacing(vec2(12.0, 4.0)).show(ui, |ui| {
                            for (ri, row) in rows.iter().enumerate() {
                                for cell in row {
                                    ui.label(job(cell, 12.5, color, code_bg, ri == 0));
                                }
                                ui.end_row();
                            }
                        });
                    });
                }
            });
        });
    }
}

// ============================================================ piezas de dibujo

/// Botón redondo (relleno y borde); devuelve su respuesta.
fn round_button(ui: &mut egui::Ui, d: f32, fill: Color32, line: Color32) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(d, d), Sense::click());
    let hover = resp.hovered();
    let fill = if hover && fill != Color32::TRANSPARENT { fill.gamma_multiply(0.88) } else { fill };
    ui.painter().circle_filled(r.center(), d / 2.0, fill);
    if line != Color32::TRANSPARENT {
        ui.painter().circle_stroke(r.center(), d / 2.0 - 0.5, EStroke::new(1.0, if hover { line.gamma_multiply(2.0) } else { line }));
    }
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

fn paint_plus(p: &egui::Painter, c: Pos2, r: f32, color: Color32) {
    let s = EStroke::new(1.6, color);
    p.line_segment([c - vec2(r, 0.0), c + vec2(r, 0.0)], s);
    p.line_segment([c - vec2(0.0, r), c + vec2(0.0, r)], s);
}

fn paint_up_arrow(p: &egui::Painter, c: Pos2, color: Color32) {
    let s = EStroke::new(2.0, color);
    p.line_segment([c + vec2(0.0, 6.5), c - vec2(0.0, 6.5)], s);
    p.add(egui::Shape::line(vec![c + vec2(-5.0, -1.5), c - vec2(0.0, 6.5), c + vec2(5.0, -1.5)], s));
}

/// La chispa de Claude: brazos que giran y laten mientras piensa (`t` = tiempo).
fn spark(p: &egui::Painter, c: Pos2, r: f32, t: f64, color: Color32) {
    let t = t as f32;
    for k in 0..8 {
        let a = t * 1.6 + k as f32 * std::f32::consts::TAU / 8.0;
        let pulse = 0.55 + 0.45 * ((t * 4.0 + k as f32 * 0.9).sin() * 0.5 + 0.5);
        let len = r * if k % 2 == 0 { 1.0 } else { 0.62 } * pulse;
        let dir = vec2(a.cos(), a.sin());
        p.line_segment([c + dir * r * 0.18, c + dir * len], EStroke::new(1.7, color));
    }
}

/// Tarjeta del adjunto «Pizarra» (la captura). Con `removable`, tiene una ×
/// y devuelve si se ha pulsado.
fn attachment(ui: &mut egui::Ui, fg: Color32, dim: Color32, removable: bool) -> bool {
    let mut removed = false;
    egui::Frame::new()
        .fill(fg.linear_multiply(0.06))
        .stroke(EStroke::new(1.0, fg.linear_multiply(0.12)))
        .corner_radius(10.0)
        .inner_margin(egui::Margin { left: 6, right: 8, top: 5, bottom: 5 })
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 7.0;
                // Miniatura: una hoja con puntos y un garabato.
                let (r, _) = ui.allocate_exact_size(vec2(34.0, 26.0), Sense::hover());
                let p = ui.painter();
                p.rect_filled(r, 5.0, Color32::from_rgb(250, 249, 245));
                p.rect_stroke(r, 5.0, EStroke::new(1.0, fg.linear_multiply(0.18)), egui::StrokeKind::Inside);
                for x in 0..4 {
                    for y in 0..3 {
                        p.circle_filled(r.min + vec2(5.0 + x as f32 * 8.0, 5.0 + y as f32 * 8.0), 0.8, Color32::from_gray(190));
                    }
                }
                p.add(egui::Shape::line(
                    vec![r.min + vec2(7.0, 18.0), r.min + vec2(13.0, 10.0), r.min + vec2(19.0, 16.0), r.min + vec2(27.0, 8.0)],
                    EStroke::new(1.4, ACCENT),
                ));
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.label(egui::RichText::new("Pizarra").size(12.0).color(fg));
                    ui.label(egui::RichText::new("lo que se ve").size(10.5).color(dim));
                });
                if removable {
                    let x = ui.add(egui::Button::new(egui::RichText::new("×").size(14.0).color(dim)).frame(false));
                    if x.on_hover_text("No mandar la captura").clicked() {
                        removed = true;
                    }
                }
            });
        });
    removed
}
