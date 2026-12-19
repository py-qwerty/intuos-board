//! La parte de la interfaz de las formas: la herramienta «Formas» (arrastrar
//! para crear una figura), su selector, y el reloj de la forma automática.
//!
//! La geometría y el reconocimiento están en `shapes.rs` (sin interfaz, con
//! tests). Esto es un submódulo de `app` para poder usar los campos privados
//! de `Pizarra` sin engordar `app.rs`.

use super::*;
use crate::shapes::{self, Hold, Mods, ShapeKind};

/// Estado de las formas que vive en `Pizarra`.
#[derive(Default)]
pub(super) struct ShapesUi {
    /// Figura que se está arrastrando con la herramienta «Formas».
    drag: Option<ShapeDrag>,
    /// Reloj de «el lápiz lleva un rato quieto» para la forma automática.
    hold: Hold,
}

/// Arrastre en curso. Los puntos están en coordenadas del mundo: si el lienzo
/// se mueve a mitad (gestos táctiles), el inicio sigue en su sitio del papel.
struct ShapeDrag {
    start: Pos2,
    end: Pos2,
    mods: Mods,
}

impl Pizarra {
    /// Trazo (todavía sin guardar) de la figura que se está arrastrando.
    fn drag_stroke(&self) -> Option<Stroke> {
        let d = self.shapes.drag.as_ref()?;
        // Menos de 3 px en pantalla: fue un toque, no un arrastre.
        if (d.end - d.start).length() * self.zoom < 3.0 {
            return None;
        }
        let px = 1.0 / self.zoom;
        let width = self.width * px;
        let outline = shapes::shape_outline(self.ink.shape_kind, d.start, d.end, d.mods, width, px);
        Some(shapes::stroke_from(&outline.dense(shapes::SPACING_PX * px), width, self.color.to_array(), false))
    }

    /// Herramienta «Formas»: arrastrar de un punto a otro crea la figura.
    ///
    /// Vale igual para el ratón y para el lápiz de la tableta: `raw_input_hook`
    /// convierte el lápiz en un puntero de egui (como hacen la goma y «Mover»).
    /// Aquí no hace falta la presión, así que no se usa el camino de `pen_draw`.
    pub(super) fn input_shape(&mut self, ctx: &egui::Context, r: &egui::Response, origin: Pos2) {
        if r.drag_started_by(PointerButton::Primary) {
            // Empezar donde se apoyó, no donde egui detectó el arrastre.
            if let Some(p0) = ctx.input(|i| i.pointer.press_origin()).or(r.interact_pointer_pos()) {
                let w = self.to_world(origin, p0);
                self.shapes.drag = Some(ShapeDrag { start: w, end: w, mods: Mods::default() });
            }
        }
        let end = r.interact_pointer_pos().filter(|_| r.dragged_by(PointerButton::Primary)).map(|p| self.to_world(origin, p));
        if let Some(d) = &mut self.shapes.drag {
            if let Some(end) = end {
                d.end = end;
            }
            // ⇧ y ⌥ se pueden pulsar o soltar a mitad del arrastre.
            let m = ctx.input(|i| i.modifiers);
            d.mods = Mods { shift: m.shift, alt: m.alt };
            ctx.set_cursor_icon(CursorIcon::Crosshair);
        }
        if r.drag_stopped() {
            self.commit_shape();
        }
    }

    /// Guarda la figura arrastrada como un trazo más (un solo paso de deshacer).
    fn commit_shape(&mut self) {
        let stroke = self.drag_stroke();
        self.shapes.drag = None;
        if let Some(st) = stroke {
            self.checkpoint();
            self.doc.items.push(Item::Stroke(st));
        }
    }

    /// Se llama una vez por frame desde `canvas`, después de las herramientas.
    pub(super) fn shapes_tick(&mut self, ctx: &egui::Context, now: f64) {
        // --- Forma automática: lápiz quieto al final del trazo.
        // La hora es la del frame (`now`), igual para el lápiz y para el ratón:
        // el ratón quieto no manda eventos, pero mientras hay un trazo en curso
        // la app se repinta sin parar, así que este reloj sigue corriendo.
        match &mut self.builder {
            Some(b) if self.ink.auto_shape_hold && !b.is_frozen() => {
                if let Some(p) = b.raw_pos() {
                    if self.shapes.hold.update(p, now, self.ink.auto_shape_hold_secs, shapes::HOLD_RADIUS) {
                        // Si no se parece a nada, el trazo sigue tal cual.
                        b.try_snap(false);
                    }
                }
            }
            Some(_) => {}
            None => self.shapes.hold.reset(),
        }

        // --- Seguro del arrastre de «Formas» (como el de `pen_stroke`): que
        // nunca se quede una figura a medias pegada al puntero.
        if self.shapes.drag.is_some() {
            if self.effective_tool() != Tool::Shape {
                self.shapes.drag = None; // se cambió de herramienta a mitad: se cancela
            } else if !ctx.input(|i| i.pointer.primary_down()) {
                self.commit_shape(); // se soltó en un frame que no llegó a `input_shape`
            }
        }
    }

    /// Vista previa de la figura mientras se arrastra (encima de todo lo demás).
    pub(super) fn paint_shape_preview(&self, painter: &egui::Painter, origin: Pos2) {
        let Some(st) = self.drag_stroke() else { return };
        let xf = Transform { origin: origin.to_vec2() + self.offset, zoom: self.zoom };
        let g = ink::build_geometry(&st.points, self.ink.curve_spacing / self.zoom, self.zoom);
        let mut mesh = egui::epaint::Mesh::default();
        ink::emit(&g, &mut mesh, &xf, self.color, true);
        painter.add(egui::Shape::mesh(mesh));
    }

    /// Botón de la barra (solo con la herramienta «Formas»): muestra la figura
    /// elegida y abre el selector.
    pub(super) fn shape_kind_button(&mut self, ui: &mut egui::Ui, g: Glass) {
        let open = self.popup == Popup::Shape;
        let (r, resp) = ui.allocate_exact_size(vec2(46.0, 34.0), Sense::click());
        if open || resp.hovered() {
            ui.painter().rect_filled(r.shrink2(vec2(0.0, 4.0)), 8.0, ACCENT.linear_multiply(0.18));
        }
        paint_kind(ui.painter(), r.shrink2(vec2(11.0, 8.0)), self.ink.shape_kind, g.fg());
        let label = format!("Figura: {}", self.ink.shape_kind.label());
        if resp.on_hover_text(label).clicked() {
            self.popup = if open { Popup::None } else { Popup::Shape };
        }
    }

    /// Selector de figura: una cuadrícula con el dibujo de cada una.
    pub(super) fn shape_popup(&mut self, ctx: &egui::Context) {
        let g = self.glass();
        egui::Area::new(egui::Id::unique("shape-popup"))
            .anchor(Align2::CENTER_TOP, vec2(0.0, 62.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                g.frame().inner_margin(egui::Margin::same(10)).show(ui, |ui| {
                    ui.label(egui::RichText::new("Figura").size(13.0).strong().color(g.fg()));
                    ui.add_space(4.0);
                    for row in ShapeKind::ALL.chunks(4) {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            for &kind in row {
                                let (r, resp) = ui.allocate_exact_size(vec2(86.0, 72.0), Sense::click());
                                let sel = self.ink.shape_kind == kind;
                                let p = ui.painter();
                                if sel {
                                    p.rect_filled(r, 10.0, ACCENT.linear_multiply(0.18));
                                } else if resp.hovered() {
                                    p.rect_filled(r, 10.0, g.dim().linear_multiply(0.12));
                                }
                                let art = Rect::from_center_size(r.center() - vec2(0.0, 9.0), vec2(44.0, 30.0));
                                paint_kind(p, art, kind, if sel { ACCENT } else { g.fg() });
                                p.text(pos2(r.center().x, r.max.y - 13.0), Align2::CENTER_CENTER, kind.label(), FontId::proportional(11.5), g.fg());
                                if resp.clicked() {
                                    self.ink.shape_kind = kind;
                                    self.ink.save();
                                    self.popup = Popup::None;
                                }
                            }
                        });
                    }
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new("Arrastra para dibujarla  ·  ⇧ regular / ángulos de 15°  ·  ⌥ desde el centro")
                            .size(11.0)
                            .color(g.dim()),
                    );
                });
            });
    }
}

/// Dibujo pequeño de una figura (para el botón y el selector), hecho con el
/// mismo generador que la figura de verdad.
fn paint_kind(p: &egui::Painter, r: Rect, kind: ShapeKind, c: Color32) {
    let s = EStroke::new(1.7, c);
    // Línea y flecha: en diagonal, de abajo a la izquierda a arriba a la derecha.
    let (a, b) = match kind {
        ShapeKind::Line | ShapeKind::Arrow => (r.left_bottom(), r.right_top()),
        _ => (r.min, r.max),
    };
    let o = shapes::shape_outline(kind, a, b, Mods::default(), 0.0, 1.0);
    p.add(if o.closed { egui::Shape::closed_line(o.pts, s) } else { egui::Shape::line(o.pts, s) });
}

/// Ajustes de la forma automática (sección del panel «Trazo»).
pub(super) fn auto_shape_settings(ui: &mut egui::Ui, ink: &mut InkSettings) {
    ui.checkbox(&mut ink.auto_shape_hold, "Mantener el lápiz quieto convierte el trazo en figura")
        .on_hover_text("Dibuja una recta, un círculo, un rectángulo, un triángulo, una flecha o una línea quebrada y, sin levantar el lápiz, déjalo quieto al final: el trazo se convierte en la figura limpia. Si no se parece a nada, se queda como está.");
    ui.add_enabled(ink.auto_shape_hold, egui::Slider::new(&mut ink.auto_shape_hold_secs, 0.2..=1.5).suffix(" s").text("espera"))
        .on_hover_text("Cuánto tiempo hay que dejar el lápiz quieto.");
    ui.checkbox(&mut ink.straighten_on_lift, "Enderezar al soltar")
        .on_hover_text("Sin esperar: al levantar el lápiz, el trazo se convierte en recta, círculo, rectángulo o triángulo, pero solo si ya se parecía mucho y es grande (no toca la letra).");
    ui.add(egui::Slider::new(&mut ink.auto_shape_tolerance, 0.0..=1.0).text("tolerancia"))
        .on_hover_text("Bajo: solo figuras muy bien hechas. Alto: acepta figuras más torcidas (y se equivoca más).");
}
