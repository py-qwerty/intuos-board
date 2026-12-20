//! Detector guiado de los botones de la tableta.
//!
//! La Intuos manda los botones por la interfaz del táctil (if1), en un
//! mensaje con id 0x80: el byte siguiente lleva un bit por botón. Aquí se
//! pide pulsar los botones de uno en uno para saber qué bit es cada uno, y
//! se guarda todo lo que llega en un archivo de captura por si algún botón
//! viaja por otro sitio.

use super::*;
use std::time::Instant;

#[derive(Default)]
pub(super) struct ButtonDetector {
    /// Botón que se está esperando (0..4); 4 = terminado.
    step: usize,
    /// Bit (máscara) registrado para cada botón.
    found: [u8; 4],
    /// Se registró una pulsación y se espera a que se suelte.
    waiting_release: bool,
    /// Cuándo empezó a esperarse el botón actual.
    since: Option<Instant>,
    /// Aviso para el usuario (p. ej. "ese botón ya estaba").
    note: String,
    /// Dónde se guardó la captura.
    saved: Option<PathBuf>,
}

impl Pizarra {
    pub(super) fn start_button_detector(&mut self) {
        self.btn = ButtonDetector { since: Some(Instant::now()), ..Default::default() };
        self.touch.capture = Some(Vec::new());
        self.popup = Popup::Buttons;
    }

    /// Avanza el detector con el estado actual de los botones.
    fn detector_step(&mut self) {
        let b = self.touch.buttons;
        let d = &mut self.btn;
        if d.step >= 4 {
            return;
        }
        if !d.waiting_release && b != 0 {
            if let Some(i) = d.found[..d.step].iter().position(|&m| m == b) {
                d.note = format!("Ese es el botón {} otra vez: pulsa uno distinto.", i + 1);
            } else if b.count_ones() > 1 {
                d.note = "Llegan varios botones a la vez: pulsa solo uno.".into();
            } else {
                d.found[d.step] = b;
                d.note.clear();
            }
            d.waiting_release = true;
        } else if d.waiting_release && b == 0 {
            d.waiting_release = false;
            if d.found[d.step] != 0 {
                d.step += 1;
                d.since = Some(Instant::now());
            }
        }
    }

    /// Guarda el resultado en los ajustes y la captura en un archivo.
    pub(super) fn finish_detector(&mut self) {
        self.ink.tablet_buttons = self.btn.found;
        self.ink.save();
        let cap = self.touch.capture.take().unwrap_or_default();
        let t0 = cap.first().map(|c| c.0);
        let mut txt = String::from("# Captura del detector de botones (interfaz táctil if1)\n");
        txt.push_str(&format!("# Resultado: {:?} (bit de cada botón, en orden)\n", self.btn.found.map(|m| format!("0x{m:02x}"))));
        for (t, raw) in &cap {
            let ms = t0.map_or(0, |t0| t.duration_since(t0).as_millis());
            let hex: Vec<String> = raw.iter().take(24).map(|b| format!("{b:02x}")).collect();
            txt.push_str(&format!("{ms:>7} ms  {}\n", hex.join(" ")));
        }
        if let Some(p) = dirs::document_dir().map(|d| d.join("Pizarra").join("captura-botones.txt")) {
            if std::fs::write(&p, txt).is_ok() {
                self.btn.saved = Some(p);
            }
        }
    }

    pub(super) fn buttons_popup(&mut self, ctx: &egui::Context) {
        self.detector_step();
        let done = self.btn.step >= 4;
        if done && self.touch.capture.is_some() {
            self.finish_detector();
        }
        ctx.request_repaint_after(super::TICK);
        let g = self.glass();
        let mut close = false;
        let mut restart = false;
        egui::Area::new(egui::Id::unique("buttons-popup"))
            .order(egui::Order::Foreground)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(ctx, |ui| {
                let solid = if g.dark { Color32::from_rgb(30, 32, 38) } else { Color32::from_rgb(248, 248, 250) };
                g.frame().fill(solid).inner_margin(egui::Margin::same(18)).show(ui, |ui| {
                    ui.set_width(560.0);
                    ui.horizontal(|ui| {
                        ui.set_min_height(30.0);
                        ui.label(egui::RichText::new("Detectar botones de la tableta").size(17.0).strong().color(g.fg()));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if g.text_button(ui, "Cerrar").clicked() {
                                close = true;
                            }
                            if g.text_button(ui, "Repetir").clicked() {
                                restart = true;
                            }
                        });
                    });
                    ui.add_space(6.0);
                    let msg = if done {
                        "¡Listo! Ya sé qué es cada botón. Cuéntame qué quieres que haga cada uno.".to_owned()
                    } else if self.btn.waiting_release {
                        "Registrado. Suelta el botón…".to_owned()
                    } else {
                        format!(
                            "Pulsa el botón {} y suéltalo. Ve en orden: empieza por el de más arriba (o el de más a la izquierda).",
                            self.btn.step + 1
                        )
                    };
                    ui.label(egui::RichText::new(msg).size(14.0).color(g.fg()));
                    if !self.btn.note.is_empty() {
                        ui.label(egui::RichText::new(&self.btn.note).color(Color32::from_rgb(230, 140, 20)));
                    }
                    ui.add_space(10.0);

                    // Los 4 botones, con el bit que se les ha asignado.
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        for i in 0..4 {
                            let (r, _) = ui.allocate_exact_size(vec2(124.0, 64.0), Sense::hover());
                            let m = self.btn.found[i];
                            let current = i == self.btn.step && !done;
                            let pressed = m != 0 && self.touch.buttons & m != 0;
                            let fill = if pressed {
                                ACCENT
                            } else if current {
                                ACCENT.linear_multiply(0.2)
                            } else {
                                g.dim().linear_multiply(0.12)
                            };
                            ui.painter().rect_filled(r, 12.0, fill);
                            let fg = if pressed { Color32::WHITE } else { g.fg() };
                            ui.painter().text(r.center() - vec2(0.0, 10.0), Align2::CENTER_CENTER, format!("Botón {}", i + 1), FontId::proportional(14.0), fg);
                            let sub = if m != 0 { format!("bit 0x{m:02x}") } else if current { "pulsa ahora".into() } else { "—".into() };
                            ui.painter().text(r.center() + vec2(0.0, 12.0), Align2::CENTER_CENTER, sub, FontId::monospace(11.5), if pressed { Color32::WHITE } else { g.dim() });
                        }
                    });
                    ui.add_space(10.0);

                    // Lo que llega ahora mismo, en crudo.
                    ui.label(egui::RichText::new("En directo").size(12.0).color(g.dim()));
                    ui.horizontal(|ui| {
                        for bit in 0..8 {
                            let on = self.touch.buttons & (1 << bit) != 0;
                            let (r, _) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::hover());
                            ui.painter().circle_filled(r.center(), 8.0, if on { Color32::from_rgb(255, 176, 0) } else { g.dim().linear_multiply(0.25) });
                            ui.painter().text(r.center(), Align2::CENTER_CENTER, format!("{bit}"), FontId::monospace(10.0), g.fg());
                        }
                        ui.label(egui::RichText::new(format!("  byte de botones: 0x{:02x}", self.touch.buttons)).monospace().color(g.fg()));
                    });
                    let n = self.touch.capture.as_ref().map_or(0, |c| c.len());
                    if let Some(cap) = &self.touch.capture {
                        for (_, raw) in cap.iter().rev().take(5) {
                            let hex: Vec<String> = raw.iter().take(16).map(|b| format!("{b:02x}")).collect();
                            ui.label(egui::RichText::new(hex.join(" ")).monospace().size(11.0).color(g.dim()));
                        }
                    }
                    let waiting = self.btn.since.map_or(0.0, |t| t.elapsed().as_secs_f32());
                    if !done && n == 0 && waiting > 8.0 {
                        ui.add_space(6.0);
                        ui.label(
                            egui::RichText::new(
                                "No llega nada al pulsar. Puede que ese botón vaya por otra interfaz: cierra el detector \
                                 (se guarda la captura) y dímelo, que lo miramos.",
                            )
                            .color(Color32::from_rgb(230, 140, 20)),
                        );
                    }
                    if let Some(p) = &self.btn.saved {
                        ui.add_space(6.0);
                        ui.label(egui::RichText::new(format!("Captura guardada en {}", p.display())).size(11.0).color(g.dim()));
                    }
                });
            });
        if restart {
            self.start_button_detector();
        }
        if close {
            if self.touch.capture.is_some() {
                self.finish_detector();
            }
            self.popup = Popup::None;
        }
    }
}
