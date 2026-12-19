//! La interfaz de los conectores (las flechas que unen figuras): la
//! herramienta «Conector», las flechitas de conexión rápida de «Mover», cómo
//! se pintan, sus tiradores, su etiqueta y su barra de propiedades.
//!
//! Los datos y las matemáticas (extremos, caminos, puntas, selección) están
//! en `edges.rs`, sin interfaz y con tests. Esto es un submódulo de `app`
//! para poder usar los campos privados de `Pizarra` sin engordar `app.rs`.
//!
//! Vale igual para el ratón y para el lápiz de la tableta: `raw_input_hook`
//! convierte el lápiz en un puntero de egui, así que aquí solo se miran
//! respuestas de egui (clic, arrastre…), nunca las lecturas crudas del lápiz.

use super::nodes_ui::{paint_paths, rgba};
use super::*;
use crate::edges::{self, Cap, Edge, End, Route};
use crate::nodes::{Node, Side};

/// Distancia (píxeles de pantalla) a la que un clic "toca" un conector.
pub(super) const HIT_PX: f32 = 6.0;
/// Radio (pantalla) en el que se agarra un tirador del conector.
const END_GRAB: f32 = 10.0;
/// Distancia (pantalla) a la que un extremo se pega a un punto de anclaje.
const ANCHOR_SNAP: f32 = 12.0;
/// Margen (pantalla) alrededor de una figura en el que cuenta como "encima".
const NODE_MARGIN: f32 = 8.0;
/// A qué distancia (pantalla) de la figura salen las flechitas de conexión rápida.
const QUICK_OFFSET: f32 = 24.0;
const QUICK_GRAB: f32 = 11.0;
/// Un conector más corto que esto (pantalla) fue un toque, no un arrastre.
const MIN_NEW_PX: f32 = 8.0;

/// Qué se está arrastrando.
enum EdgeDrag {
    /// Un conector nuevo: todavía no está en el documento. Su final (`to`)
    /// sigue al puntero; se guarda al soltar.
    New { edge: Edge },
    /// Un extremo de un conector que ya existe (`start`: el del principio).
    End { idx: usize, start: bool },
    /// El tramo central de un conector en codo. `base` es el desplazamiento
    /// que ya tenía y `press`, dónde se apoyó el puntero (mundo).
    Mid { idx: usize, vertical: bool, base: f32, press: Pos2 },
    /// La etiqueta, a lo largo de la línea.
    Label { idx: usize },
    /// El conector entero (solo si sus dos extremos están sueltos).
    Body { idx: usize, last: Pos2 },
    /// Se ha agarrado un conector enganchado por la línea: no se mueve, pero
    /// el gesto es suyo (que no lo coja otra cosa).
    Idle,
}

/// Estado de los conectores que vive en `Pizarra`.
#[derive(Default)]
pub(super) struct EdgesUi {
    drag: Option<EdgeDrag>,
    /// Conector cuya etiqueta se está escribiendo (índice en `doc.items`).
    pub(super) editing: Option<usize>,
    focus_edit: bool,
}

/// Los puntos de anclaje que se ofrecen en una figura: los cuatro lados y el
/// centro. En las zonas, el centro no (ahí dentro hay otras figuras).
fn offered_anchors(n: &Node) -> Vec<(Side, Pos2)> {
    edges::anchor_dots(n).into_iter().filter(|(s, _)| !(n.is_zone() && *s == Side::Center)).collect()
}

/// Botón de texto que se queda marcado cuando la opción está puesta.
fn toggle(ui: &mut egui::Ui, g: Glass, label: &str, on: bool, tip: &str) -> bool {
    let font = FontId::proportional(12.5);
    let w = ui.painter().layout_no_wrap(label.to_owned(), font.clone(), g.fg()).size().x + 16.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 26.0), Sense::click());
    if on {
        ui.painter().rect_filled(rect, 8.0, ACCENT.linear_multiply(0.22));
    } else if resp.hovered() {
        ui.painter().rect_filled(rect, 8.0, g.dim().linear_multiply(0.14));
    }
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, label, font, if on { ACCENT } else { g.fg() });
    resp.on_hover_text(tip).clicked()
}

/// Rótulo gris al principio de cada fila de propiedades.
fn row_label(ui: &mut egui::Ui, g: Glass, text: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(50.0, 26.0), Sense::hover());
    ui.painter().text(rect.left_center(), Align2::LEFT_CENTER, text, FontId::proportional(11.5), g.dim());
}

/// Botón con el dibujo de una punta. `at_start`: la punta va a la izquierda
/// (es la del principio del conector); si no, a la derecha.
fn cap_button(ui: &mut egui::Ui, g: Glass, cap: Cap, at_start: bool, on: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(30.0, 26.0), Sense::click());
    if on {
        ui.painter().rect_filled(rect, 8.0, ACCENT.linear_multiply(0.22));
    } else if resp.hovered() {
        ui.painter().rect_filled(rect, 8.0, g.dim().linear_multiply(0.14));
    }
    // Un conector recto en miniatura, pintado con el mismo código que los de verdad.
    let fg = if on { ACCENT } else { g.fg() };
    let (a, b) = (pos2(rect.min.x + 5.0, rect.center().y), pos2(rect.max.x - 5.0, rect.center().y));
    let mut e = Edge::new(0, End::free(a), End::free(b), [fg.r(), fg.g(), fg.b(), 255]);
    e.route = Route::Straight;
    e.line_width = 1.5;
    (e.start_cap, e.end_cap) = if at_start { (cap, Cap::None) } else { (Cap::None, cap) };
    if let Some(r) = edges::route(&e, &[]) {
        paint_paths(ui.painter(), &edges::edge_paths(&e, &r), |p| p, 1.0);
    }
    resp.on_hover_text(format!("{}: {}", if at_start { "Inicio" } else { "Final" }, cap.label().to_lowercase()))
}

impl Pizarra {
    // ------------------------------------------------------------ utilidades

    fn edge_at(&self, i: usize) -> Option<&Edge> {
        match self.doc.items.get(i) {
            Some(Item::Edge(e)) => Some(e),
            _ => None,
        }
    }

    /// El conector seleccionado (si lo seleccionado es un conector).
    fn selected_edge(&self) -> Option<(usize, &Edge)> {
        let i = self.selected?;
        self.edge_at(i).map(|e| (i, e))
    }

    /// Olvida lo que estuviera a medias (al deshacer o cambiar de documento
    /// los índices ya no valen).
    pub(super) fn edges_reset(&mut self) {
        self.edges.drag = None;
        self.edges.editing = None;
    }

    /// La figura (y el lado) a la que se engancharía un extremo soltado en
    /// `w` (mundo). `exclude`: la figura del otro extremo (un conector no une
    /// una figura consigo misma).
    ///
    /// Si se suelta cerca de uno de los puntos de anclaje, se engancha a ese
    /// lado; en cualquier otro sitio de la figura, el lado es automático
    /// (`None`): el que mire hacia el otro extremo en cada momento.
    fn snap_target(&self, w: Pos2, exclude: Option<u64>) -> Option<(u64, Option<Side>)> {
        let (margin, near) = (NODE_MARGIN / self.zoom, ANCHOR_SNAP / self.zoom);
        let near_anchor = |n: &Node| {
            offered_anchors(n)
                .into_iter()
                .map(|(s, p)| (s, (p - w).length()))
                .filter(|(_, d)| *d <= near)
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(s, _)| s)
        };
        // Las zonas, como al seleccionarlas: solo por el borde o el título.
        let over = |n: &Node| near_anchor(n).is_some() || if n.is_zone() { n.hit(w, margin) } else { n.rect().expand(margin).contains(w) };
        // De arriba abajo (las últimas de la lista se pintan encima); las zonas, al final.
        let candidates = || self.doc.items.iter().rev().filter_map(|it| if let Item::Node(n) = it { Some(n) } else { None }).filter(|n| Some(n.id) != exclude);
        let n = candidates().find(|n| !n.is_zone() && over(n)).or_else(|| candidates().find(|n| n.is_zone() && over(n)))?;
        Some((n.id, near_anchor(n)))
    }

    /// El extremo que corresponde a soltar en `w`: enganchado a la figura
    /// que haya debajo o, si no hay ninguna (o se mantiene ⌘), suelto.
    ///
    /// Con ⇧, soltar en cualquier parte de la figura fija el lado más
    /// cercano (en vez de dejarlo en automático).
    fn end_for(&self, w: Pos2, exclude: Option<u64>, mods: egui::Modifiers) -> End {
        match self.snap_target(w, exclude).filter(|_| !mods.command) {
            Some((node, None)) if mods.shift => {
                let side = crate::nodes::find_node(&self.doc.items, node).map(|n| n.nearest_side(w));
                End::Node { node, side }
            }
            Some((node, side)) => End::Node { node, side },
            None => End::free(w),
        }
    }

    /// Las cuatro flechitas de conexión rápida de la figura seleccionada
    /// (herramienta «Mover»): su identificador y, por cada lado, dónde va la
    /// flechita en pantalla.
    fn quick_handles(&self, origin: Pos2) -> Option<(u64, [(Side, Pos2); 4])> {
        if self.tool != Tool::Select || self.nodes_busy() || self.edges.editing.is_some() {
            return None;
        }
        let (_, n) = self.selected_node()?;
        // Fuera de todo lo que ocupa la figura (en los iconos, también su nombre).
        let r = self.world_rect_to_screen(origin, edges::obstacle(n));
        let at = |s: Side| match s {
            Side::Top => r.center_top(),
            Side::Right => r.right_center(),
            Side::Bottom => r.center_bottom(),
            _ => r.left_center(),
        };
        Some((n.id, [Side::Top, Side::Right, Side::Bottom, Side::Left].map(|s| (s, at(s) + edges::side_dir(s) * QUICK_OFFSET))))
    }

    // ------------------------------------------------------------ crear, enganchar, mover

    /// Herramienta «Conector»: arrastrar desde una figura (o desde el papel)
    /// hasta otra crea un conector. Un clic sobre un conector lo selecciona
    /// para poder ajustarlo sin cambiar de herramienta.
    pub(super) fn input_connector(&mut self, r: &egui::Response, painter: &egui::Painter, origin: Pos2) {
        if r.hovered() {
            r.ctx.set_cursor_icon(CursorIcon::Crosshair);
        }
        if self.edges_input_edit(r, painter, origin) {
            return;
        }
        if r.clicked() {
            self.finish_edge_edit();
            self.selected = r.interact_pointer_pos().and_then(|p| self.hit_test(painter, origin, p)).filter(|&i| self.edge_at(i).is_some());
        }
    }

    /// Los gestos que son cosa de los conectores, tanto con «Conector» como
    /// con «Mover»: doble clic para escribir la etiqueta y arrastres (de un
    /// tirador, de una flechita de conexión rápida, de un conector nuevo…).
    /// Devuelve `true` si este gesto era suyo.
    pub(super) fn edges_input_edit(&mut self, r: &egui::Response, painter: &egui::Painter, origin: Pos2) -> bool {
        let ctx = r.ctx.clone();
        let mods = ctx.input(|i| i.modifiers);

        // --- Doble clic sobre un conector: escribir su etiqueta, en su sitio.
        if r.double_clicked() {
            self.finish_text_edit(); // puede borrar un texto vacío: antes de buscar por índice
            self.finish_node_edit();
            self.finish_edge_edit();
            let hit = r.interact_pointer_pos().and_then(|p| self.hit_test(painter, origin, p));
            if let Some(i) = hit.filter(|&i| self.edge_at(i).is_some()) {
                self.checkpoint();
                self.selected = Some(i);
                self.edges.editing = Some(i);
                self.edges.focus_edit = true;
                return true;
            }
        }

        // --- Empieza un arrastre: ¿sobre algo de los conectores?
        if self.edges.drag.is_none() && r.drag_started_by(PointerButton::Primary) {
            self.finish_text_edit();
            self.finish_node_edit();
            self.finish_edge_edit();
            // Donde se apoyó el puntero, no donde egui detectó el arrastre.
            let p0 = ctx.input(|i| i.pointer.press_origin()).or(r.interact_pointer_pos());
            if let Some(drag) = p0.and_then(|p0| self.edge_drag_at(painter, origin, p0, mods)) {
                // Lo que cambia un conector que ya existe es un paso de
                // deshacer; uno nuevo lo guarda al soltar (`commit_new_edge`).
                if !matches!(drag, EdgeDrag::New { .. } | EdgeDrag::Idle) {
                    self.checkpoint();
                }
                self.edges.drag = Some(drag);
                self.drag = None;
            }
        }

        let Some(mut drag) = self.edges.drag.take() else { return false };
        if r.dragged_by(PointerButton::Primary) {
            if let Some(p) = r.interact_pointer_pos() {
                self.apply_edge_drag(&mut drag, self.to_world(origin, p), mods);
            }
            ctx.set_cursor_icon(match drag {
                EdgeDrag::Mid { vertical: true, .. } => CursorIcon::ResizeHorizontal,
                EdgeDrag::Mid { vertical: false, .. } => CursorIcon::ResizeVertical,
                EdgeDrag::Body { .. } | EdgeDrag::Label { .. } => CursorIcon::Grabbing,
                EdgeDrag::Idle => CursorIcon::Default,
                _ => CursorIcon::Crosshair,
            });
        }
        if r.drag_stopped() {
            self.finish_edge_drag(drag);
        } else {
            self.edges.drag = Some(drag);
        }
        true
    }

    /// Qué arrastre de conectores empieza al apoyar el puntero en `p0`
    /// (pantalla), si es que empieza alguno.
    fn edge_drag_at(&mut self, painter: &egui::Painter, origin: Pos2, p0: Pos2, mods: egui::Modifiers) -> Option<EdgeDrag> {
        let w0 = self.to_world(origin, p0);
        let near = |p: Pos2, grab: f32| (self.to_screen(origin, p) - p0).length() <= grab;

        // 1. Tiradores del conector seleccionado: sus dos extremos, el tramo
        //    central (en codo) y la etiqueta.
        if let Some((idx, e)) = self.selected_edge() {
            if let Some(r) = edges::route(e, &self.doc.items) {
                if r.corners.last().is_some_and(|p| near(*p, END_GRAB)) {
                    return Some(EdgeDrag::End { idx, start: false });
                }
                if r.corners.first().is_some_and(|p| near(*p, END_GRAB)) {
                    return Some(EdgeDrag::End { idx, start: true });
                }
                if let Some((_, vertical)) = r.mid.filter(|(m, _)| near(*m, END_GRAB)) {
                    return Some(EdgeDrag::Mid { idx, vertical, base: e.bend.unwrap_or(0.0), press: w0 });
                }
                if edges::label_rect(e, &r).is_some_and(|l| l.contains(w0)) {
                    return Some(EdgeDrag::Label { idx });
                }
            }
        }

        // 2. Flechitas de conexión rápida de la figura seleccionada.
        if let Some((node, handles)) = self.quick_handles(origin) {
            if let Some((side, _)) = handles.into_iter().find(|(_, p)| (*p - p0).length() <= QUICK_GRAB) {
                return Some(self.new_edge_drag(End::Node { node, side: Some(side) }, w0));
            }
        }

        if self.tool == Tool::Connector {
            // 3. Con «Conector», cualquier otro arrastre crea uno nuevo.
            let from = self.end_for(w0, None, mods);
            return Some(self.new_edge_drag(from, w0));
        }
        // 3'. Con «Mover», agarrar un conector por la línea lo selecciona; si
        //     está suelto por los dos lados, además se mueve entero.
        let idx = self.hit_test(painter, origin, p0).filter(|&i| self.edge_at(i).is_some())?;
        self.selected = Some(idx);
        let e = self.edge_at(idx)?;
        Some(if e.from.is_free() && e.to.is_free() { EdgeDrag::Body { idx, last: w0 } } else { EdgeDrag::Idle })
    }

    /// Empieza un conector nuevo que sale de `from`, con el color elegido en
    /// la barra. El final, de momento, donde está el puntero.
    fn new_edge_drag(&self, from: End, w: Pos2) -> EdgeDrag {
        let c = self.color;
        EdgeDrag::New { edge: Edge::new(0, from, End::free(w), [c.r(), c.g(), c.b(), 255]) }
    }

    /// Actualiza lo arrastrado según dónde está ahora el puntero (`w`, mundo).
    fn apply_edge_drag(&mut self, drag: &mut EdgeDrag, w: Pos2, mods: egui::Modifiers) {
        match drag {
            EdgeDrag::New { edge } => edge.to = self.end_for(w, edge.from.node_id(), mods),
            EdgeDrag::End { idx, start } => {
                let Some(e) = self.edge_at(*idx) else { return };
                let other = if *start { e.to } else { e.from };
                let end = self.end_for(w, other.node_id(), mods);
                if let Some(Item::Edge(e)) = self.doc.items.get_mut(*idx) {
                    if *start {
                        e.from = end;
                    } else {
                        e.to = end;
                    }
                }
            }
            EdgeDrag::Mid { idx, vertical, base, press } => {
                // Un tramo vertical se mueve de lado; uno horizontal, arriba y abajo.
                let d = w - *press;
                let offset = *base + if *vertical { d.x } else { d.y };
                // Cerca de su sitio automático vuelve a él (imán de 5 px).
                let bend = (offset.abs() * self.zoom > 5.0).then_some(offset);
                if let Some(Item::Edge(e)) = self.doc.items.get_mut(*idx) {
                    e.bend = bend;
                }
            }
            EdgeDrag::Label { idx } => {
                let Some(r) = self.edge_at(*idx).and_then(|e| edges::route(e, &self.doc.items)) else { return };
                let t = edges::nearest_t(&r.pts, w);
                if let Some(Item::Edge(e)) = self.doc.items.get_mut(*idx) {
                    // Cerca del medio se queda justo en el medio.
                    e.label_t = if (t - 0.5).abs() < 0.03 { 0.5 } else { t };
                }
            }
            EdgeDrag::Body { idx, last } => {
                if let Some(Item::Edge(e)) = self.doc.items.get_mut(*idx) {
                    e.translate_free(w - *last);
                }
                *last = w;
            }
            EdgeDrag::Idle => return,
        }
        self.dirty = true;
    }

    fn finish_edge_drag(&mut self, drag: EdgeDrag) {
        match drag {
            EdgeDrag::New { edge } => self.commit_new_edge(edge),
            EdgeDrag::Idle => {}
            _ => self.dirty = true,
        }
    }

    /// Guarda el conector recién arrastrado (un paso de deshacer) y lo deja
    /// seleccionado, listo para ajustarlo o ponerle etiqueta.
    fn commit_new_edge(&mut self, mut edge: Edge) {
        let Some(r) = edges::route(&edge, &self.doc.items) else { return };
        if edges::length(&r.pts) * self.zoom < MIN_NEW_PX {
            return; // fue un toque
        }
        self.checkpoint();
        edge.id = self.doc.new_id();
        self.doc.items.push(Item::Edge(edge));
        self.selected = Some(self.doc.items.len() - 1);
        self.popup = Popup::None;
    }

    /// Se llama una vez por frame desde `canvas`, después de las herramientas.
    /// Es el seguro (como el de `pen_stroke`, «Formas» y las figuras): que
    /// nunca se quede un conector pegado al puntero ni un índice apuntando a
    /// otra cosa. Además apunta dónde cae cada extremo, por si luego se borra
    /// su figura (`edges::detach_dead_ends`).
    pub(super) fn edges_tick(&mut self, ctx: &egui::Context) {
        if let Some(drag) = self.edges.drag.take() {
            if !matches!(self.effective_tool(), Tool::Select | Tool::Connector) {
                // Se cambió de herramienta a mitad: se cancela.
            } else if !ctx.input(|i| i.pointer.primary_down()) {
                self.finish_edge_drag(drag); // se soltó en un frame que no llegó a la herramienta
            } else {
                self.edges.drag = Some(drag);
            }
        }
        if self.edges.editing.is_some_and(|i| self.edge_at(i).is_none()) {
            self.edges.editing = None;
        }
        edges::sync_ends(&mut self.doc.items);
    }

    // ------------------------------------------------------------ pintar

    /// Pinta un conector y su etiqueta. `items` son los elementos del
    /// documento (se pasan aparte porque, mientras se pinta, `paint_items`
    /// los tiene "prestados" fuera de `self.doc`). `hide_label`: se está
    /// escribiendo su etiqueta (la pinta el editor).
    pub(super) fn paint_edge(&self, painter: &egui::Painter, origin: Pos2, e: &Edge, items: &[Item], hide_label: bool) {
        let Some(r) = edges::route(e, items) else { return };
        let visible = self.world_rect_to_screen(origin, edges::bounds(e, &r)).expand(4.0);
        if !visible.intersects(painter.clip_rect()) {
            return;
        }
        paint_paths(painter, &edges::edge_paths(e, &r), |p| self.to_screen(origin, p), self.zoom);
        let text = e.label_line();
        if hide_label || text.is_empty() || e.label_size * self.zoom < 2.5 {
            return;
        }
        // Etiqueta: sobre una pastilla del color del papel, para que la
        // línea no la tache.
        let color = rgba(e.text_color());
        let galley = painter.layout_no_wrap(text, FontId::proportional(e.label_size * self.zoom), color);
        let pill = self.world_rect_to_screen(origin, edges::label_pill(e, &r, galley.size().x / self.zoom));
        painter.rect_filled(pill, pill.height() * 0.3, self.doc.background.paper.color());
        painter.galley(pill.center() - galley.size() / 2.0, galley, color);
    }

    /// Todo lo que va por encima del dibujo: los tiradores del conector
    /// seleccionado, el conector que se está creando, los puntos de anclaje
    /// de la figura a la que se va a enganchar y las flechitas de conexión
    /// rápida.
    pub(super) fn paint_edges_overlay(&self, ctx: &egui::Context, painter: &egui::Painter, origin: Pos2) {
        let pointer = ctx.pointer_hover_pos().filter(|_| self.canvas_hovered);
        let mods = ctx.input(|i| i.modifiers);

        if let Some((i, e)) = self.selected_edge() {
            if self.edges.editing != Some(i) {
                self.paint_edge_selection(painter, origin, e);
            }
        }

        // ¿A qué figura se engancharía ahora mismo un extremo? Se enseñan sus
        // puntos de anclaje.
        let target = match &self.edges.drag {
            Some(EdgeDrag::New { edge }) => {
                self.paint_edge(painter, origin, edge, &self.doc.items, true);
                // También los de la figura de la que sale.
                self.paint_anchor_dots(painter, origin, edge.from);
                Some(edge.to)
            }
            Some(EdgeDrag::End { idx, start }) => self.edge_at(*idx).map(|e| if *start { e.from } else { e.to }),
            Some(_) => None,
            // Con «Conector», al pasar por encima de una figura.
            None if self.tool == Tool::Connector && !self.swallow_press => pointer.map(|p| self.end_for(self.to_world(origin, p), None, mods)),
            None => None,
        };
        if let Some(end) = target {
            self.paint_anchor_dots(painter, origin, end);
        }

        // Flechitas de conexión rápida: solo con el puntero cerca de la figura.
        if self.edges.drag.is_none() {
            if let (Some(p), Some((_, handles))) = (pointer, self.quick_handles(origin)) {
                let reach = Rect::from_points(&handles.map(|(_, q)| q)).expand(QUICK_GRAB + 6.0);
                if reach.contains(p) {
                    for (side, at) in handles {
                        let hot = (at - p).length() <= QUICK_GRAB;
                        let u = edges::side_dir(side);
                        let n = vec2(-u.y, u.x);
                        let k = if hot { 1.25 } else { 1.0 };
                        let tri = vec![at + u * 7.0 * k, at - u * 4.0 * k + n * 6.0 * k, at - u * 4.0 * k - n * 6.0 * k];
                        painter.add(egui::Shape::convex_polygon(tri, if hot { ACCENT } else { ACCENT.linear_multiply(0.5) }, EStroke::NONE));
                        if hot {
                            ctx.set_cursor_icon(CursorIcon::Crosshair);
                        }
                    }
                }
            }
        }
    }

    /// Puntos de anclaje de la figura del extremo `end` (si va enganchado):
    /// un contorno suave y un punto por anclaje, con el elegido resaltado.
    fn paint_anchor_dots(&self, painter: &egui::Painter, origin: Pos2, end: End) {
        let End::Node { node, side } = end else { return };
        let Some(n) = crate::nodes::find_node(&self.doc.items, node) else { return };
        let r = self.world_rect_to_screen(origin, n.rect());
        painter.rect_stroke(r.expand(2.0), 4.0, EStroke::new(1.5, ACCENT.linear_multiply(0.45)), egui::StrokeKind::Outside);
        for (s, p) in offered_anchors(n) {
            let c = self.to_screen(origin, p);
            if side == Some(s) {
                painter.circle_filled(c, 6.0, ACCENT);
                painter.circle_stroke(c, 6.0, EStroke::new(1.5, Color32::WHITE));
            } else {
                painter.circle_filled(c, 3.5, Color32::WHITE);
                painter.circle_stroke(c, 3.5, EStroke::new(1.2, ACCENT));
            }
        }
    }

    /// Resalta el conector seleccionado y pinta sus tiradores: uno en cada
    /// extremo (macizo si está enganchado a una figura, hueco si está suelto)
    /// y, en codo, el cuadradito del tramo central.
    fn paint_edge_selection(&self, painter: &egui::Painter, origin: Pos2, e: &Edge) {
        let Some(r) = edges::route(e, &self.doc.items) else { return };
        let pts: Vec<Pos2> = r.pts.iter().map(|p| self.to_screen(origin, *p)).collect();
        if pts.len() < 2 {
            return;
        }
        // Los tiradores de los extremos van en los vértices del camino.
        let (first, last) = (self.to_screen(origin, r.corners[0]), self.to_screen(origin, r.corners[r.corners.len() - 1]));
        painter.add(egui::Shape::line(pts, EStroke::new(e.line_width * self.zoom + 5.0, ACCENT.linear_multiply(0.3))));
        if let Some((m, _)) = r.mid {
            let sq = Rect::from_center_size(self.to_screen(origin, m), vec2(9.0, 9.0));
            painter.rect(sq, 2.0, Color32::WHITE, EStroke::new(1.4, ACCENT), egui::StrokeKind::Outside);
        }
        for (c, end) in [(first, e.from), (last, e.to)] {
            let (fill, ring) = if end.is_free() { (Color32::WHITE, ACCENT) } else { (ACCENT, Color32::WHITE) };
            painter.circle_filled(c, 5.5, fill);
            painter.circle_stroke(c, 5.5, EStroke::new(1.5, ring));
        }
    }

    // ------------------------------------------------------------ etiqueta

    pub(super) fn finish_edge_edit(&mut self) {
        if self.edges.editing.take().is_some() {
            self.dirty = true;
        }
    }

    /// Editor de la etiqueta de un conector, colocado justo donde va.
    pub(super) fn edge_label_editor(&mut self, ctx: &egui::Context, painter: &egui::Painter, origin: Pos2) {
        let Some(i) = self.edges.editing else { return };
        let Some((e, r)) = self.edge_at(i).cloned().and_then(|e| edges::route(&e, &self.doc.items).map(|r| (e, r))) else {
            self.edges.editing = None;
            return;
        };
        let c = self.to_screen(origin, edges::label_center(&e, &r));
        let font = FontId::proportional((e.label_size * self.zoom).max(8.0));
        let mut text = e.label.clone();
        let focus = std::mem::take(&mut self.edges.focus_edit);
        // Ancho del texto actual (o del texto de ayuda), para centrarlo.
        let shown = if text.is_empty() { "Etiqueta".to_owned() } else { text.clone() };
        let size = painter.layout_no_wrap(shown, font.clone(), Color32::BLACK).size();
        let width = size.x.max(40.0) + 24.0;
        let frame = Rect::from_center_size(c, vec2(width + 8.0, size.y + 6.0));
        let paper = self.doc.background.paper.color();

        let mut done = false;
        egui::Area::new(egui::Id::unique("edge-label-editor"))
            .fixed_pos(pos2(c.x - width / 2.0, c.y - size.y / 2.0))
            .order(egui::Order::Middle)
            .show(ctx, |ui| {
                ui.set_width(width);
                ui.painter().rect(frame, 6.0, paper, EStroke::new(1.0, ACCENT.linear_multiply(0.7)), egui::StrokeKind::Outside);
                let edit = egui::TextEdit::singleline(&mut text)
                    .font(font)
                    .text_color(rgba(e.text_color()))
                    .frame(egui::Frame::NONE)
                    .margin(egui::Margin::ZERO)
                    .desired_width(width)
                    .align(Align2::CENTER_CENTER)
                    .hint_text("Etiqueta");
                let out = ui.add(edit);
                if focus {
                    out.request_focus();
                }
                // Intro o un clic fuera terminan; Esc también.
                if out.lost_focus() || ui.input(|i| i.key_pressed(Key::Escape)) {
                    done = true;
                }
            });

        if let Some(Item::Edge(edge)) = self.doc.items.get_mut(i) {
            if edge.label != text {
                edge.label = text;
                self.dirty = true;
            }
        }
        if done {
            self.finish_edge_edit();
        }
    }

    // ------------------------------------------------------------ propiedades

    /// Cambia el color (no la opacidad) del conector `i`.
    pub(super) fn set_edge_stroke(&mut self, i: usize, c: [u8; 4]) {
        let Some(e) = self.edge_at(i) else { return };
        if e.stroke[..3] == c[..3] {
            return;
        }
        self.checkpoint();
        if let Some(Item::Edge(e)) = self.doc.items.get_mut(i) {
            e.stroke[..3].copy_from_slice(&c[..3]);
        }
    }

    /// Aplica un cambio al conector seleccionado (un paso de deshacer).
    fn edit_selected_edge(&mut self, change: impl FnOnce(&mut Edge)) {
        let Some((i, _)) = self.selected_edge() else { return };
        self.checkpoint();
        if let Some(Item::Edge(e)) = self.doc.items.get_mut(i) {
            change(e);
        }
    }

    /// Propiedades del conector seleccionado (bajo la barra de herramientas,
    /// donde las de las figuras). Arriba la línea: color, estilo del camino,
    /// rayas y grosor. Abajo las puntas de cada extremo, el botón de darle la
    /// vuelta y el tamaño de la etiqueta.
    pub(super) fn edge_props(&mut self, ctx: &egui::Context) {
        if !matches!(self.tool, Tool::Select | Tool::Connector) || matches!(self.popup, Popup::Tip | Popup::Shape | Popup::Projects) {
            return;
        }
        let Some((i, e)) = self.selected_edge() else { return };
        let e = e.clone();
        let g = self.glass();
        egui::Area::new(egui::Id::unique("edge-props"))
            .anchor(Align2::CENTER_TOP, vec2(0.0, 62.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                g.frame().inner_margin(egui::Margin::symmetric(10, 4)).show(ui, |ui| {
                    ui.spacing_mut().item_spacing = vec2(3.0, 0.0);
                    // --- Línea
                    ui.horizontal(|ui| {
                        row_label(ui, g, "Línea");
                        for c in PALETTE {
                            if theme::swatch(ui, c, e.stroke[..3] == c.to_array()[..3], g.dark).clicked() {
                                self.set_edge_stroke(i, c.to_array());
                            }
                        }
                        g.separator(ui);
                        for route in Route::ALL {
                            let tip = match route {
                                Route::Straight => "Línea recta de una figura a la otra",
                                Route::Orthogonal => "En codo: solo tramos horizontales y verticales",
                                Route::Curved => "Curva suave",
                            };
                            if toggle(ui, g, route.label(), e.route == route, tip) && e.route != route {
                                self.edit_selected_edge(|e| e.route = route);
                            }
                        }
                        g.separator(ui);
                        if toggle(ui, g, "Rayas", e.dashed, "Línea a rayas") {
                            self.edit_selected_edge(|e| e.dashed = !e.dashed);
                        }
                        // Grosor continuo: cambia al momento mientras se arrastra.
                        let mut w = e.line_width;
                        let r = theme::width_slider(ui, &mut w, 0.5, 20.0, 96.0, g).on_hover_text(format!("Línea: {w:.1} px"));
                        if r.changed() {
                            self.set_width_live(w);
                        }
                        if !(r.dragged() || r.hovered()) {
                            self.width_gesture = false;
                        }
                    });
                    // --- Puntas y etiqueta
                    ui.horizontal(|ui| {
                        row_label(ui, g, "Puntas");
                        for cap in Cap::ALL {
                            if cap_button(ui, g, cap, true, e.start_cap == cap).clicked() {
                                self.edit_selected_edge(|e| e.start_cap = cap);
                            }
                        }
                        if toggle(ui, g, "⇄", false, "Darle la vuelta: el inicio pasa a ser el final") {
                            self.edit_selected_edge(Edge::swap_direction);
                        }
                        for cap in Cap::ALL {
                            if cap_button(ui, g, cap, false, e.end_cap == cap).clicked() {
                                self.edit_selected_edge(|e| e.end_cap = cap);
                            }
                        }
                        g.separator(ui);
                        if toggle(ui, g, "A−", false, "Etiqueta más pequeña") && e.label_size > 8.0 {
                            self.edit_selected_edge(|e| e.label_size = (e.label_size - 1.0).max(8.0));
                        }
                        ui.label(egui::RichText::new(format!("{:.0}", e.label_size)).size(12.5).color(g.fg()));
                        if toggle(ui, g, "A+", false, "Etiqueta más grande") && e.label_size < 48.0 {
                            self.edit_selected_edge(|e| e.label_size = (e.label_size + 1.0).min(48.0));
                        }
                        if e.bend.is_some() && e.route == Route::Orthogonal {
                            g.separator(ui);
                            if toggle(ui, g, "Recolocar", false, "Devuelve el tramo central a su sitio automático") {
                                self.edit_selected_edge(|e| e.bend = None);
                            }
                        }
                    });
                });
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sin abrir ninguna ventana: se pintan los botones de las puntas (que
    /// usan el mismo código que los conectores de verdad) y el icono de la
    /// herramienta, y se comprueba que egui saca triángulos de ahí.
    #[test]
    fn cap_buttons_and_tool_icon_paint_headless() {
        let ctx = egui::Context::default();
        let g = Glass { dark: false };
        let mut out = ctx.run_ui(Default::default(), |ui| {
            for cap in Cap::ALL {
                cap_button(ui, g, cap, true, false);
                cap_button(ui, g, cap, false, true);
            }
            g.icon_button(ui, true, "Conector", Icon::Connector);
            toggle(ui, g, "Codo", true, "En codo");
            row_label(ui, g, "Línea");
        });
        out.textures_delta.clear();
        assert!(!ctx.tessellate(out.shapes, out.pixels_per_point).is_empty());
    }

    #[test]
    fn zones_do_not_offer_their_centre_as_an_anchor() {
        let zone = Node::new(1, crate::nodes::NodeKind::Zone, pos2(0.0, 0.0), [0, 0, 0, 255]);
        let caja = Node::new(2, crate::nodes::NodeKind::Rect, pos2(0.0, 0.0), [0, 0, 0, 255]);
        assert_eq!(offered_anchors(&zone).len(), 4);
        assert_eq!(offered_anchors(&caja).len(), 5);
    }
}
