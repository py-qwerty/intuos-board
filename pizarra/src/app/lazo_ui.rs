//! El lazo en la interfaz (la geometría está en `crate::lazo`).
//!
//! - Con el botón del lápiz que tenga la acción «Lazo» pulsado, la punta
//!   rodea a mano alzada lo que se quiere seleccionar. Al levantar la punta
//!   (o soltar el botón) queda seleccionado todo lo que cae dentro.
//! - La selección se ve como el propio contorno: trazo punteado que avanza,
//!   relleno suave y una sombra debajo.
//! - Arrastrar desde dentro del contorno (con el lápiz o el ratón) lo mueve
//!   todo junto; tocar fuera la quita. ⌫ la borra y Esc la quita.
//! - Con la acción «Lazo: pasar a limpio con IA», el contorno va directo a
//!   «Pasar a limpio» como zona.

use super::*;
use crate::ink::PenAction;
use crate::lazo;

/// Lado máximo, en puntos, del contorno que se pinta (y se rellena).
const MAX_OUTLINE_POINTS: usize = 240;

#[derive(Default)]
pub(super) struct LassoState {
    /// Contorno que se está dibujando con el lápiz (mundo) y para qué.
    drawing: Option<(PenAction, Vec<Pos2>)>,
    /// Lo seleccionado (índices en `doc.items`).
    sel: Vec<usize>,
    /// Contorno de la selección (mundo, simplificado) y sus triángulos.
    outline: Vec<Pos2>,
    fill: Vec<[usize; 3]>,
    /// Moviendo la selección.
    moving: bool,
}

impl LassoState {
    pub(super) fn has_selection(&self) -> bool {
        !self.sel.is_empty()
    }

    pub(super) fn clear(&mut self) {
        self.sel.clear();
        self.outline.clear();
        self.fill.clear();
        self.moving = false;
    }
}

/// Se queda con un punto de cada pocos para que el contorno no pase de
/// `MAX_OUTLINE_POINTS`.
fn decimate(poly: &[Pos2]) -> Vec<Pos2> {
    let step = poly.len().div_ceil(MAX_OUTLINE_POINTS).max(1);
    poly.iter().step_by(step).copied().collect()
}

/// Contorno punteado, relleno y sombra (en pantalla).
pub(super) fn paint_outline(painter: &egui::Painter, pts: &[Pos2], fill: &[[usize; 3]], closed: bool, phase: f32, dark: bool) {
    if pts.len() < 2 {
        return;
    }
    let mesh = |off: Vec2, color: Color32| {
        let mut m = egui::epaint::Mesh::default();
        for p in pts {
            m.colored_vertex(*p + off, color);
        }
        for t in fill {
            m.add_triangle(t[0] as u32, t[1] as u32, t[2] as u32);
        }
        m
    };
    if !fill.is_empty() {
        // Sombra: el mismo contorno un poco más abajo y oscuro, y encima el relleno.
        let shadow = if dark { Color32::from_black_alpha(90) } else { Color32::from_black_alpha(28) };
        painter.add(mesh(vec2(0.0, 5.0), shadow));
        painter.add(mesh(Vec2::ZERO, ACCENT.linear_multiply(0.10)));
    }
    let mut line: Vec<Pos2> = pts.to_vec();
    if closed {
        line.push(pts[0]);
    }
    // Una línea blanca debajo para que el punteado se vea sobre cualquier fondo.
    painter.add(egui::Shape::line(line.clone(), EStroke::new(3.0, Color32::from_white_alpha(if dark { 40 } else { 160 }))));
    painter.extend(egui::Shape::dashed_line_with_offset(&line, EStroke::new(1.6, ACCENT), &[7.0], &[5.0], phase));
}

impl Pizarra {
    /// Muestras del lápiz con un botón de lazo pulsado: van al contorno.
    /// Devuelve `true` si este frame el lápiz está haciendo un lazo.
    pub(super) fn lasso_pen(&mut self, ctx: &egui::Context, origin: Pos2, now: f64) -> bool {
        let frame = std::mem::take(&mut self.pen_frame);
        let mut busy = false;
        for (pos, s) in &frame {
            let action = self.ink.pen_action(s);
            if action.is_lasso() && s.tip {
                busy = true;
                let w = self.to_world(origin, *pos);
                match &mut self.lasso.drawing {
                    Some((_, poly)) => lazo::push_point(poly, w, self.zoom),
                    None => {
                        // Un lazo nuevo quita la selección anterior.
                        self.lasso.clear();
                        self.leave_selection();
                        self.lasso.drawing = Some((action, vec![w]));
                    }
                }
            } else if self.lasso.drawing.is_some() {
                // Se levantó la punta o se soltó el botón.
                if s.tip {
                    // El botón se soltó con la punta apoyada: que no pinte.
                    self.swallow_press = true;
                }
                self.finish_lasso(ctx, now);
            }
        }
        if self.lasso.drawing.is_some() {
            busy = true;
            // Si el lápiz se alejó sin avisar, se cierra igual.
            if !self.pen.in_range() {
                self.finish_lasso(ctx, now);
            }
        }
        self.pen_frame = frame;
        busy
    }

    fn finish_lasso(&mut self, ctx: &egui::Context, now: f64) {
        let Some((action, poly)) = self.lasso.drawing.take() else { return };
        if !lazo::usable(&poly) {
            return;
        }
        match action {
            PenAction::Cleanup => self.cleanup_with_lasso(ctx, poly, now),
            _ => {
                let sel = lazo::select(&self.doc.items, &poly);
                if sel.is_empty() {
                    self.flash("No hay nada dentro del lazo.", now);
                    return;
                }
                self.finish_text_edit();
                self.finish_node_edit();
                self.selected = None;
                let outline = decimate(&poly);
                self.lasso.fill = crate::nodes::triangulate(&outline);
                self.lasso.outline = outline;
                self.lasso.sel = sel;
            }
        }
    }

    /// Entrada del lienzo con una selección de lazo (sustituye a la
    /// herramienta): mover desde dentro, quitar tocando fuera.
    pub(super) fn lasso_input(&mut self, ctx: &egui::Context, r: &egui::Response, origin: Pos2) {
        // Si algo cambió la lista por debajo, la selección ya no vale.
        if self.lasso.sel.iter().any(|&i| i >= self.doc.items.len()) {
            self.lasso.clear();
            return;
        }
        let inside = |s: &Self, p: Pos2| lazo::contains(&s.lasso.outline, s.to_world(origin, p));
        if let Some(p) = r.hover_pos() {
            if inside(self, p) {
                ctx.set_cursor_icon(if self.lasso.moving { CursorIcon::Grabbing } else { CursorIcon::Grab });
            }
        }
        if r.drag_started_by(PointerButton::Primary) {
            let p0 = r.interact_pointer_pos().map(|p| p - r.drag_delta());
            if p0.is_some_and(|p| inside(self, p)) {
                self.checkpoint();
                self.lasso.moving = true;
            } else {
                self.lasso.clear();
                self.swallow_press = true;
                return;
            }
        }
        if self.lasso.moving && r.dragged_by(PointerButton::Primary) {
            let d = r.drag_delta() / self.zoom;
            lazo::translate(&mut self.doc.items, &self.lasso.sel, d);
            for p in &mut self.lasso.outline {
                *p += d;
            }
        }
        if r.drag_stopped() {
            self.lasso.moving = false;
        }
        if r.clicked() && !r.interact_pointer_pos().is_some_and(|p| inside(self, p)) {
            self.lasso.clear();
            self.swallow_press = true;
        }
    }

    /// ⌫ con una selección de lazo: la borra entera.
    pub(super) fn delete_lasso_selection(&mut self, now: f64) {
        let sel = std::mem::take(&mut self.lasso.sel);
        self.lasso.clear();
        if sel.iter().any(|&i| i >= self.doc.items.len()) {
            return;
        }
        self.checkpoint();
        let n = lazo::remove(&mut self.doc.items, &sel);
        self.after_items_removed();
        self.flash(format!("{n} elemento{} borrado{} · ⌘Z para deshacer", if n == 1 { "" } else { "s" }, if n == 1 { "" } else { "s" }), now);
    }

    /// El contorno que se está dibujando y el de la selección.
    pub(super) fn paint_lasso(&self, painter: &egui::Painter, origin: Pos2, now: f64) {
        let dark = self.glass().dark;
        let phase = (now * 24.0) as f32; // el punteado avanza
        if let Some((_, poly)) = &self.lasso.drawing {
            let pts: Vec<Pos2> = poly.iter().map(|p| self.to_screen(origin, *p)).collect();
            paint_outline(painter, &pts, &[], false, phase, dark);
        }
        if self.lasso.has_selection() {
            let pts: Vec<Pos2> = self.lasso.outline.iter().map(|p| self.to_screen(origin, *p)).collect();
            paint_outline(painter, &pts, &self.lasso.fill, true, phase, dark);
            painter.ctx().request_repaint_after(std::time::Duration::from_millis(40));
        }
    }
}
