//! «Pasar a limpio con IA» en la interfaz: elegir la zona, esperar a Claude
//! y aplicar lo que devuelva (la lógica está en `crate::cleanup`).
//!
//! 1. Botón de la barra (o menú) → modo «elegir zona»: se rodea a mano
//!    alzada (lazo) la parte del dibujo con el lápiz o el ratón. Un clic (o
//!    Intro) = todo lo que se ve en pantalla. Esc cancela. También se puede
//!    rodear directamente con un botón del lápiz que tenga la acción «Lazo:
//!    pasar a limpio con IA».
//! 2. Se prepara la imagen y Claude, en un hilo aparte, escribe el diagrama
//!    en el lenguaje de esquemas y lo compila con la herramienta `compilar`
//!    hasta que no tiene errores; la pizarra sigue funcionando mientras tanto
//!    y el aviso de arriba dice por qué intento va.
//! 3. El mejor programa válido se aplica en un solo paso de deshacer (⌘Z).

use super::*;
use crate::ai::{self, LogKind, Provider};
use crate::cleanup::{self, Request};
use crate::lazo;
use std::sync::mpsc;

#[derive(Default)]
pub(super) struct CleanupState {
    /// Esperando a que se elija la zona.
    picking: bool,
    /// Lazo en curso al elegir la zona (mundo).
    drag: Option<Vec<Pos2>>,
    /// Petición en marcha.
    running: Option<Running>,
    /// Terminal con lo que va pensando y haciendo Claude.
    term: Terminal,
}

/// El terminal de la IA: lo último que ha pasado, línea a línea.
#[derive(Default)]
struct Terminal {
    lines: Vec<(ai::LogKind, String)>,
    open: bool,
    /// Sigue llegando cosas.
    live: bool,
    t0: f64,
    /// Segundos que tardó (cuando termina).
    took: Option<f64>,
    /// Desplegado (si no, solo una píldora pequeña pegada al borde).
    expanded: bool,
}

struct Running {
    req: Request,
    cancel: ai::Cancel,
    /// Zona elegida: contorno cerrado (mundo) y sus triángulos (para la sombra).
    zone: Vec<Pos2>,
    fill: Vec<[usize; 3]>,
    rx: mpsc::Receiver<ai::LoopEvent>,
    /// Cuándo empezó.
    t0: f64,
    /// Último progreso («intento 2: 3 errores»).
    status: String,
    /// Dónde se apunta lo que pasa.
    log: Option<cleanup::Log>,
}

/// Ejemplo para `PIZARRA_DEMO_TERMINAL`.
fn demo_lines() -> Vec<(ai::LogKind, String)> {
    use ai::LogKind::*;
    vec![
        (Info, "Haiku 5.5 · esfuerzo medio · 2 imágenes".into()),
        (Info, "enviando el dibujo…".into()),
        (Info, "respuesta en 3.8 s · 4210 tokens de entrada, 612 de salida".into()),
        (Think, "Arriba a la izquierda pone «DMZ» sobre un contorno cerrado a mano (s0, s1): es una zona. En el centro, «FW» dentro de un círculo: el icono Firewall. A la derecha está escrito «Internet». La flecha s7-s8 va del firewall a Internet.".into()),
        (Program, "dmz = zona(\"DMZ\") @ s0 s1 s2-s6\nfw = icono(\"Firewall\", \"Firewall perimetral\") @ s18-s22\ninet = icono(\"Internet\", \"Internet\") @ s9-s17\ndmz -> fw : \"tráfico entrante\"\nfw -> inet : \"tráfico hacia Internet\" @ s7 s8  # la flecha dibujada\ntinta s23".into()),
        (Fail, "❌ 1 error y 0 avisos: corrígelos y vuelve a compilar el programa ENTERO.\n- línea 5, error: la etiqueta «tráfico hacia Internet» de fw → inet no cabe en la línea (120 px de largo): acórtala a 14 caracteres como mucho".into()),
        (Think, "La línea es corta: dejo la etiqueta en «a Internet».".into()),
        (Program, "dmz = zona(\"DMZ\") @ s0 s1 s2-s6\nfw = icono(\"Firewall\", \"Firewall perimetral\") @ s18-s22\ninet = icono(\"Internet\", \"Internet\") @ s9-s17\ndmz -> fw : \"tráfico entrante\"\nfw -> inet : \"a Internet\" @ s7 s8\ntinta s23".into()),
        (Ok, "✅ Compila sin errores (0 avisos).".into()),
    ]
}

impl Drop for Running {
    fn drop(&mut self) {
        self.cancel.stop();
    }
}

impl CleanupState {
    pub(super) fn picking(&self) -> bool {
        self.picking
    }
}

impl Pizarra {
    /// Botón «Pasar a limpio con IA».
    pub(super) fn start_cleanup(&mut self, now: f64) {
        if !self.cleanup_ready(now) {
            return;
        }
        self.popup = Popup::None;
        self.leave_selection();
        self.lasso.clear();
        self.cleanup.picking = true;
        self.cleanup.drag = None;
    }

    /// Lazo hecho con el botón del lápiz: va directo a Claude.
    pub(super) fn cleanup_with_lasso(&mut self, ctx: &egui::Context, zone: Vec<Pos2>, now: f64) {
        if self.cleanup_ready(now) {
            self.launch_cleanup(ctx, zone, now);
        }
    }

    /// Solo se necesita proveedor una vez descartada la conversión local.
    fn cleanup_ready(&mut self, now: f64) -> bool {
        if self.cleanup.running.is_some() {
            self.cleanup.term.open = true;
            self.flash("Conversión en curso. Puedes cancelarla en el terminal.", now);
            return false;
        }
        true
    }

    pub(super) fn invalidate_cleanup(&mut self, reason: &str) {
        self.cancel_cleanup_pick();
        if let Some(run) = self.cleanup.running.take() {
            run.cancel.stop();
            if let Some(log) = &run.log {
                log.append(&format!("\n## Resultado\n\n{reason}"));
            }
            self.cleanup.term = Terminal::default();
        }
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
        let visible = cleanup::rect_zone(Rect::from_min_max(self.to_world(origin, self.canvas_rect.min), self.to_world(origin, self.canvas_rect.max)));
        if enter {
            self.cancel_cleanup_pick();
            self.launch_cleanup(ctx, visible, now);
            return;
        }
        if r.drag_started_by(PointerButton::Primary) {
            if let Some(p) = r.interact_pointer_pos() {
                self.cleanup.drag = Some(vec![self.to_world(origin, p - r.drag_delta()), self.to_world(origin, p)]);
            }
        }
        if r.dragged_by(PointerButton::Primary) {
            if let Some(p) = r.interact_pointer_pos() {
                let (w, zoom) = (self.to_world(origin, p), self.zoom);
                if let Some(poly) = &mut self.cleanup.drag {
                    lazo::push_point(poly, w, zoom);
                }
            }
        }
        if r.drag_stopped() {
            if let Some(poly) = self.cleanup.drag.take() {
                self.cancel_cleanup_pick();
                // Un lazo minúsculo (o una raya) cuenta como clic: todo lo visible.
                let zone = if lazo::usable(&poly) { poly } else { visible };
                self.launch_cleanup(ctx, zone, now);
            }
        } else if r.clicked() {
            self.cancel_cleanup_pick();
            self.launch_cleanup(ctx, visible, now);
        }
    }

    fn launch_cleanup(&mut self, ctx: &egui::Context, zone: Vec<Pos2>, now: f64) {
        let px = 1.0 / self.zoom.max(1e-3);
        let color = self.color.to_array();
        let svg = self.ink.ai_svg;
        if let Some(native) = cleanup::local_program(&self.doc, &zone, px)
            && let Some(req) = cleanup::prepare_mode(&self.doc, &zone, color, px, false, svg)
            && let Some(program) = (if svg { cleanup::local_svg(&req) } else { Some(native) })
            && (if req.svg_size.is_some() {
                crate::svg::check(&program).is_ok()
            } else {
                crate::esquema::compile(&program, &req.ctx).errors() == 0
            })
        {
            self.finish_text_edit();
            self.finish_node_edit();
            self.checkpoint();
            match cleanup::apply(&mut self.doc, &req, &program) {
                Ok(_) => {
                    self.selected = if svg {
                        self.switch_tool(Tool::Select);
                        self.doc.items.len().checked_sub(1)
                    } else {
                        None
                    };
                    self.cleanup.term = Terminal::default();
                    self.flash("Dibujo reconocido en el dispositivo · sin enviar imágenes. ⌘Z para deshacer.", now);
                }
                Err(e) => {
                    self.undo.pop();
                    self.flash(e, now);
                }
            }
            return;
        }
        let prepared = if svg { cleanup::prepare_mode(&self.doc, &zone, color, px, true, true) } else { cleanup::prepare(&self.doc, &zone, color, px) };
        let Some(req) = prepared else {
            self.flash("En esa zona no hay nada dibujado a mano que pasar a limpio.", now);
            return;
        };
        if self.ink.ai_provider != Provider::Anthropic {
            self.flash("Para interpretar este dibujo, activa Anthropic (Claude).", now);
            self.open_ai_panel();
            return;
        }
        let Some(token) = ai::load_token(Provider::Anthropic) else {
            self.flash("Para interpretar este dibujo, guarda el token de Anthropic.", now);
            self.open_ai_panel();
            return;
        };
        let cancel = ai::Cancel::default();
        let c = ctx.clone();
        let model = if self.ink.ai_auto { &ai::CLAUDE_MODELS[0] } else { ai::claude_model(&self.ink.ai_claude_model) };
        // Registro de lo que se manda y de cada intento (Documentos/Pizarra/ia).
        let log = cleanup::Log::default_root().and_then(|root| cleanup::Log::create(&root, &req, model.name));
        let tool_log = log.clone();
        let mut attempts = 0;
        // El compilador corre en el hilo de la petición, con su propia copia del dibujo.
        let compile_ctx = req.ctx.clone();
        let svg_size = req.svg_size;
        let mut tool = ai::ToolSpec { name: cleanup::TOOL, description: cleanup::TOOL_DESCRIPTION, schema: cleanup::tool_schema() };
        if svg {
            tool.description = "Valida y coloca un dibujo SVG completo en la selección.";
            tool.schema["properties"]["programa"]["description"] = "Documento SVG completo, desde <svg hasta </svg>.".into();
        }
        let rx = ai::claude_tool_loop(
            token,
            model,
            req.system(),
            req.prompt.clone(),
            req.images(),
            tool,
            ai::Budget { strokes: req.ctx.strokes.len(), auto: self.ink.ai_auto, cancel: cancel.clone() },
            move |input| {
                let result = if svg_size.is_some() {
                    match crate::svg::check(input["programa"].as_str().unwrap_or_default()) {
                        Ok(_) => ai::Validation { feedback: "SVG válido.".into(), errors: 0, warnings: 0 },
                        Err(e) => ai::Validation { feedback: format!("- {e} Devuelve el SVG completo corregido."), errors: 1, warnings: 0 },
                    }
                } else {
                    cleanup::validate(input, &compile_ctx)
                };
                attempts += 1;
                if let Some(log) = &tool_log {
                    log.attempt(attempts, input, &result.feedback);
                }
                result
            },
            move || c.request_repaint(),
        );
        self.cleanup.term = Terminal { lines: Vec::new(), open: true, live: true, t0: now, took: None, expanded: false };
        let fill = crate::nodes::triangulate(&zone);
        self.cleanup.running = Some(Running { req, cancel, zone, fill, rx, t0: now, status: String::new(), log });
    }

    /// Cada frame: ¿ha llegado algo de Claude?
    pub(super) fn cleanup_tick(&mut self, ctx: &egui::Context, now: f64) {
        let Some(run) = &mut self.cleanup.running else { return };
        let res = loop {
            match run.rx.try_recv() {
                Ok(ai::LoopEvent::Progress(m)) => {
                    if !m.is_empty() {
                        run.status = m;
                    }
                }
                Ok(ai::LoopEvent::Log(kind, text)) => {
                    if kind == LogKind::Info
                        && let Some(log) = &run.log
                    {
                        log.append(&text);
                    }
                    self.cleanup.term.lines.push((kind, text));
                }
                Ok(ai::LoopEvent::Done(res)) => break res,
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(50));
                    return;
                }
                Err(mpsc::TryRecvError::Disconnected) => break Err("La petición a Claude se ha interrumpido.".into()),
            }
        };
        let Some(run) = self.cleanup.running.take() else { return };
        self.cleanup.term.live = false;
        self.cleanup.term.took = Some(now - run.t0);
        if let Some(log) = &run.log {
            log.append(&format!("Duración total: {:.2} s", now - run.t0));
        }
        let program =
            res.and_then(|input| input.get("programa").and_then(|v| v.as_str()).map(str::to_owned).ok_or_else(|| "respuesta sin programa".to_owned()));
        match program {
            Ok(program) => {
                if let Some(log) = &run.log {
                    log.append(&format!("\n## Programa elegido\n\n```\n{program}\n```"));
                }
                self.finish_text_edit();
                self.finish_node_edit();
                self.checkpoint();
                let applied = cleanup::apply(&mut self.doc, &run.req, &program);
                if let Some(log) = &run.log {
                    log.append(&match &applied {
                        Ok(_) if run.req.svg_size.is_some() => {
                            log.save_svg(&program);
                            "\n## Resultado\n\nSVG insertado.".into()
                        }
                        Ok(sum) => format!("\n## Resultado\n\n{}", sum.message()),
                        Err(e) => format!("\n## Resultado\n\nNo se aplicó: {e}"),
                    });
                }
                match applied {
                    Ok(_) if run.req.svg_size.is_some() => {
                        self.selected = self.doc.items.len().checked_sub(1);
                        self.switch_tool(Tool::Select);
                        let msg = "SVG insertado. Arrastra para mover o usa la esquina inferior derecha para cambiar el tamaño.";
                        self.cleanup.term.lines.push((ai::LogKind::Ok, msg.into()));
                        self.flash(msg, now);
                    }
                    Ok(sum) => {
                        self.leave_selection();
                        if sum.created() == 0 {
                            // Nada cambió: el paso de deshacer sobra.
                            self.undo.pop();
                        }
                        self.cleanup.term.lines.push((ai::LogKind::Ok, sum.message()));
                        self.flash(sum.message(), now);
                    }
                    Err(e) => {
                        self.undo.pop();
                        self.cleanup.term.lines.push((ai::LogKind::Fail, format!("No se aplicó: {e}")));
                        self.flash(format!("No se pudo pasar a limpio: {e}"), now);
                    }
                }
            }
            Err(e) => {
                if let Some(log) = &run.log {
                    log.append(&format!("\n## Resultado\n\nError: {e}"));
                }
                self.cleanup.term.lines.push((ai::LogKind::Fail, e.clone()));
                self.flash(format!("No se pudo pasar a limpio: {e}"), now);
            }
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
        let dark = g.dark;
        let phase = (now * 24.0) as f32;
        if self.cleanup.picking {
            painter.rect_filled(self.canvas_rect, 0.0, ACCENT.linear_multiply(0.04));
            if let Some(poly) = &self.cleanup.drag {
                let pts: Vec<Pos2> = poly.iter().map(|p| self.to_screen(origin, *p)).collect();
                super::lazo_ui::paint_outline(painter, &pts, &[], false, phase, dark);
            }
            banner("Pasar a limpio con IA · rodea el dibujo  ·  clic o Intro: todo lo visible  ·  Esc: cancelar");
        }
        if let Some(run) = &self.cleanup.running {
            // El contorno elegido, punteado y con su sombra, mientras se espera.
            let pts: Vec<Pos2> = run.zone.iter().map(|p| self.to_screen(origin, *p)).collect();
            super::lazo_ui::paint_outline(painter, &pts, &run.fill, true, phase, dark);
            let model = ai::claude_model(&self.ink.ai_claude_model).name;
            let status = if run.status.is_empty() { String::new() } else { format!(" · {}", run.status) };
            banner(&format!("Claude {model} está pasando a limpio el dibujo… {:.0} s{status}", now - run.t0));
            painter.ctx().request_repaint_after(std::time::Duration::from_millis(40));
        }
    }

    /// Terminal de la IA, abajo a la derecha: el razonamiento resumido de
    /// Claude, cada programa que escribe y lo que le contesta el compilador.
    /// Se queda abierto al terminar hasta que se cierra (punto rojo).
    pub(super) fn cleanup_terminal(&mut self, ctx: &egui::Context, now: f64) {
        // `PIZARRA_DEMO_TERMINAL=1`: se abre con un ejemplo (para verlo sin
        // gastar saldo).
        static DEMO: std::sync::Once = std::sync::Once::new();
        if std::env::var_os("PIZARRA_DEMO_TERMINAL").is_some() && !DEMO.is_completed() {
            DEMO.call_once(|| {});
            self.cleanup.term = Terminal { lines: demo_lines(), open: true, live: true, t0: now - 7.0, took: None, expanded: false };
        }
        if !self.cleanup.term.open {
            return;
        }
        // Plegado y al terminar: se cierra solo a los 3 s.
        if let Some(took) = self.cleanup.term.took {
            if !self.cleanup.term.expanded && now - (self.cleanup.term.t0 + took) > 3.0 {
                self.cleanup.term.open = false;
                return;
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
        const W: f32 = 320.0;
        const H: f32 = 170.0;
        let bg = Color32::from_rgba_unmultiplied(13, 15, 20, 238);
        let dim = Color32::from_rgb(110, 118, 132);
        let mono = |size: f32| FontId::monospace(size);
        // Pegado al borde derecho, por encima de la barra de abajo.
        let at = pos2(self.canvas_rect.max.x - 6.0 - self.chat_inset(), self.canvas_rect.max.y - 72.0);
        let (mut close, mut cancel, mut toggle) = (false, false, false);
        let term = &self.cleanup.term;
        let running = self.cleanup.running.is_some();
        let (status, status_c) = match term.took {
            Some(t) => (format!("✓ {t:.0} s"), Color32::from_rgb(63, 185, 80)),
            None => {
                let spin = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"][(now * 12.0) as usize % 10];
                (format!("{spin} {:.0} s", now - term.t0), Color32::from_rgb(121, 192, 255))
            }
        };
        egui::Area::new(egui::Id::unique("ia-terminal")).pivot(Align2::RIGHT_BOTTOM).fixed_pos(at).order(egui::Order::Foreground).show(ctx, |ui| {
            egui::Frame::NONE
                .fill(bg)
                .stroke(EStroke::new(1.0, Color32::from_white_alpha(22)))
                .corner_radius(if term.expanded { 10.0 } else { 14.0 })
                .shadow(egui::epaint::Shadow { offset: [0, 6], blur: 18, spread: 0, color: Color32::from_black_alpha(90) })
                .inner_margin(egui::Margin { left: 10, right: 8, top: 5, bottom: 5 })
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
                    // Línea de estado: siempre visible (es la píldora plegada).
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(&status).font(mono(10.5)).color(status_c));
                        if !term.expanded {
                            // Lo último que ha pasado, en una línea.
                            let last = term
                                .lines
                                .iter()
                                .rev()
                                .find(|(k, _)| *k != LogKind::Program)
                                .map(|(_, t)| t.trim_start_matches(['✅', '❌']).trim().lines().next().unwrap_or("").to_owned())
                                .unwrap_or_else(|| "Claude está mirando el dibujo…".into());
                            let short: String = if last.chars().count() > 38 { last.chars().take(37).chain(['…']).collect() } else { last };
                            ui.label(egui::RichText::new(short).font(mono(10.5)).color(dim));
                        } else {
                            ui.label(egui::RichText::new("claude · pasar a limpio").font(mono(10.5)).color(dim));
                        }
                        if running && ui.add(egui::Button::new(egui::RichText::new("Cancelar").font(mono(10.0))).small()).clicked() {
                            cancel = true;
                        }
                        let arrow = if term.expanded { "▾" } else { "▸" };
                        if ui.add(egui::Button::new(egui::RichText::new(arrow).font(mono(11.0)).color(dim)).frame(false)).on_hover_text("Ver el detalle").clicked() {
                            toggle = true;
                        }
                        if ui.add(egui::Button::new(egui::RichText::new("×").font(mono(12.0)).color(dim)).frame(false)).on_hover_text("Cerrar").clicked() {
                            close = true;
                        }
                    });
                    if term.expanded {
                        ui.painter().hline(ui.min_rect().x_range(), ui.min_rect().bottom() + 2.0, EStroke::new(1.0, Color32::from_white_alpha(14)));
                        ui.add_space(3.0);
                        egui::ScrollArea::vertical().max_height(H).auto_shrink([false, false]).stick_to_bottom(true).show(ui, |ui| {
                            ui.set_width(W);
                            for (kind, text) in &term.lines {
                                Self::terminal_line(ui, *kind, text);
                            }
                            if term.live && (now * 2.0) as i64 % 2 == 0 {
                                ui.label(egui::RichText::new("▍").font(mono(10.5)).color(Color32::from_rgb(121, 192, 255)));
                            }
                        });
                    }
                });
        });
        if toggle {
            self.cleanup.term.expanded = !self.cleanup.term.expanded;
        }
        if cancel {
            self.invalidate_cleanup("Cancelado por el usuario.");
            self.flash("Conversión cancelada.", now);
        }
        if close {
            self.cleanup.term.open = false;
        }
        if self.cleanup.term.live {
            ctx.request_repaint_after(std::time::Duration::from_millis(80));
        }
    }

    /// Una entrada del terminal, con su marca y su color.
    fn terminal_line(ui: &mut egui::Ui, kind: ai::LogKind, text: &str) {
        use egui::text::{LayoutJob, TextFormat};
        let font = FontId::monospace(10.5);
        let (mark, mark_c, text_c, italic) = match kind {
            LogKind::Info => ("›", Color32::from_rgb(95, 102, 115), Color32::from_rgb(120, 128, 142), false),
            LogKind::Think => ("∴", Color32::from_rgb(188, 140, 255), Color32::from_rgb(170, 174, 190), true),
            LogKind::Say => ("●", Color32::from_rgb(230, 232, 236), Color32::from_rgb(230, 232, 236), false),
            LogKind::Program => ("$", Color32::from_rgb(126, 231, 135), Color32::from_rgb(121, 192, 255), false),
            LogKind::Ok => ("✓", Color32::from_rgb(63, 185, 80), Color32::from_rgb(140, 220, 150), false),
            LogKind::Fail => ("✗", Color32::from_rgb(248, 81, 73), Color32::from_rgb(255, 161, 152), false),
        };
        if kind == LogKind::Program {
            // El programa, como un bloque de código.
            let mut job = LayoutJob::default();
            job.append("$ ", 0.0, TextFormat::simple(font.clone(), mark_c));
            job.append("compilar", 0.0, TextFormat::simple(font.clone(), Color32::from_rgb(230, 232, 236)));
            ui.label(job);
            egui::Frame::NONE.fill(Color32::from_rgb(22, 27, 34)).corner_radius(6.0).inner_margin(egui::Margin::symmetric(8, 6)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let mut job = LayoutJob::default();
                for line in text.lines() {
                    let (code, comment) = match line.find('#') {
                        Some(i) => (&line[..i], &line[i..]),
                        None => (line, ""),
                    };
                    // El nombre antes de «=» resalta.
                    if let Some(eq) = code.find(" = ") {
                        job.append(&code[..eq], 0.0, TextFormat::simple(font.clone(), Color32::from_rgb(255, 166, 87)));
                        job.append(&code[eq..], 0.0, TextFormat::simple(font.clone(), text_c));
                    } else {
                        job.append(code, 0.0, TextFormat::simple(font.clone(), text_c));
                    }
                    job.append(comment, 0.0, TextFormat::simple(font.clone(), Color32::from_rgb(95, 102, 115)));
                    job.append("\n", 0.0, TextFormat::simple(font.clone(), text_c));
                }
                ui.add(egui::Label::new(job).wrap());
            });
            return;
        }
        // La marca ya la pone el terminal: fuera los ✅/❌ del compilador.
        let text = text.trim_start_matches(['✅', '❌']).trim_start();
        let mut job = LayoutJob::default();
        job.append(mark, 0.0, TextFormat::simple(font.clone(), mark_c));
        job.append(" ", 0.0, TextFormat::simple(font.clone(), text_c));
        job.append(text, 0.0, TextFormat { font_id: font, color: text_c, italics: italic, ..Default::default() });
        ui.add(egui::Label::new(job).wrap());
    }
}
