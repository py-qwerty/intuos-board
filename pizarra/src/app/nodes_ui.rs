//! La interfaz de las figuras de diagrama ("nodos"): el panel «Figuras» para
//! crearlas, cómo se pintan, y cómo se seleccionan, mueven, redimensionan y
//! rotulan con la herramienta «Mover».
//!
//! Los datos y las matemáticas (formas, selección, tiradores, guías) están en
//! `nodes.rs`, sin interfaz y con tests. Esto es un submódulo de `app` para
//! poder usar los campos privados de `Pizarra` sin engordar `app.rs`.
//!
//! Vale igual para el ratón y para el lápiz de la tableta: `raw_input_hook`
//! convierte el lápiz en un puntero de egui, así que aquí solo se miran
//! respuestas de egui (clic, arrastre…), nunca las lecturas crudas del lápiz.

use super::*;
use crate::icons;
use crate::nodes::{self, Guide, Handle, Node, NodeKind, PathDraw};

/// Ancho del panel «Figuras» (con su marco) y dónde empieza.
const PANEL_W: f32 = 260.0;
const PANEL_X: f32 = 14.0;
const PANEL_TOP: f32 = 58.0;
/// Lado mínimo de una figura al redimensionar (mundo).
const MIN_SIZE: f32 = 12.0;
/// Distancia (en píxeles de pantalla) a la que actúa el imán de alineación.
const SNAP_PX: f32 = 6.0;
/// Radio (pantalla) en el que se "agarra" un tirador.
const HANDLE_GRAB: f32 = 9.0;

/// Una entrada del panel: qué figura crea y con qué texto y color nace.
#[derive(Clone)]
pub(super) struct Preset {
    kind: NodeKind,
    name: &'static str,
    /// Texto inicial (`None`: el que ponga `Node::new`).
    text: Option<&'static str>,
    /// Color propio (las zonas típicas); `None`: el color elegido en la barra.
    color: Option<[u8; 4]>,
    keywords: &'static [&'static str],
}

/// Todo el catálogo del panel, por grupos y en orden: «Básicas», «Zonas» y
/// después los grupos de la biblioteca de iconos.
fn catalog() -> Vec<(&'static str, Vec<Preset>)> {
    let basic = |kind, name, keywords| Preset { kind, name, text: None, color: None, keywords };
    let zone = |name, text, color, keywords| Preset { kind: NodeKind::Zone, name, text: Some(text), color, keywords };
    let mut out = vec![
        (
            "Básicas",
            vec![
                basic(NodeKind::Rect, "Rectángulo", &["caja", "cuadrado", "proceso", "rect"]),
                basic(NodeKind::RoundRect, "Redondeado", &["caja", "rectángulo", "inicio", "fin"]),
                basic(NodeKind::Ellipse, "Elipse", &["círculo", "óvalo", "circle"]),
                basic(NodeKind::Diamond, "Rombo", &["decisión", "condición", "diamond"]),
                basic(NodeKind::Cylinder, "Cilindro", &["base de datos", "bd", "almacén", "database"]),
                basic(NodeKind::Document, "Documento", &["archivo", "informe", "papel", "log"]),
                basic(NodeKind::Note, "Nota", &["adhesiva", "post-it", "comentario", "sticky"]),
                basic(NodeKind::Cloud, "Nube", &["internet", "cloud", "wan"]),
            ],
        ),
        (
            "Zonas",
            vec![
                zone("Zona", "Zona", None, &["contenedor", "grupo", "área", "segmento"]),
                zone("DMZ", "DMZ", Some([255, 149, 0, 255]), &["desmilitarizada", "perímetro", "zona"]),
                zone("LAN", "LAN", Some([40, 180, 80, 255]), &["red local", "interna", "zona"]),
                zone("VLAN", "VLAN 10", Some([175, 82, 222, 255]), &["red virtual", "segmento", "zona"]),
                zone("Subred", "Subred 10.0.0.0/24", Some([10, 132, 255, 255]), &["subnet", "red", "cidr", "zona"]),
                zone("Internet", "Internet", Some([255, 69, 58, 255]), &["wan", "exterior", "no confiable", "zona"]),
            ],
        ),
    ];
    for group in icons::groups() {
        let entries = icons::catalog()
            .iter()
            .filter(|i| i.group == group)
            .map(|i| Preset { kind: NodeKind::Icon(i.kind), name: i.name, text: None, color: None, keywords: i.keywords })
            .collect();
        out.push((group, entries));
    }
    out
}

/// Texto en minúsculas y sin tildes, para que el buscador no sea quisquilloso.
fn fold(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| match c {
            'á' | 'à' | 'ä' => 'a',
            'é' | 'è' | 'ë' => 'e',
            'í' | 'ì' | 'ï' => 'i',
            'ó' | 'ò' | 'ö' => 'o',
            'ú' | 'ù' | 'ü' => 'u',
            other => other,
        })
        .collect()
}

impl Preset {
    fn matches(&self, group: &str, query: &str) -> bool {
        query.is_empty() || fold(self.name).contains(query) || fold(group).contains(query) || self.keywords.iter().any(|k| fold(k).contains(query))
    }

    /// La figura que crea esta entrada, centrada en `center`.
    fn build(&self, id: u64, center: Pos2, color: [u8; 4]) -> Node {
        let mut n = Node::new(id, self.kind, center, self.color.unwrap_or(color));
        if let Some(t) = self.text {
            n.text = t.to_owned();
        }
        n
    }
}

/// Lo que se puede sacar del panel: una figura propia (`Preset`) o un icono
/// de un paquete importado (ver `packs_ui.rs`).
#[derive(Clone)]
pub(super) enum Entry {
    Preset(Preset),
    /// `id` es el `PackIcon::id` y `name`, su nombre oficial (la etiqueta).
    Pack { id: String, name: String },
}

impl Entry {
    /// La figura que crea, centrada en `center`.
    fn build(&self, id: u64, center: Pos2, color: [u8; 4]) -> Node {
        match self {
            Entry::Preset(p) => p.build(id, center, color),
            Entry::Pack { id: pack, name } => Node::new_pack(id, pack, name, center, color),
        }
    }

    fn kind(&self) -> NodeKind {
        match self {
            Entry::Preset(p) => p.kind,
            Entry::Pack { .. } => NodeKind::PackIcon,
        }
    }
}

/// Las figuras propias que casan con la búsqueda (`query` ya pasada por
/// `fold`), por grupos y sin los grupos que se quedan vacíos.
fn search_presets(query: &str) -> Vec<(&'static str, Vec<Preset>)> {
    catalog()
        .into_iter()
        .map(|(group, entries)| (group, entries.into_iter().filter(|p| p.matches(group, query)).collect::<Vec<_>>()))
        .filter(|(_, entries)| !entries.is_empty())
        .collect()
}

/// Qué se está haciendo con la figura agarrada.
enum NodeDragKind {
    /// Moverla. `carried` son los índices de lo que va con ella: lo escrito
    /// encima de una nota, o las figuras y trazos de dentro de una zona.
    Move { carried: Vec<usize> },
    Resize(Handle),
}

/// Arrastre en curso. Todo en coordenadas del mundo y respecto al principio
/// del arrastre: si el lienzo se mueve a mitad (gestos táctiles), no se descuadra.
struct NodeDrag {
    idx: usize,
    kind: NodeDragKind,
    /// Caja de la figura al empezar.
    start: Rect,
    /// Dónde se apoyó el puntero.
    press: Pos2,
    /// Cuánto se ha desplazado ya lo que va con la figura (`carried`): cada
    /// frame se le suma solo la diferencia.
    applied: Vec2,
}

/// Estado de las figuras que vive en `Pizarra`.
#[derive(Default)]
pub(super) struct NodesUi {
    /// Panel «Figuras» abierto.
    pub(super) panel: bool,
    search: String,
    drag: Option<NodeDrag>,
    /// Figura cuyo texto se está escribiendo (índice en `doc.items`).
    pub(super) editing: Option<usize>,
    focus_edit: bool,
    /// Guías de alineación del arrastre en curso.
    guides: Vec<Guide>,
    /// Entrada del panel que se está arrastrando hacia el lienzo.
    palette_drag: Option<Entry>,
    /// Se está arrastrando un deslizador (o el selector de color) de las
    /// propiedades: todo el gesto es UN solo paso de deshacer.
    props_gesture: bool,
}

pub(super) fn rgba(c: [u8; 4]) -> Color32 {
    Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3])
}

/// Pinta una lista de polilíneas de `nodes.rs`. `map` lleva sus puntos a la
/// pantalla y `scale` convierte los grosores (el zoom).
///
/// Son formas de egui (triángulos y líneas), no texturas: se ven nítidas a
/// cualquier zoom.
pub(super) fn paint_paths(painter: &egui::Painter, paths: &[PathDraw], map: impl Fn(Pos2) -> Pos2, scale: f32) {
    for p in paths {
        let pts: Vec<Pos2> = p.pts.iter().map(|q| map(*q)).collect();
        if pts.len() < 2 {
            continue;
        }
        if let Some(fill) = p.fill.filter(|_| p.closed && pts.len() >= 3) {
            let color = rgba(fill);
            let mut mesh = egui::epaint::Mesh::default();
            for q in &pts {
                mesh.colored_vertex(*q, color);
            }
            let n = pts.len() as u32;
            match p.hub {
                // Abanico de triángulos desde el centro: vale para todas las
                // figuras que "se ven enteras" desde ahí (también la nube).
                Some(hub) => {
                    mesh.colored_vertex(map(hub), color);
                    for k in 0..n {
                        mesh.add_triangle(n, k, (k + 1) % n);
                    }
                }
                None => {
                    for t in nodes::triangulate(&pts) {
                        mesh.add_triangle(t[0] as u32, t[1] as u32, t[2] as u32);
                    }
                }
            }
            painter.add(egui::Shape::mesh(mesh));
            // Una malla no suaviza sus bordes; si no lleva línea encima, se le
            // pasa una finísima del mismo color (solo si es opaco: sobre un
            // relleno translúcido se notaría más oscura).
            if p.stroke.is_none() && fill[3] == 255 {
                painter.add(egui::Shape::closed_line(pts.clone(), EStroke::new(1.0, color)));
            }
        }
        if let Some(stroke) = p.stroke.filter(|_| p.width > 0.0) {
            // Que a zoom muy bajo el borde no desaparezca.
            let s = EStroke::new((p.width * scale).max(0.8), rgba(stroke));
            if p.dashed {
                let mut line = pts.clone();
                if p.closed {
                    line.push(pts[0]);
                }
                let (dash, gap) = nodes::dash_pattern(p.width);
                painter.extend(egui::Shape::dashed_line(&line, s, (dash * scale).max(2.0), (gap * scale).max(1.5)));
            } else if p.closed {
                painter.add(egui::Shape::closed_line(pts, s));
            } else {
                painter.add(egui::Shape::line(pts, s));
            }
        }
    }
}

/// Miniatura de una entrada del panel dentro de `r` (pantalla).
fn paint_thumb(painter: &egui::Painter, r: Rect, preset: &Preset, color: [u8; 4]) {
    let mut n = preset.build(0, r.center(), color);
    // La figura a su proporción de verdad, encogida para caber en `r`.
    let size = preset.kind.default_size();
    let k = (r.width() / size.x).min(r.height() / size.y);
    n.set_rect(Rect::from_center_size(r.center(), size * k));
    n.line_width = 1.5;
    paint_paths(painter, &nodes::node_paths(&n), |p| p, 1.0);
}

impl Pizarra {
    // ------------------------------------------------------------ utilidades

    pub(super) fn node_at(&self, i: usize) -> Option<&Node> {
        match self.doc.items.get(i) {
            Some(Item::Node(n)) => Some(n),
            _ => None,
        }
    }

    /// La figura seleccionada (si lo seleccionado es una figura).
    pub(super) fn selected_node(&self) -> Option<(usize, &Node)> {
        let i = self.selected?;
        self.node_at(i).map(|n| (i, n))
    }

    pub(super) fn world_rect_to_screen(&self, origin: Pos2, r: Rect) -> Rect {
        Rect::from_min_max(self.to_screen(origin, r.min), self.to_screen(origin, r.max))
    }

    /// Olvida lo que estuviera a medias (al deshacer o cambiar de documento
    /// los índices ya no valen).
    pub(super) fn nodes_reset(&mut self) {
        self.nodes.drag = None;
        self.nodes.editing = None;
        self.nodes.guides.clear();
        self.nodes.palette_drag = None;
        self.edges_reset();
    }

    /// ¿Se está arrastrando una figura o escribiendo su texto? (Entonces los
    /// conectores no enseñan sus flechitas de conexión rápida.)
    pub(super) fn nodes_busy(&self) -> bool {
        self.nodes.drag.is_some() || self.nodes.editing.is_some()
    }

    /// Hueco que el panel «Figuras» ocupa por la izquierda (para apartar los
    /// avisos de abajo).
    pub(super) fn nodes_panel_inset(&self) -> f32 {
        if self.nodes.panel && !self.focus { PANEL_W + PANEL_X } else { 0.0 }
    }

    pub(super) fn toggle_nodes_panel(&mut self) {
        self.nodes.panel = !self.nodes.panel;
    }

    // ------------------------------------------------------------ crear y duplicar

    /// Crea la figura de `preset` centrada en `center` (mundo), la deja
    /// seleccionada y pasa a la herramienta «Mover» para poder ajustarla ya.
    fn add_node(&mut self, preset: &Entry, center: Pos2) {
        self.set_tool(Tool::Select); // también cierra el texto que hubiera a medias
        self.checkpoint();
        let id = self.doc.new_id();
        let c = self.color;
        let node = preset.build(id, center, [c.r(), c.g(), c.b(), 255]);
        self.doc.items.push(Item::Node(node));
        self.selected = Some(self.doc.items.len() - 1);
        self.popup = Popup::None;
    }

    /// Centro de la parte del lienzo que queda a la vista (sin el panel), en
    /// el mundo. Si ya hay una figura justo ahí, se corre un poco en diagonal
    /// para que no se apilen una encima de otra.
    fn free_view_center(&self) -> Pos2 {
        let screen = self.canvas_rect.center() + vec2(self.nodes_panel_inset() / 2.0, 0.0);
        let mut c = self.to_world(self.canvas_rect.min, screen);
        let taken = |c: Pos2| self.doc.items.iter().any(|it| matches!(it, Item::Node(n) if (n.rect().center() - c).length() < 1.0));
        let mut tries = 0;
        while taken(c) && tries < 50 {
            c += vec2(20.0, 20.0);
            tries += 1;
        }
        c
    }

    /// ⌘D: duplica la figura seleccionada un poco más abajo a la derecha
    /// (una nota, con lo que tenga escrito encima).
    pub(super) fn duplicate_selected_node(&mut self) {
        let Some((i, _)) = self.selected_node() else { return };
        self.finish_node_edit();
        self.checkpoint();
        self.selected = nodes::duplicate_node(&mut self.doc, i, vec2(20.0, 20.0));
    }

    // ------------------------------------------------------------ escribir encima

    /// Añade al documento un trazo recién terminado. Si se ha dibujado sobre
    /// una nota adhesiva, queda pegado a ella (ver `nodes::attach_stroke`).
    /// Todos los trazos nuevos entran por aquí.
    pub(super) fn push_stroke(&mut self, mut st: Stroke) {
        nodes::attach_stroke(&self.doc.items, &mut st);
        self.checkpoint();
        self.doc.items.push(Item::Stroke(st));
    }

    /// Tras mover un trazo a mano con «Mover»: si ahora está sobre otra nota
    /// (o sobre ninguna), cambia de dueña.
    pub(super) fn reattach_stroke(&mut self, i: usize) {
        if let Some(Item::Stroke(s)) = self.doc.items.get(i) {
            let parent = nodes::note_under(&self.doc.items, {
                let k = s.bounds();
                Rect::from_min_max(pos2(k[0], k[1]), pos2(k[2], k[3]))
            });
            if let Some(Item::Stroke(s)) = self.doc.items.get_mut(i) {
                s.parent = parent;
            }
        }
    }

    /// Después de borrar algo: se van también los trazos escritos sobre una
    /// nota que ya no existe, y los conectores enganchados a una figura
    /// borrada se quedan con ese extremo suelto (o se van, si pierden las
    /// dos). Los índices cambian, así que se suelta todo.
    pub(super) fn after_items_removed(&mut self) {
        nodes::remove_orphan_strokes(&mut self.doc.items);
        crate::edges::detach_dead_ends(&mut self.doc.items);
        self.leave_selection();
        self.nodes_reset();
    }

    // ------------------------------------------------------------ propiedades

    /// Cambia el color (no la opacidad) del borde de la figura `i`. Si el
    /// relleno era de ese mismo color, cambia con él.
    pub(super) fn set_node_stroke(&mut self, i: usize, c: [u8; 4]) {
        let Some(n) = self.node_at(i) else { return };
        if n.stroke[..3] == c[..3] {
            return;
        }
        self.checkpoint();
        if let Some(Item::Node(n)) = self.doc.items.get_mut(i) {
            if let Some(f) = &mut n.fill {
                if f[..3] == n.stroke[..3] {
                    f[..3].copy_from_slice(&c[..3]);
                }
            }
            n.stroke[..3].copy_from_slice(&c[..3]);
        }
    }

    /// Aplica un cambio a la figura seleccionada (un paso de deshacer).
    fn edit_selected_node(&mut self, change: impl FnOnce(&mut Node)) {
        let Some((i, _)) = self.selected_node() else { return };
        self.checkpoint();
        if let Some(Item::Node(n)) = self.doc.items.get_mut(i) {
            change(n);
        }
    }

    /// Igual, pero para cambios continuos (arrastrar un deslizador o el
    /// selector de color): solo el primer cambio del gesto guarda un paso de
    /// deshacer; si no, cada píxel de arrastre sería un «deshacer».
    fn edit_selected_node_smooth(&mut self, change: impl FnOnce(&mut Node)) {
        let Some((i, _)) = self.selected_node() else { return };
        if !self.nodes.props_gesture {
            self.checkpoint();
            self.nodes.props_gesture = true;
        }
        if let Some(Item::Node(n)) = self.doc.items.get_mut(i) {
            change(n);
        }
        self.dirty = true;
    }

    /// Propiedades de la figura seleccionada (bajo la barra de herramientas).
    /// Arriba el borde: color, opacidad, rayas, grosor y tamaño del texto.
    /// Abajo el relleno: color (de la paleta o cualquiera) y opacidad, del
    /// 0 % (hueca) al 100 % (maciza).
    pub(super) fn node_props(&mut self, ctx: &egui::Context) {
        if !ctx.input(|i| i.pointer.any_down()) {
            self.nodes.props_gesture = false;
        }
        if self.tool != Tool::Select || matches!(self.popup, Popup::Tip | Popup::Shape | Popup::Projects) {
            return;
        }
        let Some((i, n)) = self.selected_node() else { return };
        let n = n.clone();
        let g = self.glass();
        // Botón de texto que se queda marcado cuando la opción está puesta.
        let toggle = |ui: &mut egui::Ui, label: &str, on: bool, tip: &str| -> bool {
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
        };
        let label = |ui: &mut egui::Ui, text: &str| {
            let (rect, _) = ui.allocate_exact_size(vec2(50.0, 26.0), Sense::hover());
            ui.painter().text(rect.left_center(), Align2::LEFT_CENTER, text, FontId::proportional(11.5), g.dim());
        };
        // Deslizador de opacidad en tanto por ciento. Devuelve el valor nuevo
        // si se ha movido.
        let percent = |ui: &mut egui::Ui, value: u8, min: u32, tip: &str| -> Option<u8> {
            let mut pct = (value as f32 * 100.0 / 255.0).round() as u32;
            ui.spacing_mut().slider_width = 90.0;
            let resp = ui.add(egui::Slider::new(&mut pct, min..=100).suffix(" %")).on_hover_text(tip);
            resp.changed().then(|| (pct as f32 * 255.0 / 100.0).round() as u8)
        };
        // Opacidad con la que nace un relleno: una nota es papel macizo; lo
        // demás, un tinte suave.
        let fresh_alpha = if n.is_note() { 255 } else { nodes::TINT_ALPHA };
        egui::Area::new(egui::Id::unique("node-props"))
            .anchor(Align2::CENTER_TOP, vec2(0.0, 62.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                g.frame().inner_margin(egui::Margin::symmetric(10, 4)).show(ui, |ui| {
                    ui.spacing_mut().item_spacing = vec2(3.0, 0.0);
                    // --- Borde (y texto)
                    ui.horizontal(|ui| {
                        // Un icono importado no tiene borde (va a todo color):
                        // el color es solo el de su etiqueta.
                        let pack = n.kind == NodeKind::PackIcon;
                        label(ui, if n.is_note() { "Tinta" } else if pack { "Texto" } else { "Borde" });
                        for c in PALETTE {
                            if theme::swatch(ui, c, n.stroke[..3] == c.to_array()[..3], g.dark).clicked() {
                                self.set_node_stroke(i, c.to_array());
                            }
                        }
                        if !n.is_note() && !pack {
                            if let Some(a) = percent(ui, n.stroke[3], 10, "Opacidad del borde (el texto siempre se ve entero)") {
                                self.edit_selected_node_smooth(|n| n.stroke[3] = a);
                            }
                            g.separator(ui);
                            if toggle(ui, "Rayas", n.dashed, "Borde a rayas") {
                                self.edit_selected_node(|n| n.dashed = !n.dashed);
                            }
                            // Grosor continuo: cambia al momento mientras se arrastra.
                            let mut w = n.line_width;
                            let r = theme::width_slider(ui, &mut w, 0.5, 20.0, 96.0, g).on_hover_text(format!("Borde: {w:.1} px"));
                            if r.changed() {
                                self.set_width_live(w);
                            }
                            if !(r.dragged() || r.hovered()) {
                                self.width_gesture = false;
                            }
                        }
                        g.separator(ui);
                        if toggle(ui, "A−", false, "Letra más pequeña") && n.text_size > 8.0 {
                            self.edit_selected_node(|n| n.text_size = (n.text_size - 2.0).max(8.0));
                        }
                        ui.label(egui::RichText::new(format!("{:.0}", n.text_size)).size(12.5).color(g.fg()));
                        if toggle(ui, "A+", false, "Letra más grande") && n.text_size < 96.0 {
                            self.edit_selected_node(|n| n.text_size = (n.text_size + 2.0).min(96.0));
                        }
                    });
                    // --- Relleno
                    ui.horizontal(|ui| {
                        label(ui, if n.is_note() { "Papel" } else { "Relleno" });
                        // Las notas, con los colores clásicos de papel; el resto, con la paleta.
                        let choices: Vec<[u8; 3]> = if n.is_note() {
                            nodes::NOTE_PAPERS.to_vec()
                        } else {
                            PALETTE.iter().map(|c| [c.r(), c.g(), c.b()]).collect()
                        };
                        for c in choices {
                            let on = n.fill.is_some_and(|f| f[..3] == c);
                            if theme::swatch(ui, Color32::from_rgb(c[0], c[1], c[2]), on, g.dark).clicked() && !on {
                                self.edit_selected_node(|n| n.fill = Some([c[0], c[1], c[2], n.fill.map_or(fresh_alpha, |f| f[3])]));
                            }
                        }
                        ui.add_space(2.0);
                        // Cualquier otro color.
                        let mut rgb = n.fill.map_or([n.stroke[0], n.stroke[1], n.stroke[2]], |f| [f[0], f[1], f[2]]);
                        if ui.color_edit_button_srgb(&mut rgb).on_hover_text("Otro color de relleno").changed() {
                            self.edit_selected_node_smooth(|n| n.fill = Some([rgb[0], rgb[1], rgb[2], n.fill.map_or(fresh_alpha, |f| f[3])]));
                        }
                        ui.add_space(4.0);
                        if let Some(a) = percent(ui, n.fill.map_or(0, |f| f[3]), 0, "Opacidad del relleno: 0 % = hueca, 100 % = maciza") {
                            self.edit_selected_node_smooth(|n| {
                                // 0 % es "sin relleno"; al subir desde ahí se
                                // parte del color del borde.
                                n.fill = (a > 0).then(|| {
                                    let f = n.fill.unwrap_or(n.stroke);
                                    [f[0], f[1], f[2], a]
                                });
                            });
                        }
                        if n.is_note() {
                            g.separator(ui);
                            if toggle(ui, "Torcida", n.tilt != 0.0, "Un pelín inclinada, como pegada a mano") {
                                self.edit_selected_node(|n| {
                                    n.tilt = if n.tilt != 0.0 {
                                        0.0
                                    } else {
                                        // La suya de siempre (o 1,5° si le había tocado casi recta).
                                        let t = nodes::note_tilt(n.id);
                                        if t.abs() < 0.4 { 1.5 } else { t }
                                    };
                                });
                            }
                        }
                    });
                });
            });
    }

    // ------------------------------------------------------------ panel «Figuras»

    /// Panel lateral con todas las figuras: buscador arriba y, debajo, los
    /// grupos. Un clic coloca la figura en el centro de la vista; también se
    /// puede arrastrar hasta el sitio exacto del lienzo.
    pub(super) fn nodes_panel(&mut self, ctx: &egui::Context) {
        if !self.nodes.panel {
            self.nodes.palette_drag = None;
            return;
        }
        let g = self.glass();
        let screen = ctx.content_rect();
        let margin = 10.0;
        let inner = vec2(PANEL_W - 2.0 * margin, (screen.height() - PANEL_TOP - 14.0 - 2.0 * margin).max(120.0));
        let ink = {
            let c = self.color;
            [c.r(), c.g(), c.b(), 255]
        };
        let mut clicked: Option<Entry> = None;
        let mut close = false;
        let panel = egui::Area::new(egui::Id::unique("nodes-panel"))
            .fixed_pos(pos2(screen.min.x + PANEL_X, screen.min.y + PANEL_TOP))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                g.frame().inner_margin(egui::Margin::same(margin as i8)).show(ui, |ui| {
                    ui.set_width(inner.x);
                    ui.set_height(inner.y);
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("Figuras").size(14.0).strong().color(g.fg()));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if g.text_button(ui, "✕").on_hover_text("Cerrar  (N)").clicked() {
                                close = true;
                            }
                        });
                    });
                    self.packs_header(ui, g);
                    ui.add(egui::TextEdit::singleline(&mut self.nodes.search).hint_text("Buscar: servidor, dmz, eks, s3…").desired_width(f32::INFINITY));
                    ui.add_space(4.0);
                    // El mismo buscador vale para las figuras propias y para
                    // los iconos importados.
                    let raw = self.nodes.search.trim().to_owned();
                    let query = fold(&raw);
                    let mut found = false;
                    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                        for (group, shown) in search_presets(&query) {
                            found = true;
                            ui.add_space(6.0);
                            ui.label(egui::RichText::new(group).size(11.5).strong().color(g.dim()));
                            ui.add_space(2.0);
                            // Tres por fila: el panel es estrecho.
                            for row in shown.chunks(3) {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 4.0;
                                    for preset in row {
                                        let resp = palette_tile(ui, preset, g);
                                        if resp.clicked() {
                                            clicked = Some(Entry::Preset(preset.clone()));
                                        }
                                        if resp.drag_started() {
                                            self.nodes.palette_drag = Some(Entry::Preset(preset.clone()));
                                        }
                                    }
                                });
                            }
                        }
                        // Después de las propias, los iconos importados.
                        let pick = self.packs_list(ui, g, &raw);
                        found |= pick.found || raw.is_empty();
                        if pick.clicked.is_some() {
                            clicked = pick.clicked;
                        }
                        if pick.drag.is_some() {
                            self.nodes.palette_drag = pick.drag;
                        }
                        if !found {
                            ui.add_space(20.0);
                            ui.label(egui::RichText::new("No hay ninguna figura con ese nombre.").size(12.0).color(g.dim()));
                        }
                        ui.add_space(8.0);
                        ui.label(
                            egui::RichText::new(theme::keys("Clic: la pone en el centro.  Arrastra: la sueltas donde quieras.\nDespués: doble clic para escribir, tiradores para el tamaño (⇧ mantiene la proporción), ⌥ arrastrando o ⌘D para duplicar.\nPara unirlas: la herramienta «Conector» (C) o las flechitas azules que salen de la figura seleccionada."))
                                .size(10.5)
                                .color(g.dim()),
                        );
                    });
                });
            })
            .response
            .rect;
        if close {
            self.nodes.panel = false;
        }
        if let Some(preset) = clicked {
            let c = self.free_view_center();
            self.add_node(&preset, c);
        }

        // --- Arrastre desde el panel: la figura va "pegada" al puntero y se
        // crea al soltar sobre el papel.
        let Some(preset) = self.nodes.palette_drag.clone() else { return };
        let pointer = ctx.pointer_latest_pos();
        if ctx.input(|i| i.pointer.primary_down()) {
            if let Some(p) = pointer {
                let mut painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("node-ghost")));
                // A su tamaño real en el lienzo, para ver cuánto va a ocupar.
                let size = preset.kind().default_size() * self.zoom;
                let mut n = preset.build(0, p, ink);
                n.set_rect(Rect::from_center_size(p, size));
                n.line_width *= self.zoom;
                painter.set_opacity(0.6);
                paint_paths(&painter, &nodes::node_paths(&n), |q| q, 1.0);
                if n.kind == NodeKind::PackIcon {
                    let sq = n.icon_square();
                    let tex = self.pack_texture(ctx, n.pack.as_deref(), sq.width());
                    super::packs_ui::paint_pack_art(&painter, tex.as_ref(), sq);
                }
            }
            ctx.set_cursor_icon(CursorIcon::Grabbing);
            ctx.request_repaint_after(super::TICK);
        } else {
            self.nodes.palette_drag = None;
            // Solo cuenta si se suelta sobre el papel: ni en el panel ni en
            // otra barra flotante.
            let on_paper = |p: Pos2| self.canvas_rect.contains(p) && !panel.contains(p) && ctx.layer_id_at(p).is_none_or(|l| l.order == egui::Order::Background);
            if let Some(p) = pointer.filter(|p| on_paper(*p)) {
                let w = self.to_world(self.canvas_rect.min, p);
                self.add_node(&preset, w);
            }
        }
    }

    // ------------------------------------------------------------ pintar

    /// Pinta una figura y su texto. `hide_text`: se está escribiendo su texto
    /// (lo pinta el editor, no hace falta dos veces).
    pub(super) fn paint_node(&self, painter: &egui::Painter, origin: Pos2, n: &Node, hide_text: bool) {
        let visible = self.world_rect_to_screen(origin, n.bounds()).expand(4.0);
        if !visible.intersects(painter.clip_rect()) {
            return;
        }
        paint_paths(painter, &nodes::node_paths(n), |p| self.to_screen(origin, p), self.zoom);
        if n.kind == NodeKind::PackIcon {
            // Icono importado: su textura a todo color (sin teñir), del tamaño
            // que ocupa ahora mismo en pantalla para que se vea nítido. Si
            // falta el fichero o aún no está lista, el recuadro «?».
            let sq = self.world_rect_to_screen(origin, n.icon_square());
            let tex = self.pack_texture(painter.ctx(), n.pack.as_deref(), sq.width());
            super::packs_ui::paint_pack_art(painter, tex.as_ref(), sq);
        }
        if hide_text || n.text.is_empty() || n.text_size * self.zoom < 2.5 {
            return;
        }
        let (galley, pos) = self.node_galley(painter, origin, n, &n.text);
        let color = rgba(n.text_color());
        let ang = n.rotation();
        if ang == 0.0 {
            painter.galley(pos, galley, color);
        } else {
            // Nota inclinada: el texto gira con el papel, alrededor de su centro.
            let c = self.to_screen(origin, n.rect().center());
            let pos = nodes::rotate_about(pos, c, ang);
            painter.add(egui::epaint::TextShape::new(pos, galley, color).with_angle(ang));
        }
    }

    /// El texto de una figura ya partido en líneas y dónde va en pantalla.
    ///
    /// Con el texto centrado, egui coloca cada línea centrada alrededor de la
    /// `x` que se le da: por eso se le pasa el centro de la caja y no su borde.
    fn node_galley(&self, painter: &egui::Painter, origin: Pos2, n: &Node, text: &str) -> (Arc<egui::Galley>, Pos2) {
        let area = n.text_area();
        let r = self.world_rect_to_screen(origin, area.rect);
        let font = if n.is_note() { theme::hand_font(n.text_size * self.zoom) } else { FontId::proportional(n.text_size * self.zoom) };
        let mut job = egui::text::LayoutJob::simple(text.to_owned(), font, rgba(n.text_color()), r.width().max(1.0));
        if area.center_h {
            job.halign = egui::Align::Center;
        }
        let galley = painter.layout_job(job);
        let x = if area.center_h { r.center().x } else { r.min.x };
        let y = if area.center_v { r.center().y - galley.size().y / 2.0 } else { r.min.y };
        (galley, pos2(x, y))
    }

    /// Contorno de selección, los 8 tiradores y las guías de alineación.
    pub(super) fn paint_node_selection(&self, painter: &egui::Painter, origin: Pos2, n: &Node) {
        let r = self.world_rect_to_screen(origin, n.rect());
        painter.rect_stroke(r, 0.0, EStroke::new(1.2, ACCENT), egui::StrokeKind::Outside);
        // Mientras se escribe no hay tiradores: estorban al texto.
        if self.nodes.editing != self.selected {
            for h in Handle::ALL {
                let c = h.pos(r);
                painter.circle_filled(c, 4.5, Color32::WHITE);
                painter.circle_stroke(c, 4.5, EStroke::new(1.4, ACCENT));
            }
        }
        for gde in &self.nodes.guides {
            let (a, b) = (self.to_screen(origin, gde.a), self.to_screen(origin, gde.b));
            // Un poco más largas que las figuras que alinean, para que se vean.
            let len = (b - a).length();
            let dir = if len > 0.01 { (b - a) / len * 14.0 } else { Vec2::ZERO };
            painter.line_segment([a - dir, b + dir], EStroke::new(1.0, ACCENT));
        }
    }

    // ------------------------------------------------------------ seleccionar, mover, redimensionar

    /// Tirador de la figura seleccionada que hay bajo el punto `p` (pantalla).
    fn node_handle_at(&self, origin: Pos2, p: Pos2) -> Option<Handle> {
        let (_, n) = self.selected_node()?;
        let r = self.world_rect_to_screen(origin, n.rect());
        Handle::ALL
            .into_iter()
            .map(|h| (h, (h.pos(r) - p).length()))
            .filter(|(_, d)| *d <= HANDLE_GRAB)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(h, _)| h)
    }

    /// La parte de la herramienta «Mover» que trata con figuras. Devuelve
    /// `true` si este gesto era cosa suya (y `input_select` ya no debe hacer
    /// nada más con él).
    pub(super) fn nodes_input_select(&mut self, r: &egui::Response, painter: &egui::Painter, origin: Pos2) -> bool {
        let ctx = r.ctx.clone();
        let mods = ctx.input(|i| i.modifiers);

        // Flechita de "estirar" al pasar por un tirador.
        if self.nodes.drag.is_none() {
            if let Some(h) = r.hover_pos().and_then(|p| self.node_handle_at(origin, p)) {
                ctx.set_cursor_icon(match h {
                    Handle::NW | Handle::SE => CursorIcon::ResizeNwSe,
                    Handle::NE | Handle::SW => CursorIcon::ResizeNeSw,
                    Handle::N | Handle::S => CursorIcon::ResizeVertical,
                    Handle::E | Handle::W => CursorIcon::ResizeHorizontal,
                });
            }
        }

        // --- Doble clic: escribir el texto de la figura, en su sitio.
        if r.double_clicked() {
            self.finish_text_edit(); // puede borrar un texto vacío: antes de buscar por índice
            self.finish_node_edit();
            if let Some(i) = r.interact_pointer_pos().and_then(|p| self.hit_test(painter, origin, p)) {
                if self.node_at(i).is_some() {
                    self.checkpoint();
                    self.selected = Some(i);
                    self.nodes.editing = Some(i);
                    self.nodes.focus_edit = true;
                    return true;
                }
            }
        }

        // --- Empieza un arrastre: ¿sobre un tirador o sobre una figura?
        if r.drag_started_by(PointerButton::Primary) {
            self.finish_text_edit();
            self.finish_node_edit();
            // Donde se apoyó el puntero, no donde egui detectó el arrastre.
            let p0 = ctx.input(|i| i.pointer.press_origin()).or(r.interact_pointer_pos());
            if let Some(p0) = p0 {
                let handle = self.node_handle_at(origin, p0);
                let target = match handle {
                    Some(_) => self.selected,
                    None => self.hit_test(painter, origin, p0).filter(|&i| self.node_at(i).is_some()),
                };
                if let Some(mut i) = target {
                    self.checkpoint();
                    // ⌥ + arrastrar: se mueve una copia y la original se queda
                    // (una nota se copia con lo escrito encima; una zona, sola).
                    let copying = handle.is_none() && mods.alt;
                    if copying {
                        i = nodes::duplicate_node(&mut self.doc, i, Vec2::ZERO).unwrap_or(i);
                    }
                    self.selected = Some(i);
                    let kind = match handle {
                        Some(h) => NodeDragKind::Resize(h),
                        // La copia de una zona no se lleva lo que hay dentro
                        // de la original (que está justo debajo al empezar).
                        None if copying && self.node_at(i).is_some_and(|n| n.is_zone()) => NodeDragKind::Move { carried: Vec::new() },
                        None => NodeDragKind::Move { carried: nodes::carried_items(&self.doc.items, i) },
                    };
                    if let Some(n) = self.node_at(i) {
                        self.nodes.drag = Some(NodeDrag { idx: i, kind, start: n.rect(), press: self.to_world(origin, p0), applied: Vec2::ZERO });
                        self.drag = None;
                    }
                }
            }
        }

        let Some(mut drag) = self.nodes.drag.take() else { return false };
        if r.dragged_by(PointerButton::Primary) {
            if let Some(p) = r.interact_pointer_pos() {
                self.apply_node_drag(&mut drag, self.to_world(origin, p), mods);
            }
            ctx.set_cursor_icon(match drag.kind {
                NodeDragKind::Move { .. } => CursorIcon::Grabbing,
                NodeDragKind::Resize(_) => CursorIcon::Crosshair,
            });
        }
        if r.drag_stopped() {
            self.nodes.guides.clear();
            self.dirty = true;
        } else {
            self.nodes.drag = Some(drag);
        }
        true
    }

    /// Coloca la figura arrastrada según dónde está ahora el puntero (`w`, mundo).
    fn apply_node_drag(&mut self, drag: &mut NodeDrag, w: Pos2, mods: egui::Modifiers) {
        let delta = w - drag.press;
        // Las demás figuras, contra las que se alinea. ⌘ desactiva el imán.
        let skip = |j: usize| {
            j == drag.idx
                || match &drag.kind {
                    NodeDragKind::Move { carried } => carried.contains(&j),
                    NodeDragKind::Resize(_) => false,
                }
        };
        let others: Vec<Rect> = if mods.command {
            Vec::new()
        } else {
            self.doc.items.iter().enumerate().filter(|(j, _)| !skip(*j)).filter_map(|(_, it)| if let Item::Node(n) = it { Some(n.rect()) } else { None }).collect()
        };
        let tol = SNAP_PX / self.zoom;
        let min = MIN_SIZE.min(drag.start.width()).min(drag.start.height()).max(1.0);
        let (rect, guides) = match &drag.kind {
            NodeDragKind::Move { .. } => {
                let moved = drag.start.translate(delta);
                let (d, guides) = nodes::snap_move(moved, &others, tol);
                (moved.translate(d), guides)
            }
            // Con ⇧ (proporción fija) no hay imán: tiraría de un solo eje.
            NodeDragKind::Resize(h) if mods.shift => (nodes::resize(drag.start, *h, delta, true, min), Vec::new()),
            NodeDragKind::Resize(h) => nodes::snap_resize(nodes::resize(drag.start, *h, delta, false, min), *h, &others, tol, min),
        };
        self.nodes.guides = guides;
        let total = rect.min - drag.start.min;
        if let Some(Item::Node(n)) = self.doc.items.get_mut(drag.idx) {
            n.set_rect(rect);
        }
        if let NodeDragKind::Move { carried } = &drag.kind {
            // Lo que va con la figura avanza lo mismo que ella desde el frame anterior.
            let step = total - drag.applied;
            if step != Vec2::ZERO {
                for &j in carried {
                    if let Some(it) = self.doc.items.get_mut(j) {
                        nodes::translate_item(it, step);
                    }
                }
            }
            drag.applied = total;
        }
    }

    /// Se llama una vez por frame desde `canvas`, después de las herramientas.
    /// Es el seguro (como el de `pen_stroke` y el de «Formas»): que nunca se
    /// quede una figura pegada al puntero ni un índice apuntando a otra cosa.
    pub(super) fn nodes_tick(&mut self, ctx: &egui::Context) {
        if self.nodes.drag.is_some() && (self.effective_tool() != Tool::Select || !ctx.input(|i| i.pointer.primary_down())) {
            self.nodes.drag = None;
            self.nodes.guides.clear();
        }
        if self.nodes.drag.is_none() && !self.nodes.guides.is_empty() {
            self.nodes.guides.clear();
        }
        if self.nodes.editing.is_some_and(|i| self.node_at(i).is_none()) {
            self.nodes.editing = None;
        }
        if self.selected.is_some_and(|i| i >= self.doc.items.len()) {
            self.leave_selection();
        }
    }

    // ------------------------------------------------------------ escribir el texto

    pub(super) fn finish_node_edit(&mut self) {
        if self.nodes.editing.take().is_some() {
            self.dirty = true;
        }
    }

    /// Editor del texto de una figura, colocado justo donde va el texto:
    /// centrado dentro de la forma, bajo el icono o en el título de la zona.
    pub(super) fn node_text_editor(&mut self, ctx: &egui::Context, painter: &egui::Painter, origin: Pos2) {
        let Some(i) = self.nodes.editing else { return };
        let Some(n) = self.node_at(i).cloned() else {
            self.nodes.editing = None;
            return;
        };
        let area = n.text_area();
        let r = self.world_rect_to_screen(origin, area.rect);
        let size = (n.text_size * self.zoom).max(6.0);
        let font = if n.is_note() { theme::hand_font(size) } else { FontId::proportional(size) };
        let mut text = n.text.clone();
        let focus = std::mem::take(&mut self.nodes.focus_edit);
        // Alto del texto actual, para centrarlo en vertical como quedará luego.
        let (galley, _) = self.node_galley(painter, origin, &n, if text.is_empty() { " " } else { &text });
        let top = if area.center_v { r.center().y - galley.size().y / 2.0 } else { r.min.y };
        let width = r.width().max(40.0);
        let left = r.center().x - width / 2.0;

        let mut done = false;
        egui::Area::new(egui::Id::unique("node-text-editor"))
            .fixed_pos(pos2(left, top))
            .order(egui::Order::Middle)
            .show(ctx, |ui| {
                ui.set_width(width);
                let edit = egui::TextEdit::multiline(&mut text)
                    .font(font)
                    .text_color(rgba(n.text_color()))
                    .frame(egui::Frame::NONE)
                    .margin(egui::Margin::ZERO)
                    .desired_rows(1)
                    .desired_width(width)
                    .align(if area.center_h { Align2::CENTER_TOP } else { Align2::LEFT_TOP })
                    .hint_text("Escribe…");
                let out = ui.add(edit);
                ui.painter().rect_stroke(out.rect.expand(3.0), 5.0, EStroke::new(1.0, ACCENT.linear_multiply(0.7)), egui::StrokeKind::Outside);
                if focus {
                    out.request_focus();
                }
                if out.lost_focus() || ui.input(|i| i.key_pressed(Key::Escape)) {
                    done = true;
                }
            });

        if let Some(Item::Node(node)) = self.doc.items.get_mut(i) {
            if node.text != text {
                node.text = text;
                self.dirty = true;
            }
        }
        if done {
            self.finish_node_edit();
        }
    }
}

/// Una casilla del panel: miniatura de la figura y su nombre debajo.
fn palette_tile(ui: &mut egui::Ui, preset: &Preset, g: Glass) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(77.0, 80.0), Sense::click_and_drag());
    // Lo que queda fuera de la vista no se pinta (como en `pack_tile`). Con el
    // panel abierto, al dibujar hay un frame por cada paquete del lápiz
    // (~133/s), y cada casilla es una miniatura vectorial más su texto.
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let p = ui.painter();
    if resp.hovered() || resp.dragged() {
        p.rect_filled(rect, 10.0, ACCENT.linear_multiply(0.16));
    }
    // Con el color de la interfaz (se ve bien en claro y en oscuro); las zonas
    // con color propio (DMZ, LAN…) salen con el suyo.
    let fg = g.fg();
    let color = [fg.r(), fg.g(), fg.b(), 255];
    let thumb = Rect::from_center_size(rect.center() - vec2(0.0, 12.0), vec2(48.0, 38.0));
    paint_thumb(&p.with_clip_rect(rect), thumb, preset, color);
    // Nombre: centrado, como mucho dos líneas.
    let mut job = egui::text::LayoutJob::simple(preset.name.to_owned(), FontId::proportional(10.5), g.fg(), rect.width() - 4.0);
    job.halign = egui::Align::Center;
    job.wrap.max_rows = 2;
    let galley = p.layout_job(job);
    p.galley(pos2(rect.center().x, rect.max.y - 27.0), galley, g.fg());
    resp.on_hover_text(format!("{}  ·  clic o arrastrar al lienzo", preset.name))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sin abrir ninguna ventana: se pinta una vez cada casilla del panel
    /// (miniatura + nombre) y se comprueba que egui saca triángulos de ahí.
    #[test]
    fn every_palette_entry_paints_headless() {
        let ctx = egui::Context::default();
        let mut tiles = 0;
        let mut out = ctx.run_ui(Default::default(), |ui| {
            for (_, entries) in catalog() {
                for preset in &entries {
                    palette_tile(ui, preset, Glass { dark: false });
                    tiles += 1;
                }
            }
        });
        assert!(tiles >= 8 + 6 + icons::catalog().len());
        // (La textura de la fuente que egui querría subir a la GPU: aquí no hay GPU.)
        out.textures_delta.clear();
        let meshes = ctx.tessellate(out.shapes, out.pixels_per_point);
        assert!(!meshes.is_empty());
    }

    #[test]
    fn search_ignores_case_and_accents_and_looks_at_keywords_and_groups() {
        let all = catalog();
        let find = |q: &str| -> Vec<&'static str> {
            let q = fold(q);
            let mut names = Vec::new();
            for (g, entries) in &all {
                names.extend(entries.iter().filter(|p| p.matches(g, &q)).map(|p| p.name));
            }
            // La versión que usa el panel da lo mismo, ya agrupado.
            assert_eq!(search_presets(&q).iter().map(|(_, e)| e.len()).sum::<usize>(), names.len());
            names
        };
        assert!(find("ROMBO").contains(&"Rombo"));
        assert!(find("rectangulo").contains(&"Rectángulo"), "sin tilde también");
        assert!(find("sticky").contains(&"Nota"), "por palabra clave");
        assert_eq!(find("zonas").len(), 6, "por nombre de grupo");
        assert!(find("xyzzy").is_empty());
        assert_eq!(find("").len(), all.iter().map(|(_, e)| e.len()).sum::<usize>());
    }

    /// El buscador del panel junta las figuras propias y los iconos de los
    /// paquetes importados (aquí, uno fabricado: los oficiales no se pueden
    /// meter en el repositorio).
    #[test]
    fn one_search_finds_built_in_figures_and_imported_icons() {
        use crate::iconpacks::{self, IconPacks};
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("Icon-package_01302026");
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64"><rect width="64" height="64" fill="#f90"/></svg>"##;
        for rel in [
            "Arch_Containers/64/Arch_Amazon-Elastic-Kubernetes-Service_64.svg",
            "Arch_Storage/64/Arch_Amazon-Simple-Storage-Service_64.svg",
            "Arch_Database/64/Arch_Amazon-Aurora_64.svg",
        ] {
            let p = src.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, svg).unwrap();
        }
        let mut lib = IconPacks::new(tmp.path().join("Iconos"));
        lib.import(&src, Some("AWS")).unwrap();
        let packs = lib.scan();
        // Lo mismo que hace el panel con lo escrito en el buscador.
        let find = |typed: &str| -> (Vec<&'static str>, Vec<String>) {
            let own = search_presets(&fold(typed.trim())).into_iter().flat_map(|(_, e)| e).map(|p| p.name).collect();
            let imported = iconpacks::search_in(&packs, typed.trim(), super::super::packs_ui::SEARCH_LIMIT).into_iter().map(|i| packs[i].name.clone()).collect();
            (own, imported)
        };
        // Una palabra que está en los dos sitios: salen los dos.
        let (own, imported) = find("database");
        assert!(own.contains(&"Cilindro"), "{own:?}");
        assert_eq!(imported, vec!["Amazon Aurora"]);
        // Siglas de un servicio: solo el icono importado.
        let (own, imported) = find("EKS");
        assert!(own.is_empty());
        assert_eq!(imported, vec!["Amazon Elastic Kubernetes Service"]);
        assert_eq!(find("s3").1, vec!["Amazon Simple Storage Service"]);
        // Una figura propia: solo ella.
        let (own, imported) = find("rombo");
        assert_eq!((own, imported.len()), (vec!["Rombo"], 0));
        assert_eq!(find("xyzzy"), (vec![], vec![]));
        // Lo encontrado se coloca como una figura más, con su nombre oficial.
        let hit = &packs[iconpacks::search_in(&packs, "eks", 1)[0]];
        let n = Entry::Pack { id: hit.id.clone(), name: hit.name.clone() }.build(7, pos2(50.0, 50.0), [1, 2, 3, 255]);
        assert_eq!((n.kind, n.pack.as_deref(), n.text.as_str()), (NodeKind::PackIcon, Some(hit.id.as_str()), "Amazon Elastic Kubernetes Service"));
        assert_eq!((n.rect().center(), n.rect().size(), n.stroke), (pos2(50.0, 50.0), vec2(72.0, 72.0), [1, 2, 3, 255]));
    }

    #[test]
    fn presets_build_ready_to_use_nodes() {
        let all = catalog();
        let zonas = &all.iter().find(|(g, _)| *g == "Zonas").unwrap().1;
        let dmz = zonas.iter().find(|p| p.name == "DMZ").unwrap().build(3, pos2(0.0, 0.0), [1, 2, 3, 255]);
        assert_eq!((dmz.text.as_str(), dmz.dashed, dmz.stroke), ("DMZ", true, [255, 149, 0, 255]));
        assert_eq!(dmz.fill, Some(nodes::tint(dmz.stroke)), "tinte suave de su color (15 %)");
        // Una figura básica nace con el color elegido en la barra.
        let caja = all[0].1[0].build(4, pos2(50.0, 50.0), [1, 2, 3, 255]);
        assert_eq!((caja.stroke, caja.rect().center()), ([1, 2, 3, 255], pos2(50.0, 50.0)));
    }
}
