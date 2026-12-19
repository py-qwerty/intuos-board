//! «Pasar a limpio con IA» en la interfaz: elegir la zona, esperar a Claude
//! y aplicar lo que devuelva (la lógica está en `crate::cleanup`).
//!
//! 1. Botón de la barra (o menú) → modo «elegir zona»: se arrastra un
//!    rectángulo sobre el dibujo con el lápiz o el ratón. Un clic (o Intro)
//!    = todo lo que se ve en pantalla. Esc cancela.
//! 2. Se prepara la imagen y se pregunta a Claude en un hilo aparte; la
//!    pizarra sigue funcionando mientras tanto.
//! 3. Al llegar la respuesta se aplica en un solo paso de deshacer (⌘Z).

use super::*;
use crate::ai::{self, Provider};
use crate::cleanup::{self, Request};
use std::sync::mpsc;

#[derive(Default)]
pub(super) struct CleanupState {
    /// Esperando a que se elija la zona.
    picking: bool,
    /// Arrastre en curso al elegir la zona (pantalla).
    drag: Option<(Pos2, Pos2)>,
    /// Petición en marcha: lo enviado, la zona (mundo), el canal y cuándo empezó.
    running: Option<(Request, Rect, mpsc::Receiver<Result<String, String>>, f64)>,
}

impl CleanupState {
    pub(super) fn picking(&self) -> bool {
        self.picking
    }
}

impl Pizarra {
    /// Botón «Pasar a limpio con IA».
    pub(super) fn start_cleanup(&mut self, now: f64) {
        if self.cleanup.running.is_some() {
            self.flash("Ya hay un dibujo pasándose a limpio: espera a que termine.", now);
            return;
        }
        if self.ink.ai_provider != Provider::Anthropic {
            self.flash("De momento «Pasar a limpio» solo funciona con Anthropic (Claude): actívalo en «IA: proveedor y token…».", now);
            self.open_ai_panel();
            return;
        }
        if ai::load_token(Provider::Anthropic).is_none() {
            self.flash("Primero guarda tu token de Anthropic.", now);
            self.open_ai_panel();
            return;
        }
        self.popup = Popup::None;
        self.selected = None;
        self.cleanup.picking = true;
        self.cleanup.drag = None;
    }

    fn cancel_cleanup_pick(&mut self) {
        self.cleanup.picking = false;
        self.cleanup.drag = None;
    }

    /// Entrada del lienzo mientras se elige la zona (sustituye a la herramienta).
    pub(super) fn cleanup_input(&mut self, ctx: &egui::Context, r: &egui::Response, origin: Pos2, now: f64) {
        ctx.set_cursor_icon(CursorIcon::Crosshair);
        let (esc, enter) = ctx.input(|i| (i.key_pressed(Key::Escape), i.key_pressed(Key::Enter)));
        if esc {
            self.cancel_cleanup_pick();
            return;
        }
        let visible = Rect::from_min_max(self.to_world(origin, self.canvas_rect.min), self.to_world(origin, self.canvas_rect.max));
        if enter {
            self.cancel_cleanup_pick();
            self.launch_cleanup(ctx, visible, now);
            return;
        }
        if r.drag_started_by(PointerButton::Primary) {
            if let Some(p) = r.interact_pointer_pos() {
                self.cleanup.drag = Some((p - r.drag_delta(), p));
            }
        }
        if let (Some((a, _)), Some(p)) = (self.cleanup.drag, r.interact_pointer_pos()) {
            if r.dragged_by(PointerButton::Primary) {
                self.cleanup.drag = Some((a, p));
            }
        }
        if r.drag_stopped() {
            if let Some((a, b)) = self.cleanup.drag.take() {
                let zone = Rect::from_two_pos(self.to_world(origin, a), self.to_world(origin, b));
                self.cancel_cleanup_pick();
                // Un arrastre minúsculo cuenta como clic: todo lo visible.
                let zone = if (b - a).length() < 12.0 { visible } else { zone };
                self.launch_cleanup(ctx, zone, now);
            }
        } else if r.clicked() {
            self.cancel_cleanup_pick();
            self.launch_cleanup(ctx, visible, now);
        }
    }

    fn launch_cleanup(&mut self, ctx: &egui::Context, zone: Rect, now: f64) {
        let Some(token) = ai::load_token(Provider::Anthropic) else {
            self.flash("No encuentro el token de Anthropic.", now);
            return;
        };
        let Some(req) = cleanup::prepare(&self.doc, zone) else {
            self.flash("En esa zona no hay nada dibujado a mano que pasar a limpio.", now);
            return;
        };
        let c = ctx.clone();
        let model = ai::claude_model(&self.ink.ai_claude_model);
        let rx = ai::ask_claude_json(token, model, cleanup::SYSTEM.to_owned(), req.prompt.clone(), req.png.clone(), cleanup::schema(), move || {
            c.request_repaint()
        });
        self.cleanup.running = Some((req, zone, rx, now));
    }

    /// Cada frame: ¿ha llegado la respuesta?
    pub(super) fn cleanup_tick(&mut self, ctx: &egui::Context, now: f64) {
        let Some((_, _, rx, _)) = &self.cleanup.running else { return };
        let res = match rx.try_recv() {
            Ok(res) => res,
            Err(mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(50));
                return;
            }
            Err(mpsc::TryRecvError::Disconnected) => Err("La petición a Claude se ha interrumpido.".into()),
        };
        let Some((req, _, _, _)) = self.cleanup.running.take() else { return };
        match res.and_then(|json| cleanup::parse(&json)) {
            Ok(plan) => {
                self.finish_text_edit();
                self.finish_node_edit();
                self.checkpoint();
                let px = 1.0 / self.zoom.max(1e-3);
                let sum = cleanup::apply(&mut self.doc, &req, &plan, self.color.to_array(), px);
                self.selected = None;
                if sum.nodes + sum.edges + sum.texts + sum.shapes == 0 {
                    // Nada cambió: el paso de deshacer sobra.
                    self.undo.pop();
                }
                self.flash(sum.message(), now);
            }
            Err(e) => self.flash(format!("No se pudo pasar a limpio: {e}"), now),
        }
    }

    /// Lo que se ve encima del lienzo: el rectángulo que se está eligiendo,
    /// la zona que está mirando Claude y los avisos.
    pub(super) fn paint_cleanup_overlay(&self, painter: &egui::Painter, origin: Pos2, now: f64) {
        let g = self.glass();
        let top = self.canvas_rect.center_top() + vec2(0.0, 64.0);
        let banner = |text: &str| {
            let w = painter.layout_no_wrap(text.to_owned(), FontId::proportional(12.0), g.fg()).size().x + 24.0 + 14.0;
            theme::chip(painter, pos2(top.x - w / 2.0, top.y), text, g, Some(ACCENT));
        };
        if self.cleanup.picking {
            painter.rect_filled(self.canvas_rect, 0.0, ACCENT.linear_multiply(0.04));
            if let Some((a, b)) = self.cleanup.drag {
                let r = Rect::from_two_pos(a, b);
                painter.rect_filled(r, 6.0, ACCENT.linear_multiply(0.1));
                painter.rect_stroke(r, 6.0, EStroke::new(1.5, ACCENT), egui::StrokeKind::Middle);
            }
            banner("Pasar a limpio con IA · arrastra sobre el dibujo  ·  clic o Intro: todo lo visible  ·  Esc: cancelar");
        }
        if let Some((_, zone, _, t0)) = &self.cleanup.running {
            let r = Rect::from_min_max(self.to_screen(origin, zone.min), self.to_screen(origin, zone.max)).intersect(self.canvas_rect);
            // Borde que «respira» mientras se espera.
            let a = 0.45 + 0.35 * ((now - t0) * 3.0).sin() as f32;
            painter.rect_stroke(r, 8.0, EStroke::new(2.0, ACCENT.linear_multiply(a)), egui::StrokeKind::Middle);
            let model = ai::claude_model(&self.ink.ai_claude_model).name;
            banner(&format!("Claude {model} está pasando a limpio el dibujo… {:.0} s", now - t0));
        }
    }
}
