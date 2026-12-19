//! Ventana «IA»: elegir proveedor (Anthropic u OpenAI) y meter su token.
//!
//! El token se guarda en el Llavero (ver `crate::ai`); aquí solo se enseña
//! enmascarado. El Llavero se lee al abrir la ventana, no al arrancar, para
//! que macOS no pida permiso si no se usa la IA.

use super::*;
use crate::ai::{self, CheckResult, Provider};
use std::sync::mpsc;

#[derive(Default)]
pub(super) struct AiPanel {
    /// Token guardado de cada proveedor (orden de `Provider::ALL`), ya leído del Llavero.
    saved: [Option<String>; 2],
    /// Lo que se está escribiendo/pegando.
    input: String,
    /// Enseñar el token en claro mientras se escribe.
    reveal: bool,
    /// Mensaje para el usuario: texto y si es bueno (verde) o malo (rojo).
    msg: Option<(String, bool)>,
    /// Comprobación en marcha (y de qué proveedor).
    checking: Option<(Provider, mpsc::Receiver<CheckResult>)>,
}

fn idx(p: Provider) -> usize {
    Provider::ALL.iter().position(|&q| q == p).unwrap_or(0)
}

impl Pizarra {
    pub(super) fn open_ai_panel(&mut self) {
        let mut panel = AiPanel::default();
        for p in Provider::ALL {
            panel.saved[idx(p)] = ai::load_token(p);
        }
        self.ai = panel;
        self.popup = Popup::Ai;
    }

    fn ai_start_check(&mut self, ctx: &egui::Context, p: Provider, token: String) {
        let ctx = ctx.clone();
        let rx = ai::check(p, token, move || ctx.request_repaint());
        self.ai.checking = Some((p, rx));
        self.ai.msg = None;
    }

    fn ai_save(&mut self, ctx: &egui::Context) {
        let p = self.ink.ai_provider;
        let token = ai::clean(&self.ai.input);
        if let Some(problem) = ai::format_problem(p, &token) {
            self.ai.msg = Some((problem, false));
            return;
        }
        match ai::save_token(p, &token) {
            Ok(()) => {
                self.ai.saved[idx(p)] = Some(token.clone());
                self.ai.input.clear();
                self.ai.reveal = false;
                // Recién guardado: se comprueba solo.
                self.ai_start_check(ctx, p, token);
            }
            Err(e) => self.ai.msg = Some((e, false)),
        }
    }

    pub(super) fn ai_popup(&mut self, ctx: &egui::Context) {
        // ¿Ha terminado la comprobación?
        if let Some((_, rx)) = &self.ai.checking {
            match rx.try_recv() {
                Ok(res) => {
                    self.ai.msg = Some(match res {
                        Ok(t) => (t, true),
                        Err(t) => (t, false),
                    });
                    self.ai.checking = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.ai.msg = Some(("La comprobación se ha interrumpido.".into(), false));
                    self.ai.checking = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }

        let g = self.glass();
        let green = Color32::from_rgb(48, 209, 88);
        let red = Color32::from_rgb(255, 69, 58);
        let mut close = false;
        let mut save = false;
        let mut check: Option<String> = None;
        let mut delete = false;
        let mut choose: Option<Provider> = None;
        let mut model: Option<&'static str> = None;
        let active = self.ink.ai_provider;
        let busy = self.ai.checking.is_some();

        egui::Area::new(egui::Id::unique("ai-popup")).order(egui::Order::Foreground).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0)).show(ctx, |ui| {
            let solid = if g.dark { Color32::from_rgb(30, 32, 38) } else { Color32::from_rgb(248, 248, 250) };
            g.frame().fill(solid).inner_margin(egui::Margin::same(18)).show(ui, |ui| {
                ui.set_width(520.0);
                ui.horizontal(|ui| {
                    ui.set_min_height(30.0);
                    ui.label(egui::RichText::new("Inteligencia artificial").size(17.0).strong().color(g.fg()));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if g.text_button(ui, "Cerrar").clicked() {
                            close = true;
                        }
                    });
                });
                ui.label(
                    egui::RichText::new(
                        "Elige el proveedor y pega su token. Puedes guardar los dos; las funciones de IA \
                             usarán el que esté activo. El token se guarda en el Llavero del sistema, nunca en tus proyectos.",
                    )
                    .size(12.5)
                    .color(g.dim()),
                );
                ui.add_space(12.0);

                // Proveedores: tarjeta por proveedor, con su estado.
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    for p in Provider::ALL {
                        let on = p == active;
                        let (r, resp) = ui.allocate_exact_size(vec2(255.0, 62.0), Sense::click());
                        let fill = if on {
                            ACCENT.linear_multiply(0.22)
                        } else if resp.hovered() {
                            g.dim().linear_multiply(0.18)
                        } else {
                            g.dim().linear_multiply(0.1)
                        };
                        ui.painter().rect_filled(r, 12.0, fill);
                        if on {
                            ui.painter().rect_stroke(r, 12.0, EStroke::new(1.5, ACCENT), egui::StrokeKind::Inside);
                        }
                        ui.painter().text(r.left_top() + vec2(14.0, 18.0), Align2::LEFT_CENTER, p.name(), FontId::proportional(14.5), g.fg());
                        let (sub, col) = match &self.ai.saved[idx(p)] {
                            Some(t) => (format!("✓ token guardado  {}", ai::mask(t)), green),
                            None => ("sin token".to_owned(), g.dim()),
                        };
                        ui.painter().text(r.left_top() + vec2(14.0, 42.0), Align2::LEFT_CENTER, sub, FontId::proportional(12.0), col);
                        if on {
                            ui.painter().text(r.right_top() + vec2(-14.0, 18.0), Align2::RIGHT_CENTER, "activo", FontId::proportional(11.5), ACCENT);
                        }
                        if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() && !on {
                            choose = Some(p);
                        }
                    }
                });
                ui.add_space(14.0);

                // Token del proveedor activo.
                let has = self.ai.saved[idx(active)].is_some();
                let title = if has { format!("Cambiar el token de {}", active.name()) } else { format!("Token de {}", active.name()) };
                ui.label(egui::RichText::new(title).size(12.5).color(g.dim()));
                ui.horizontal(|ui| {
                    let te = ui.add(
                        egui::TextEdit::singleline(&mut self.ai.input)
                            .password(!self.ai.reveal)
                            .desired_width(390.0)
                            .margin(egui::Margin::symmetric(8, 6))
                            .hint_text(format!("{}…", active.key_prefix())),
                    );
                    if te.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        save = true;
                    }
                    let eye = if self.ai.reveal { "Ocultar" } else { "Mostrar" };
                    if g.text_button(ui, eye).clicked() {
                        self.ai.reveal = !self.ai.reveal;
                    }
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let typed = !self.ai.input.trim().is_empty();
                    if ui.add_enabled(typed && !busy, egui::Button::new("Guardar")).clicked() {
                        save = true;
                    }
                    // Comprobar lo escrito o, si no hay nada, el guardado.
                    let to_check = if typed { Some(ai::clean(&self.ai.input)) } else { self.ai.saved[idx(active)].clone() };
                    if ui.add_enabled(to_check.is_some() && !busy, egui::Button::new("Comprobar")).clicked() {
                        check = to_check;
                    }
                    if has && ui.add_enabled(!busy, egui::Button::new("Borrar token")).clicked() {
                        delete = true;
                    }
                    if busy {
                        ui.add(egui::Spinner::new().size(14.0));
                        ui.label(egui::RichText::new("Comprobando…").color(g.dim()));
                    }
                });
                if let Some((m, ok)) = &self.ai.msg {
                    ui.add_space(8.0);
                    ui.label(egui::RichText::new(m).color(if *ok { green } else { red }));
                }
                // Modelo de Claude.
                if active == Provider::Anthropic {
                    ui.add_space(14.0);
                    ui.label("Pasar a limpio");
                    ui.horizontal(|ui| {
                        let vector = ui.selectable_value(&mut self.ink.ai_svg, true, "SVG · una imagen vectorial");
                        let editable = ui.selectable_value(&mut self.ink.ai_svg, false, "Esquema · elementos editables");
                        if vector.changed() || editable.changed() {
                            self.ink.save();
                        }
                    });
                    ui.label(egui::RichText::new("Modelo de Claude").size(12.5).color(g.dim()));
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        if ui.selectable_label(self.ink.ai_auto, "Automático").clicked() {
                            model = Some("auto");
                        }
                        for m in &ai::CLAUDE_MODELS {
                            let on = !self.ink.ai_auto && ai::claude_model(&self.ink.ai_claude_model).id == m.id;
                            if ui
                                .selectable_label(on, m.name)
                                .on_hover_text(format!("{}\n{} por millón de tokens (entrada / salida)", m.note, m.price))
                                .clicked()
                                && !on
                            {
                                model = Some(m.id);
                            }
                        }
                    });
                    if self.ink.ai_auto {
                        ui.label("Empieza con Haiku y usa Sonnet (20 veces más caro por token) si se atasca sin solución válida.");
                    } else {
                        let m = ai::claude_model(&self.ink.ai_claude_model);
                        ui.label(egui::RichText::new(format!("{} · {} por millón de tokens", m.note, m.price)).size(12.0).color(g.dim()));
                    }
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.label(egui::RichText::new("¿No tienes token? Créalo en").size(12.0).color(g.dim()));
                    ui.hyperlink_to(egui::RichText::new(active.keys_url().trim_start_matches("https://")).size(12.0), active.keys_url());
                });
            });
        });

        if let Some(p) = choose {
            self.ink.ai_provider = p;
            self.ink.save();
            self.ai.input.clear();
            self.ai.reveal = false;
            self.ai.msg = None;
        }
        if let Some(id) = model {
            self.ink.ai_auto = id == "auto";
            self.ink.ai_claude_model = ai::claude_model(id).id.to_owned();
            self.ink.save();
        }
        if save {
            self.ai_save(ctx);
        } else if let Some(token) = check {
            match ai::format_problem(active, &token) {
                Some(problem) => self.ai.msg = Some((problem, false)),
                None => self.ai_start_check(ctx, active, token),
            }
        }
        if delete {
            match ai::delete_token(active) {
                Ok(()) => {
                    self.ai.saved[idx(active)] = None;
                    self.ai.msg = Some((format!("Token de {} borrado del Llavero.", active.name()), true));
                }
                Err(e) => self.ai.msg = Some((e, false)),
            }
        }
        if close {
            self.popup = Popup::None;
        }
    }
}
