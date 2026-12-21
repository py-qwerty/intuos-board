//! Interfaz y lógica de la pizarra.

use crate::background::{self, Background, Paper, Pattern};
use crate::edges;
use crate::ink::{self, InkBuilder, InkSettings, PenAction, Tip, Transform};
use crate::model::*;
use crate::theme::{self, ACCENT, Glass, Icon};
use crate::model::Layout;
use crate::pen::{self, PenReader, PenSample};
use crate::projects;
use crate::tablet;
use crate::gestures::Action;
use crate::touch::{self, TouchPad};
use eframe::egui::{
    self, Align2, Color32, CursorIcon, Event, FontId, Key, PointerButton, Pos2, Rect, Sense,
    Stroke as EStroke, TextureHandle, Vec2, pos2, vec2,
};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

mod shapes_ui;
mod buttons_ui;
mod nodes_ui;
mod packs_ui;
mod edges_ui;
mod ai_ui;
mod chat_ui;
mod cleanup_ui;
mod lazo_ui;

const PALETTE: [Color32; 7] = [
    Color32::from_rgb(28, 28, 30),
    Color32::from_rgb(10, 132, 255),
    Color32::from_rgb(255, 69, 58),
    Color32::from_rgb(48, 209, 88),
    Color32::from_rgb(255, 159, 10),
    Color32::from_rgb(191, 90, 242),
    Color32::from_rgb(250, 250, 250),
];
/// Grosores del lápiz y tamaños de texto que ofrece la barra.
const WIDTHS: [f32; 4] = [1.5, 3.0, 6.0, 12.0];
const TEXT_SIZES: [f32; 4] = [18.0, 28.0, 44.0, 72.0];
const AUTOSAVE_SECS: f64 = 5.0;
/// Pausa mínima entre frames de una animación o un reloj (≈ 140 fps). En el
/// modo de baja latencia no hay vsync que frene: un `request_repaint()` en
/// cada frame pintaría miles por segundo. El lápiz no pasa por aquí: cada
/// paquete pide su frame al momento desde el hilo lector.
pub(crate) const TICK: std::time::Duration = std::time::Duration::from_millis(7);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tool {
    Pen,
    Highlighter,
    Eraser,
    Text,
    Select,
    /// Formas: líneas, flechas, rectángulos… (ver `app/shapes_ui.rs`).
    Shape,
    /// Conector: une figuras con flechas (ver `app/edges_ui.rs`).
    Connector,
}

/// La selección es temporal. Cambiar de objeto o insertar otro SVG
/// mientras se selecciona conserva la herramienta de origen.
#[derive(Default)]
struct SelectionReturn(Option<Tool>);

impl SelectionReturn {
    fn switch(&mut self, current: &mut Tool, next: Tool) {
        if next != Tool::Select {
            self.0 = None;
        } else if *current != Tool::Select {
            self.0 = Some(*current);
        }
        *current = next;
    }

    fn restore(&mut self, current: &mut Tool) {
        if let Some(previous) = self.0.take() {
            *current = previous;
        }
    }
}

impl Tool {
    const ALL: [Tool; 7] = [Tool::Pen, Tool::Highlighter, Tool::Eraser, Tool::Shape, Tool::Connector, Tool::Text, Tool::Select];
    fn icon(self) -> Icon {
        match self {
            Tool::Pen => Icon::Pen,
            Tool::Highlighter => Icon::Highlighter,
            Tool::Eraser => Icon::Eraser,
            Tool::Text => Icon::Text,
            Tool::Select => Icon::Select,
            Tool::Shape => Icon::Shapes,
            Tool::Connector => Icon::Connector,
        }
    }
    fn tip(self) -> &'static str {
        match self {
            Tool::Pen => "Lápiz  (P)",
            Tool::Highlighter => "Rotulador  (R)",
            Tool::Eraser => "Goma  (E)",
            Tool::Text => "Texto  (T)",
            Tool::Select => "Mover y redimensionar  (V)",
            Tool::Shape => "Formas: línea, flecha, rectángulo…  (F)",
            Tool::Connector => "Conector: arrastra de una figura a otra para unirlas  (C)",
        }
    }
    fn key(self) -> Key {
        match self {
            Tool::Pen => Key::P,
            Tool::Highlighter => Key::R,
            Tool::Eraser => Key::E,
            Tool::Text => Key::T,
            Tool::Select => Key::V,
            Tool::Shape => Key::F,
            Tool::Connector => Key::C,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Popup {
    None,
    Background,
    Menu,
    Ink,
    Projects,
    Tip,
    Buttons,
    Shape,
    Ai,
}

/// Formulario abierto en el gestor de proyectos.
#[derive(Clone, PartialEq, Default)]
enum Form {
    #[default]
    None,
    NewProject,
    NewFolder,
    Rename(PathBuf),
}

/// Estado del gestor de proyectos y carpetas.
#[derive(Default)]
struct ProjectsUi {
    dir: PathBuf,
    entries: Vec<projects::Entry>,
    form: Form,
    name: String,
    layout: Layout,
    focus_name: bool,
}

/// Estadísticas del último frame (panel de rendimiento).
#[derive(Default)]
struct Perf {
    paint_ms: f32,
    visible: usize,
    vertices: usize,
}

/// Qué se está arrastrando con la herramienta Mover.
enum DragOp {
    Move(usize),
    Resize(usize),
}

pub struct Pizarra {
    /// Detector guiado de los botones de la tableta.
    btn: buttons_ui::ButtonDetector,
    ai: ai_ui::AiPanel,
    /// Chat con Claude (panel a la derecha).
    chat: chat_ui::ChatState,
    cleanup: cleanup_ui::CleanupState,
    lasso: lazo_ui::LassoState,
    doc: Doc,
    undo: Vec<Doc>,
    redo: Vec<Doc>,

    tool: Tool,
    selection_return: SelectionReturn,
    color: Color32,
    width: f32,
    text_size: f32,

    // Vista: pantalla = origen_lienzo + offset + mundo * zoom
    offset: Vec2,
    zoom: f32,
    canvas_rect: Rect,

    builder: Option<InkBuilder>,
    /// Herramienta «Formas» y forma automática.
    shapes: shapes_ui::ShapesUi,
    /// Figuras de diagrama: panel, arrastre y edición (ver `app/nodes_ui.rs`).
    nodes: nodes_ui::NodesUi,
    /// Iconos importados (AWS, Azure…): catálogo y texturas (ver `app/packs_ui.rs`).
    packs: packs_ui::PacksUi,
    /// Conectores entre figuras: arrastre y edición (ver `app/edges_ui.rs`).
    edges: edges_ui::EdgesUi,
    ink: InkSettings,
    last_frame_t: f64,
    perf: Perf,
    erase_snapshot: Option<Doc>,
    /// Relaciones a las que la goma ha quitado la etiqueta en este gesto.
    erase_spared: std::collections::HashSet<u64>,
    /// ¿Ha borrado algo el gesto de goma en curso?
    erase_changed: bool,
    editing_text: Option<usize>,
    focus_text: bool,
    selected: Option<usize>,
    drag: Option<DragOp>,

    popup: Popup,
    touch: TouchPad,
    pen: PenReader,
    /// Lecturas del lápiz de este frame, ya en coordenadas de la ventana.
    pen_frame: Vec<(Pos2, PenSample)>,
    pen_prev: Option<PenSample>,
    pen_pos: Option<Pos2>,
    pen_down: bool,
    pen_pan_last: Option<Pos2>,
    /// Última vez (segundos) que el lápiz estuvo cerca: rechazo de palma.
    pen_last_near: f64,
    /// Última vez que la punta del lápiz tocaba (para el rechazo de palma).
    pen_last_tip: f64,
    /// Centro del gesto táctil en pantalla (se marca con una cruz).
    touch_center: Option<Pos2>,
    /// «Un dedo = ratón»: lleva los decimales y la aceleración de la flecha.
    finger_mouse: crate::syscursor::FingerMouse,
    /// El ratón está sobre el lienzo (no sobre un panel).
    canvas_hovered: bool,
    /// Encuadrar el documento en cuanto se conozca el tamaño del lienzo.
    fit_on_next_frame: bool,
    /// El clic (o el toque del lápiz) que cerró un panel no debe pintar:
    /// se ignora la herramienta hasta que se suelte.
    swallow_press: bool,
    /// Arrastre del grosor en curso: solo guarda un paso de deshacer.
    width_gesture: bool,
    /// El trazo en curso lo empezó el lápiz de la tableta.
    pen_stroke: bool,
    /// Se usó la tableta (lápiz o táctil): la flecha del ratón queda oculta
    /// hasta que se vuelva a mover el ratón o el trackpad de verdad.
    tablet_mode: bool,
    /// Última posición real del ratón y cuánto se ha movido desde que se
    /// entró en modo tableta (para no salir por un temblor de 1 px).
    mouse_last: Option<Pos2>,
    mouse_travel: f32,
    /// Velocidad del lienzo (px/s) para la inercia propia.
    pan_vel: Vec2,
    /// Se puede deslizar: los dedos se han levantado.
    glide: bool,
    /// El último movimiento vino del táctil de la tableta (si no, del trackpad).
    pan_from_tablet: bool,
    /// Modo foco: paneles ocultos.
    focus: bool,
    /// Modo debug: mapa de la tableta, lápiz, dedos, palmas, eventos.
    debug: bool,
    last_buttons: u8,
    debug_log: std::collections::VecDeque<(f64, String)>,

    textures: HashMap<u64, TextureHandle>,
    /// Páginas del PDF de fondo ya dibujadas (ver `pdf_doc.rs`).
    pdf: crate::pdf_doc::PdfView,
    file: Option<PathBuf>,
    pm: ProjectsUi,
    dirty: bool,
    last_autosave: f64,
    status: Option<(String, f64)>,
}

impl Pizarra {
    /// Los dedos sobre el táctil esconden la flecha, salvo un solo dedo con
    /// «un dedo = ratón» (entonces el dedo es el ratón).
    fn touch_hides_arrow(&self) -> bool {
        self.touch.fingers > 0 && !(self.ink.one_finger_mouse && self.touch.fingers == 1)
    }

    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::install_fonts(&cc.egui_ctx);
        let mut app = Self {
            doc: Doc::default(),
            undo: Vec::new(),
            redo: Vec::new(),
            tool: Tool::Pen,
            selection_return: Default::default(),
            color: PALETTE[0],
            width: WIDTHS[1],
            text_size: TEXT_SIZES[1],
            offset: Vec2::ZERO,
            zoom: 1.0,
            canvas_rect: Rect::NOTHING,
            builder: None,
            shapes: Default::default(),
            nodes: Default::default(),
            packs: Default::default(),
            edges: Default::default(),
            ink: InkSettings::load(),
            last_frame_t: 0.0,
            perf: Perf::default(),
            erase_snapshot: None,
            erase_spared: Default::default(),
            erase_changed: false,
            editing_text: None,
            focus_text: false,
            selected: None,
            drag: None,
            popup: Popup::None,
            touch: TouchPad::start(cc.egui_ctx.clone()),
            pen: PenReader::start(cc.egui_ctx.clone()),
            pen_frame: Vec::new(),
            pen_prev: None,
            pen_pos: None,
            pen_down: false,
            pen_pan_last: None,
            pen_last_near: f64::MIN,
            pen_last_tip: f64::MIN,
            touch_center: None,
            finger_mouse: Default::default(),
            canvas_hovered: false,
            fit_on_next_frame: false,
            swallow_press: false,
            width_gesture: false,
            pen_stroke: false,
            tablet_mode: false,
            mouse_last: None,
            mouse_travel: 0.0,
            pan_vel: Vec2::ZERO,
            glide: false,
            pan_from_tablet: false,
            focus: false,
            debug: false,
            last_buttons: 0,
            debug_log: Default::default(),
            textures: HashMap::new(),
            pdf: Default::default(),
            file: None,
            pm: ProjectsUi::default(),
            btn: Default::default(),
            ai: Default::default(),
            chat: Default::default(),
            cleanup: Default::default(),
            lasso: Default::default(),
            dirty: false,
            last_autosave: 0.0,
            status: None,
        };
        let last = projects::last_project();
        let source = last.clone().or_else(autosave_path);
        if let Some(doc) = source
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| serde_json::from_slice::<Doc>(&b).ok())
        {
            app.doc = doc;
            if app.doc.background.paper.is_dark() {
                app.color = PALETTE[6];
            }
            match &last {
                Some(p) => app.flash(format!("Abierto · {}", project_name(p)), 0.0),
                None => app.flash("Recuperado tu último trabajo", 0.0),
            }
            app.file = last;
            app.fit_on_next_frame = app.doc.layout.is_pages();
        }
        // Se empieza siempre en el gestor de proyectos. Si aún no hay ninguno,
        // directamente con el formulario de "Nuevo proyecto" abierto.
        let empty = projects::list(&projects::root()).is_empty();
        app.open_projects(if empty { Form::NewProject } else { Form::None });
        app.apply_visuals(&cc.egui_ctx);
        app
    }

    fn glass(&self) -> Glass {
        Glass { dark: self.doc.background.paper.is_dark() }
    }

    fn apply_visuals(&self, ctx: &egui::Context) {
        let dark = self.doc.background.paper.is_dark();
        let mut v = if dark { egui::Visuals::dark() } else { egui::Visuals::light() };
        v.selection.bg_fill = ACCENT.linear_multiply(0.35);
        v.window_corner_radius = egui::CornerRadius::same(14);
        ctx.set_visuals(v);
    }

    // ---------------------------------------------------------------- utilidades

    fn to_screen(&self, origin: Pos2, p: Pos2) -> Pos2 {
        origin + self.offset + p.to_vec2() * self.zoom
    }
    fn to_world(&self, origin: Pos2, s: Pos2) -> Pos2 {
        ((s - origin - self.offset) / self.zoom).to_pos2()
    }

    /// Zoom manteniendo fijo el punto de pantalla `anchor`.
    fn zoom_at(&mut self, anchor: Pos2, factor: f32) {
        let origin = self.canvas_rect.min;
        let world = self.to_world(origin, anchor);
        self.zoom = (self.zoom * factor).clamp(0.05, 12.0);
        self.offset = anchor - origin - world.to_vec2() * self.zoom;
    }

    fn checkpoint(&mut self) {
        self.undo.push(self.doc.clone());
        if self.undo.len() > 200 {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.dirty = true;
    }

    fn undo(&mut self) {
        if let Some(prev) = self.undo.pop() {
            self.redo.push(std::mem::replace(&mut self.doc, prev));
            self.after_doc_swap();
        }
    }
    fn redo(&mut self) {
        if let Some(next) = self.redo.pop() {
            self.undo.push(std::mem::replace(&mut self.doc, next));
            self.after_doc_swap();
        }
    }
    fn after_doc_swap(&mut self) {
        self.textures.clear();
        self.invalidate_cleanup("Cancelado al cambiar de documento o deshacer.");
        self.leave_selection();
        self.lasso.clear();
        self.editing_text = None;
        self.nodes_reset();
        self.dirty = true;
    }

    fn flash(&mut self, msg: impl Into<String>, now: f64) {
        self.status = Some((msg.into(), now));
    }

    fn set_background(&mut self, ctx: &egui::Context, bg: Background) {
        let was_dark = self.doc.background.paper.is_dark();
        self.doc.background = bg;
        let dark = bg.paper.is_dark();
        // Que la tinta por defecto se vea sobre el nuevo papel.
        if dark && !was_dark && self.color == PALETTE[0] {
            self.color = PALETTE[6];
        } else if !dark && was_dark && self.color == PALETTE[6] {
            self.color = PALETTE[0];
        }
        self.dirty = true;
        self.apply_visuals(ctx);
    }

    // ---------------------------------------------------------------- imágenes

    /// Añade una imagen (bytes de un archivo) centrada en `at` (mundo).
    fn add_image_bytes(&mut self, bytes: Vec<u8>, at: Pos2, view_world_w: f32) -> bool {
        if crate::svg::is_svg(&bytes) {
            let Ok(tree) = crate::svg::parse(&bytes) else { return false };
            self.add_image(Arc::new(bytes), tree.size().width(), tree.size().height(), at, view_world_w);
            return true;
        }
        let Ok(img) = image::load_from_memory(&bytes) else { return false };
        let (w, h) = (img.width() as f32, img.height() as f32);
        self.add_image(Arc::new(bytes), w, h, at, view_world_w);
        true
    }

    fn add_color_image(&mut self, img: &egui::ColorImage, at: Pos2, view_world_w: f32) {
        let [w, h] = img.resolution();
        let mut rgba = Vec::with_capacity(w * h * 4);
        for c in img.pixels() {
            rgba.extend_from_slice(&c.to_srgba_unmultiplied());
        }
        let Some(buf) = image::RgbaImage::from_raw(w as u32, h as u32, rgba) else { return };
        let mut png = Vec::new();
        if buf.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).is_ok() {
            self.add_image(Arc::new(png), w as f32, h as f32, at, view_world_w);
        }
    }

    fn add_image(&mut self, data: Arc<Vec<u8>>, w: f32, h: f32, at: Pos2, view_world_w: f32) {
        // Tamaño inicial: el real en pantalla, pero como mucho el 60 % del ancho visible.
        let mut size = vec2(w, h) / self.zoom;
        let max_w = view_world_w * 0.6;
        if size.x > max_w {
            size *= max_w / size.x;
        }
        self.checkpoint();
        let id = self.doc.new_id();
        self.doc.items.push(Item::Image(ImageItem {
            id,
            pos: [at.x - size.x / 2.0, at.y - size.y / 2.0],
            size: [size.x, size.y],
            data,
        }));
        self.selected = Some(self.doc.items.len() - 1);
        self.switch_tool(Tool::Select);
    }

    fn texture(&mut self, ctx: &egui::Context, img: &ImageItem) -> Option<TextureHandle> {
        if crate::svg::is_svg(&img.data) {
            let size = (img.size[0].max(img.size[1]) * self.zoom * ctx.pixels_per_point()).ceil().clamp(256.,4096.) as u32;
            let side = size.next_power_of_two().min(ctx.input(|i|i.max_texture_side) as u32);
            if let Some(t) = self.textures.get(&img.id) {
                let [w,h] = t.resolution();
                if w.max(h) == side as usize { return Some(t.clone()); }
            }
            let ci = crate::svg::raster(&crate::svg::parse(&img.data).ok()?,side)?;
            let t=ctx.load_texture(format!("svg-{}",img.id),ci,egui::TextureOptions::LINEAR);
            self.textures.insert(img.id,t.clone());
            return Some(t);
        }
        if let Some(t) = self.textures.get(&img.id) {
            return Some(t.clone());
        }
        let decoded = image::load_from_memory(&img.data).ok()?.to_rgba8();
        let ci = egui::ColorImage::from_rgba_unmultiplied(
            [decoded.width() as usize, decoded.height() as usize],
            decoded.as_raw(),
        );
        let t = ctx.load_texture(format!("img-{}", img.id), ci, egui::TextureOptions::LINEAR);
        self.textures.insert(img.id, t.clone());
        Some(t)
    }

    fn insert_image_dialog(&mut self, now: f64, center: Pos2, view_w: f32) {
        if let Some(p) = rfd::FileDialog::new()
            .add_filter("Imágenes", &["png", "jpg", "jpeg", "gif", "webp", "bmp", "svg"])
            .pick_file()
        {
            let ok = std::fs::read(&p).is_ok_and(|b| self.add_image_bytes(b, center, view_w));
            if !ok {
                self.flash("No se pudo leer la imagen", now);
            }
        }
    }

    // ---------------------------------------------------------------- archivos

    fn save(&mut self, save_as: bool, now: f64) {
        let path = match (&self.file, save_as) {
            (Some(p), false) => Some(p.clone()),
            // Sin proyecto: se crea uno en la carpeta de proyectos.
            (None, false) => Some(projects::unique(&projects::root(), "Sin título", Some(projects::EXT))),
            _ => rfd::FileDialog::new()
                .add_filter("Pizarra", &["pizarra"])
                .set_directory(projects::root())
                .set_file_name(format!("{}.pizarra", self.file.as_deref().map(project_name).unwrap_or_else(|| "Sin título".into())))
                .save_file(),
        };
        let Some(path) = path else { return };
        let res = serde_json::to_vec(&self.doc)
            .map_err(|e| e.to_string())
            .and_then(|b| std::fs::write(&path, b).map_err(|e| e.to_string()));
        match res {
            Ok(()) => {
                self.flash(format!("Guardado · {}", project_name(&path)), now);
                projects::set_last_project(Some(&path));
                self.file = Some(path);
                self.dirty = false;
                self.refresh_projects();
            }
            Err(e) => self.flash(format!("No se pudo guardar: {e}"), now),
        }
    }

    fn open(&mut self, ctx: &egui::Context, path: Option<PathBuf>, now: f64) {
        let path = path.or_else(|| rfd::FileDialog::new().add_filter("Pizarra", &["pizarra"]).pick_file());
        let Some(path) = path else { return };
        let res = std::fs::read(&path)
            .map_err(|e| e.to_string())
            .and_then(|b| serde_json::from_slice::<Doc>(&b).map_err(|e| e.to_string()));
        match res {
            Ok(doc) => {
                self.checkpoint();
                let bg = doc.background;
                self.doc = doc;
                self.set_background(ctx, bg);
                self.textures.clear();
                self.after_doc_swap();
                self.flash(format!("Abierto · {}", project_name(&path)), now);
                projects::set_last_project(Some(&path));
                self.file = Some(path);
                self.dirty = false;
                self.undo.clear();
                self.redo.clear();
                self.fit_document();
            }
            Err(e) => self.flash(format!("No se pudo abrir: {e}"), now),
        }
    }

    fn autosave(&mut self, now: f64) {
        if !self.dirty || now - self.last_autosave < AUTOSAVE_SECS {
            return;
        }
        self.last_autosave = now;
        // Con un proyecto abierto se guarda en él; si no, en el autoguardado.
        if let Some(p) = self.file.clone().or_else(autosave_path) {
            if let Some(dir) = p.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            if let Ok(b) = serde_json::to_vec(&self.doc) {
                if std::fs::write(&p, b).is_ok() {
                    self.dirty = false;
                }
            }
        }
    }

    // ---------------------------------------------------------------- paneles de cristal

    fn floating_ui(&mut self, ctx: &egui::Context, now: f64, center: Pos2, view_w: f32) {
        if self.focus {
            return;
        }
        let g = self.glass();

        // Proyecto abierto (arriba a la izquierda, tras los botones de la ventana)
        egui::Area::new(egui::Id::unique("project-chip"))
            .anchor(Align2::LEFT_TOP, vec2(theme::TITLE_INSET, 14.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                g.frame().inner_margin(egui::Margin::symmetric(6, 2)).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        let name = self.file.as_deref().map(project_name).unwrap_or_else(|| "Sin guardar".into());
                        let fmt = match self.doc.layout {
                            Layout::Infinite => String::new(),
                            Layout::A4 { pages, .. } => format!("  ·  A4 · {pages} pág."),
                            Layout::Pdf { pages } => format!("  ·  PDF · {pages} pág."),
                        };
                        let mark = if self.file.is_some() && !self.dirty { "" } else { "  •" };
                        let r = g.text_button(ui, &format!("{name}{fmt}{mark}")).on_hover_text(theme::keys("Proyectos y carpetas  (⌘P)"));
                        if r.clicked() {
                            if self.popup == Popup::Projects {
                                self.popup = Popup::None;
                            } else {
                                self.open_projects(Form::None);
                            }
                        }
                    });
                });
            });

        // Barra de herramientas (arriba, centrada)
        egui::Area::new(egui::Id::unique("toolbar"))
            .anchor(Align2::CENTER_TOP, vec2(0.0, 12.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                g.frame().show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        for t in Tool::ALL {
                            if g.icon_button(ui, self.tool == t, t.tip(), t.icon()).clicked() {
                                // Segundo clic en «Formas»: abre el selector de figura.
                                if t == Tool::Shape && self.tool == t {
                                    self.popup = if self.popup == Popup::Shape { Popup::None } else { Popup::Shape };
                                }
                                self.set_tool(t);
                            }
                        }
                        // Panel «Figuras»: cajas, zonas e iconos para diagramas.
                        if g.icon_button(ui, self.nodes.panel, "Figuras para diagramas: cajas, zonas, iconos…  (N)", Icon::Nodes).clicked() {
                            self.toggle_nodes_panel();
                        }
                        let picking = self.cleanup.picking();
                        if g.icon_button(ui, picking, "Pasar a limpio con IA: convierte un dibujo a mano en figuras, flechas y textos", Icon::Magic).clicked() {
                            if picking {
                                self.cleanup = Default::default();
                            } else {
                                self.start_cleanup(now);
                            }
                        }
                        g.separator(ui);
                        for c in PALETTE {
                            if theme::swatch(ui, c, self.color == c, g.dark).clicked() {
                                self.color = c;
                                self.recolor_selection();
                            }
                        }
                        ui.add_space(2.0);
                        if ui.color_edit_button_srgba(&mut self.color).on_hover_text("Otro color").changed() {
                            self.recolor_selection();
                        }
                        g.separator(ui);
                        let text_mode = self.tool == Tool::Text;
                        // Grosor continuo: se arrastra y cambia al momento lo
                        // que se va a dibujar o, con la flecha, lo seleccionado.
                        let r = if text_mode {
                            let mut ts = self.selection_text_size().unwrap_or(self.text_size);
                            let r = theme::width_slider(ui, &mut ts, 8.0, 96.0, 112.0, g).on_hover_text(format!("Tamaño del texto: {ts:.0} pt"));
                            if r.changed() {
                                self.set_text_size_live(ts);
                            }
                            r
                        } else {
                            let mut w = self.selection_width().unwrap_or(self.width);
                            let r = theme::width_slider(ui, &mut w, 0.5, 40.0, 112.0, g).on_hover_text(format!("Grosor: {w:.1} (arrastra o usa la rueda)"));
                            if r.changed() {
                                self.set_width_live(w);
                            }
                            r
                        };
                        if !(r.dragged() || r.hovered()) {
                            self.width_gesture = false;
                        }
                        if self.tool == Tool::Shape {
                            g.separator(ui);
                            self.shape_kind_button(ui, g);
                        } else if !text_mode {
                            g.separator(ui);
                            // Tipo de punta: un trazo de muestra con la punta elegida.
                            let open = self.popup == Popup::Tip;
                            let (r, resp) = ui.allocate_exact_size(vec2(46.0, 34.0), Sense::click());
                            if open || resp.hovered() {
                                ui.painter().rect_filled(r.shrink2(vec2(0.0, 4.0)), 8.0, ACCENT.linear_multiply(0.18));
                            }
                            let p = ui.painter().with_clip_rect(r);
                            let mut s = self.ink.clone();
                            s.prediction = false;
                            preview_tip(&p, r.shrink2(vec2(6.0, 9.0)), &s, g.fg(), 2.6);
                            let label = format!("Punta: {}", self.ink.tip.label());
                            if resp.on_hover_text(label).clicked() {
                                self.popup = if open { Popup::None } else { Popup::Tip };
                            }
                        }
                    });
                });
            });

        // Figuras de diagrama: panel lateral y propiedades de la seleccionada.
        self.packs_tick();
        self.nodes_panel(ctx);
        self.node_props(ctx);
        self.edge_props(ctx);
        self.chat_panel(ctx, now);

        // Acciones (arriba a la derecha)
        let actions = egui::Area::new(egui::Id::unique("actions"))
            .anchor(Align2::RIGHT_TOP, vec2(-14.0, 12.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                g.frame().show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        if g.icon_button(ui, false, &theme::keys("Deshacer  (⌘Z)"), Icon::Undo).clicked() {
                            self.undo();
                        }
                        if g.icon_button(ui, false, &theme::keys("Rehacer  (⇧⌘Z)"), Icon::Redo).clicked() {
                            self.redo();
                        }
                        g.separator(ui);
                        if g.icon_button(ui, self.chat.open, &theme::keys("Chat con Claude: preguntas, notas y diagramas  (⌘J)"), Icon::Chat).clicked() {
                            self.toggle_chat();
                        }
                        if g.icon_button(ui, false, &theme::keys("Insertar imagen (también ⌘V o arrastrar)"), Icon::Image).clicked() {
                            self.insert_image_dialog(now, center, view_w);
                        }
                        let bg_open = self.popup == Popup::Background;
                        if g.icon_button(ui, bg_open, "Fondo", Icon::Background).clicked() {
                            self.popup = if bg_open { Popup::None } else { Popup::Background };
                        }
                        let settings_open = self.popup == Popup::Ink;
                        if g.icon_button(ui, settings_open, "Ajustes (lápiz, táctil, tableta…)", Icon::Settings).clicked() {
                            self.popup = if settings_open { Popup::None } else { Popup::Ink };
                        }
                        let menu_open = self.popup == Popup::Menu;
                        if g.icon_button(ui, menu_open, "Archivo y ajustes", Icon::Menu).clicked() {
                            self.popup = if menu_open { Popup::None } else { Popup::Menu };
                        }
                    });
                });
            })
            .response
            .rect;

        // Ventanitas desplegables bajo las acciones
        let popup_pos = pos2(actions.max.x, actions.max.y + 8.0);
        match self.popup {
            Popup::Background => self.background_popup(ctx, popup_pos),
            Popup::Menu => self.menu_popup(ctx, popup_pos, now, center, view_w),
            Popup::Ink => self.ink_popup(ctx, popup_pos),
            Popup::Projects => self.projects_popup(ctx, now),
            Popup::Tip => self.tip_popup(ctx),
            Popup::Buttons => self.buttons_popup(ctx),
            Popup::Shape => self.shape_popup(ctx),
            Popup::Ai => self.ai_popup(ctx),
            Popup::None => {}
        }

        // Zoom (abajo a la derecha)
        egui::Area::new(egui::Id::unique("zoom"))
            .anchor(Align2::RIGHT_BOTTOM, vec2(-14.0, -14.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                g.frame().show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        let c = self.canvas_rect.center();
                        if g.icon_button(ui, false, "Alejar", Icon::Minus).clicked() {
                            self.zoom_at(c, 1.0 / 1.25);
                        }
                        if g.text_button(ui, &format!("{:.0} %", self.zoom * 100.0)).on_hover_text(theme::keys("Volver al 100 %  (⌘0)")).clicked() {
                            self.zoom_at(c, 1.0 / self.zoom);
                        }
                        if g.icon_button(ui, false, "Acercar", Icon::Plus).clicked() {
                            self.zoom_at(c, 1.25);
                        }
                        if g.icon_button(ui, false, "Ver todo", Icon::Fit).clicked() {
                            self.fit_document();
                        }
                    });
                });
            });

        // Estado (abajo a la izquierda)
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("status")));
        let screen = ctx.content_rect();
        let mut y = screen.max.y - 46.0;
        // Con el panel «Figuras» abierto, los avisos se apartan a su derecha.
        let left = screen.min.x + 14.0 + self.nodes_panel_inset();
        let green = Color32::from_rgb(48, 209, 88);
        let pen_txt = match (self.pen.status(), self.pen.last) {
            (pen::STATUS_RECEIVING, Some(p)) if p.in_range => {
                let tool = if p.eraser { "goma" } else { "lápiz" };
                format!("{tool} · presión {:>3.0} %", p.pressure * 100.0)
            }
            // Abierta, pero algo falló (p. ej. no se pudo activar el modo
            // Wacom): se dice qué, en vez de un «listo» que no es verdad.
            (pen::STATUS_RECEIVING | pen::STATUS_CONNECTED, _) => match self.pen.problem() {
                Some(p) => format!("Lápiz: {p}{}", tablet::hint()),
                None => "Lápiz listo".to_owned(),
            },
            // Sin tableta no hay «problema»: sencillamente no está enchufada.
            _ => match self.pen.problem() {
                Some(p) => format!("Lápiz: {p}{}", tablet::hint()),
                None => "Lápiz sin conectar".to_owned(),
            },
        };
        let touch_txt = match self.touch.status() {
            touch::STATUS_RECEIVING if self.touch.fingers + self.touch.palm_count > 0 => {
                let palm = if self.touch.palm_count > 0 { format!(" + palma ignorada") } else { String::new() };
                format!("táctil · {} dedo(s){palm}", self.touch.fingers)
            }
            touch::STATUS_RECEIVING | touch::STATUS_CONNECTED => "táctil listo".to_owned(),
            _ => match self.touch.problem() {
                Some(p) => format!("táctil: {p}"),
                None => "táctil sin conectar".to_owned(),
            },
        };
        let ok = self.pen.status() != pen::STATUS_SEARCHING;
        let (txt, dot) = (format!("{pen_txt}  ·  {touch_txt}"), if ok { green } else { Color32::from_gray(150) });
        theme::chip(&painter, pos2(left, y), &txt, g, Some(dot));
        if self.ink.show_perf {
            let fps = 1.0 / ctx.input(|i| i.stable_dt).max(1e-3);
            y -= 40.0;
            let txt = format!(
                "{fps:.0} fps · tinta {:.2} ms · {} trazos visibles · {} vértices",
                self.perf.paint_ms, self.perf.visible, self.perf.vertices
            );
            theme::chip(&painter, pos2(left, y), &txt, g, None);
        }
        if let Some((msg, t)) = &self.status {
            if now - t < 3.5 {
                theme::chip(&painter, pos2(left, y - 40.0), msg, g, None);
            }
        }
    }

    /// Panel "Trazo": vista previa en vivo + todos los ajustes del motor de tinta.
    /// Elegir el tipo de punta: cada opción con un trazo de muestra.
    fn tip_popup(&mut self, ctx: &egui::Context) {
        let g = self.glass();
        let color = self.color;
        egui::Area::new(egui::Id::unique("tip-popup"))
            .anchor(Align2::CENTER_TOP, vec2(0.0, 62.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                g.frame().inner_margin(egui::Margin::same(10)).show(ui, |ui| {
                    ui.label(egui::RichText::new("Tipo de punta").size(13.0).strong().color(g.fg()));
                    ui.add_space(4.0);
                    for tip in Tip::ALL {
                        let (r, resp) = ui.allocate_exact_size(vec2(380.0, 52.0), Sense::click());
                        let sel = self.ink.tip == tip;
                        let p = ui.painter();
                        if sel {
                            p.rect_filled(r, 10.0, ACCENT.linear_multiply(0.18));
                        } else if resp.hovered() {
                            p.rect_filled(r, 10.0, g.dim().linear_multiply(0.12));
                        }
                        let art = Rect::from_min_size(r.min + vec2(10.0, 8.0), vec2(120.0, 36.0));
                        p.rect_filled(art, 8.0, self.doc.background.paper.color());
                        let mut s = self.ink.clone();
                        s.tip = tip;
                        s.prediction = false;
                        preview_tip(&p.with_clip_rect(art), art.shrink2(vec2(10.0, 8.0)), &s, color, self.width.max(3.0));
                        p.text(pos2(art.max.x + 12.0, r.min.y + 10.0), Align2::LEFT_TOP, tip.label(), FontId::proportional(13.5), g.fg());
                        p.text(
                            pos2(art.max.x + 12.0, r.min.y + 29.0),
                            Align2::LEFT_TOP,
                            short_help(tip),
                            FontId::proportional(11.0),
                            g.dim(),
                        );
                        if resp.on_hover_text(tip.help()).clicked() {
                            self.ink.tip = tip;
                            self.ink.save();
                            self.popup = Popup::None;
                        }
                    }
                });
            });
    }

    fn ink_popup(&mut self, ctx: &egui::Context, top_right: Pos2) {
        let g = self.glass();
        let before = self.ink.clone();
        let ink_color = self.color;
        egui::Area::new(egui::Id::unique("ink-popup"))
            .pivot(Align2::RIGHT_TOP)
            .fixed_pos(top_right)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                g.frame().inner_margin(egui::Margin::same(14)).show(ui, |ui| {
                    ui.set_width(320.0);
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("Ajustes").size(15.0).strong().color(g.fg()));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if g.text_button(ui, "Restablecer").on_hover_text("Vuelve a los valores de fábrica").clicked() {
                                self.ink = InkSettings::default();
                            }
                            if g.text_button(ui, "Como iPad")
                                .on_hover_text("Poco suavizado y predicción para tapar el retraso (como el Apple Pencil); el trazo acaba justo en la punta, con un final afinado. No toca los ajustes de la tableta.")
                                .clicked()
                            {
                                self.ink.apply_ipad_preset();
                            }
                        });
                    });
                    ui.add_space(4.0);

                    // Vista previa: una firma sintética pasada por la misma tubería.
                    let (rect, _) = ui.allocate_exact_size(vec2(320.0, 84.0), Sense::hover());
                    let p = ui.painter().with_clip_rect(rect);
                    p.rect_filled(rect, 10.0, self.doc.background.paper.color());
                    preview_stroke(&p, rect, &self.ink, ink_color);
                    ui.add_space(8.0);
                    let max_h = (ctx.content_rect().height() - 240.0).max(200.0);
                    egui::ScrollArea::vertical().max_height(max_h).show(ui, |ui| {

                    let section = |ui: &mut egui::Ui, t: &str| {
                        ui.add_space(4.0);
                        ui.label(egui::RichText::new(t).size(12.0).color(g.dim()));
                    };
                    ui.spacing_mut().slider_width = 170.0;

                    section(ui, "Tipo de punta");
                    ui.horizontal_wrapped(|ui| {
                        for tip in Tip::ALL {
                            ui.selectable_value(&mut self.ink.tip, tip, tip.label()).on_hover_text(tip.help());
                        }
                    });

                    section(ui, "Suavizado (filtro 1€)");
                    ui.add(egui::Slider::new(&mut self.ink.smoothing, 0.0..=1.0).text("suavizado"))
                        .on_hover_text("0 = sin filtro: la línea va exactamente por donde pasa la punta (lo mejor para letra pequeña). Más alto = quita temblor, pero redondea las letras pequeñas.");
                    ui.add(egui::Slider::new(&mut self.ink.responsiveness, 0.0..=1.0).text("respuesta rápida"))
                        .on_hover_text("Reduce el retraso cuando mueves el lápiz deprisa.");
                    ui.add(egui::Slider::new(&mut self.ink.stabilizer, 0.0..=60.0).suffix(" px").text("estabilizador"))
                        .on_hover_text("Cuerda virtual: el trazo sigue al lápiz con retraso. Ideal para letras y curvas limpias.");

                    section(ui, "Presión y grosor");
                    ui.add(egui::Slider::new(&mut self.ink.pressure_gamma, 0.3..=3.0).logarithmic(true).text("curva de presión"))
                        .on_hover_text("<1: llegas antes al grosor máximo · >1: hace falta apretar más.");
                    ui.checkbox(&mut self.ink.simulate_pressure, "Simular presión con la velocidad");
                    ui.add_enabled(
                        self.ink.simulate_pressure,
                        egui::Slider::new(&mut self.ink.speed_sensitivity, 0.0..=1.0).text("sensibilidad"),
                    );
                    ui.add(egui::Slider::new(&mut self.ink.min_width, 0.05..=1.0).text("grosor mínimo"));
                    ui.add(egui::Slider::new(&mut self.ink.max_width, 1.0..=2.5).text("grosor máximo"));

                    section(ui, "Formas automáticas");
                    shapes_ui::auto_shape_settings(ui, &mut self.ink);

                    section(ui, "Botones del lápiz");
                    ui.label(egui::RichText::new("Lo que hace cada botón mientras lo mantienes pulsado. Pulsa uno para ver cuál es.").size(11.0).color(g.dim()));
                    let pressed = self.pen.last.filter(|p| p.in_range);
                    egui::Grid::new("pen-buttons-grid").num_columns(3).spacing([8.0, 4.0]).show(ui, |ui| {
                        for (name, act, down) in [
                            ("Botón de abajo", &mut self.ink.pen_lower, pressed.is_some_and(|p| p.button1)),
                            ("Botón de arriba", &mut self.ink.pen_upper, pressed.is_some_and(|p| p.button2)),
                        ] {
                            ui.label(egui::RichText::new(name).color(g.fg()));
                            egui::ComboBox::from_id_salt(name).width(190.0).selected_text(act.label()).show_ui(ui, |ui| {
                                for a in PenAction::ALL {
                                    ui.selectable_value(act, a, a.label());
                                }
                            });
                            ui.label(egui::RichText::new(if down { "● pulsado" } else { "" }).size(11.0).color(ACCENT));
                            ui.end_row();
                        }
                    });

                    section(ui, "Tableta y táctil");
                    ui.checkbox(&mut self.ink.map_to_window, "La tableta = la ventana (si no, toda la pantalla)");
                    ui.checkbox(&mut self.ink.keep_aspect, "Mantener proporción (círculos redondos)");
                    ui.add(egui::Slider::new(&mut self.ink.pressure_threshold, 0.0..=0.3).text("umbral de presión"))
                        .on_hover_text("Presión mínima para que cuente; súbelo si al rozar ya pinta.");
                    ui.add(egui::Slider::new(&mut self.ink.touch_sensitivity, 500.0..=8000.0).logarithmic(true).text("velocidad del táctil"));
                    ui.checkbox(&mut self.ink.separate_pan_zoom, "Mover y zoom por separado (dos dedos)")
                        .on_hover_text("Al empezar el gesto se decide: si los dedos se desplazan, solo mueve; si se abren o cierran, solo hace zoom. Así deslizar no hace zoom sin querer. Desmárcalo para hacer las dos cosas a la vez.");
                    ui.checkbox(&mut self.ink.zoom_to_screen_center, "Zoom hacia el centro de la pantalla (si no, hacia los dedos)");
                    ui.checkbox(&mut self.ink.show_touch_cross, "Marcar con una cruz el centro del zoom");
                    ui.checkbox(&mut self.ink.one_finger_mouse, "Un dedo mueve el ratón (el lienzo, con dos dedos)").on_hover_text(
                        "Con un dedo mueves la flecha del sistema, como en un touchpad, y un toque es un clic: así puedes ir a otra \
                         ventana o pantalla, hacer scroll allí y volver a la pizarra con un toque. El lienzo se mueve y se amplía con dos dedos o más.",
                    );
                    ui.add(egui::Slider::new(&mut self.ink.inertia, 0.0..=1.0).text("inercia al soltar"))
                        .on_hover_text("0 = el lienzo se para en seco al levantar los dedos (tableta y trackpad). Súbelo para que siga deslizando.");
                    ui.checkbox(&mut self.ink.palm_rejection, "Ignorar el táctil con el lápiz sobre el papel").on_hover_text(
                        "Con la punta apoyada no se mueve nada, y la mano que escribe no cuenta hasta que la levantas. \
                         Con el lápiz solo cerca, el lienzo se mueve con dos dedos o más (un solo contacto, no).",
                    );
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("Apoyo la mano a la").color(g.fg()));
                        ui.selectable_value(&mut self.ink.palm_side, touch::PalmSide::Right, "derecha");
                        ui.selectable_value(&mut self.ink.palm_side, touch::PalmSide::Left, "izquierda");
                        ui.selectable_value(&mut self.ink.palm_side, touch::PalmSide::Off, "no filtrar bordes");
                    });
                    ui.add(egui::Slider::new(&mut self.ink.palm_margin, 0.0..=0.2).text("franja del borde"))
                        .on_hover_text("Lo que empieza en esta franja (abajo y en el lado de la mano) se trata como la mano.");
                    ui.add(egui::Slider::new(&mut self.ink.palm_size, 8..=16).text("tamaño de palma"))
                        .on_hover_text("Un dedo mide unos 8-10; la palma 12 o más. Bájalo si la palma aún cuenta como dedo.");

                    section(ui, "Latencia y calidad");
                    ui.add_enabled(matches!(self.ink.tip, Tip::Pen | Tip::Brush), egui::Slider::new(&mut self.ink.end_taper, 0.0..=1.0).text("afinado al final"))
                        .on_hover_text("Cuánto se estrecha el final del trazo al levantar el lápiz (como el «Taper» de Procreate). 0 = sin afinar.");
                    ui.checkbox(&mut self.ink.finish_to_pen, "Terminar el trazo justo donde levanto el lápiz")
                        .on_hover_text("El suavizado va un poco por detrás de la punta. Con esto se completa el final al levantar. Si aun así se corta, baja el «suavizado».");
                    ui.checkbox(&mut self.ink.prediction, "Predicción (dibuja por delante del lápiz)");
                    ui.add_enabled(
                        self.ink.prediction,
                        egui::Slider::new(&mut self.ink.prediction_ms, 0.0..=30.0).suffix(" ms").text("adelanto"),
                    );
                    ui.add(egui::Slider::new(&mut self.ink.curve_spacing, 0.5..=4.0).suffix(" px").text("separación de muestras"))
                        .on_hover_text("Menos = curvas más finas; más = más rápido con miles de trazos.");
                    ui.checkbox(&mut self.ink.low_latency, "Baja latencia sin vsync (al reiniciar)").on_hover_text(
                        "Con vsync, cada frame lee el lápiz y luego espera a la pantalla: el trazo sale hasta un frame (~16 ms) tarde. \
                         Sin vsync se pinta en cuanto llega cada paquete del lápiz. Gasta algo más de batería mientras dibujas.",
                    );
                    ui.checkbox(&mut self.ink.show_perf, "Mostrar rendimiento");

                    section(ui, "Gestos del táctil");
                    ui.label(egui::RichText::new("1 dedo mueve · 2 o 3 dedos mueven y hacen zoom").size(11.0).color(g.dim()));
                    let gm = &mut self.ink.gestures;
                    egui::Grid::new("gestures-grid").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
                        for (name, act) in gm.rows() {
                            ui.label(egui::RichText::new(name).color(g.fg()));
                            egui::ComboBox::from_id_salt(name).width(170.0).selected_text(act.label()).show_ui(ui, |ui| {
                                for a in Action::ALL {
                                    ui.selectable_value(act, a, a.label());
                                }
                            });
                            ui.end_row();
                        }
                    });
                    ui.add(egui::Slider::new(&mut gm.swipe_step, 0.05..=0.3).text("recorrido por paso"))
                        .on_hover_text("Cuánto hay que deslizar para que cuente un paso (y para repetirlo).");
                    ui.horizontal(|ui| {
                        if g.text_button(ui, "Activar todos los gestos").clicked() {
                            gm.preset_all();
                        }
                        if g.text_button(ui, "Solo deshacer/rehacer").clicked() {
                            *gm = Default::default();
                        }
                    });

                    section(ui, "Botones de la tableta");
                    ui.label(
                        egui::RichText::new("En el orden en que los pulsaste en «Detectar botones de la tableta…» (menú ☰).")
                            .size(11.0)
                            .color(g.dim()),
                    );
                    egui::Grid::new("tablet-buttons-grid").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
                        for (i, act) in self.ink.tablet_button_actions.iter_mut().enumerate() {
                            let name = format!("Botón {}", i + 1);
                            ui.label(egui::RichText::new(&name).color(g.fg()));
                            egui::ComboBox::from_id_salt(("tablet-button", i)).width(170.0).selected_text(act.label()).show_ui(ui, |ui| {
                                for a in Action::ALL {
                                    ui.selectable_value(act, a, a.label());
                                }
                            });
                            ui.end_row();
                        }
                    });
                    });
                });
            });

        if self.ink != before {
            if self.ink.curve_spacing != before.curve_spacing {
                for it in &mut self.doc.items {
                    if let Item::Stroke(s) = it {
                        s.cache = Default::default();
                    }
                }
            }
            self.ink.save();
        }
    }

    fn background_popup(&mut self, ctx: &egui::Context, top_right: Pos2) {
        let g = self.glass();
        let current = self.doc.background;
        let mut chosen = None;
        egui::Area::new(egui::Id::unique("bg-popup"))
            .pivot(Align2::RIGHT_TOP)
            .fixed_pos(top_right)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                g.frame().inner_margin(egui::Margin::same(12)).show(ui, |ui| {
                    ui.label(egui::RichText::new("Patrón").size(12.0).color(g.dim()));
                    ui.horizontal(|ui| {
                        for pat in Pattern::ALL {
                            let bg = Background { pattern: pat, paper: current.paper };
                            if tile(ui, bg, pat.name(), current.pattern == pat, g).clicked() {
                                chosen = Some(bg);
                            }
                        }
                    });
                    ui.add_space(6.0);
                    ui.label(egui::RichText::new("Papel").size(12.0).color(g.dim()));
                    ui.horizontal(|ui| {
                        for paper in Paper::ALL {
                            let bg = Background { pattern: current.pattern, paper };
                            if tile(ui, bg, paper.name(), current.paper == paper, g).clicked() {
                                chosen = Some(bg);
                            }
                        }
                    });
                });
            });
        if let Some(bg) = chosen {
            self.set_background(ctx, bg);
        }
    }

    fn menu_popup(&mut self, ctx: &egui::Context, top_right: Pos2, now: f64, center: Pos2, view_w: f32) {
        let g = self.glass();
        egui::Area::new(egui::Id::unique("menu-popup"))
            .pivot(Align2::RIGHT_TOP)
            .fixed_pos(top_right)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                g.frame().inner_margin(egui::Margin::same(8)).show(ui, |ui| {
                    ui.set_width(230.0);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let item = |ui: &mut egui::Ui, label: &str, shortcut: &str| {
                        let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::click());
                        if r.hovered() {
                            ui.painter().rect_filled(rect, 8.0, ACCENT.linear_multiply(0.18));
                        }
                        ui.painter().text(rect.left_center() + vec2(10.0, 0.0), Align2::LEFT_CENTER, label, FontId::proportional(13.5), g.fg());
                        // Los atajos se escriben con los símbolos del Mac; `keys` los traduce en Windows.
                        ui.painter().text(rect.right_center() - vec2(10.0, 0.0), Align2::RIGHT_CENTER, theme::keys(shortcut), FontId::proportional(12.0), g.dim());
                        r.clicked()
                    };
                    if item(ui, "Proyectos…", "⌘P") {
                        self.open_projects(Form::None);
                    }
                    if item(ui, "Nuevo proyecto…", "⌘N") {
                        self.open_projects(Form::NewProject);
                    }
                    if item(ui, "Abrir…", "⌘O") {
                        self.popup = Popup::None;
                        self.open(ctx, None, now);
                    }
                    if item(ui, "Abrir PDF…", "") {
                        self.popup = Popup::None;
                        self.import_pdf(ctx, None, now);
                    }
                    if item(ui, "Guardar", "⌘S") {
                        self.popup = Popup::None;
                        self.save(false, now);
                    }
                    if item(ui, "Guardar como…", "⇧⌘S") {
                        self.popup = Popup::None;
                        self.save(true, now);
                    }
                    if item(ui, "Exportar PDF…", "⌘E") {
                        self.popup = Popup::None;
                        self.export_pdf(now);
                    }
                    if item(ui, "Insertar imagen…", "") {
                        self.popup = Popup::None;
                        self.insert_image_dialog(now, center, view_w);
                    }
                    if item(ui, "Ajustes…", "") {
                        self.popup = Popup::Ink;
                    }
                    if item(ui, "Pasar a limpio con IA…", "") {
                        self.start_cleanup(now);
                    }
                    if item(ui, "IA: proveedor y token…", "") {
                        self.open_ai_panel();
                    }
                    ui.add_space(6.0);
                    ui.separator();
                    ui.add_space(4.0);
                    ui.spacing_mut().item_spacing.y = 6.0;
                    ui.label(egui::RichText::new("Formato").size(12.0).color(g.dim()));
                    // Sobre un PDF el formato lo marca el propio PDF: no se elige.
                    if let Layout::Pdf { pages } = self.doc.layout {
                        ui.label(egui::RichText::new(format!("PDF · {pages} página{}", if pages == 1 { "" } else { "s" })).color(g.fg()));
                    } else {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        let cur = self.doc.layout;
                        for (label, l) in [
                            ("Infinito", Layout::Infinite),
                            ("A4 vertical", Layout::A4 { pages: 1, landscape: false }),
                            ("A4 horiz.", Layout::A4 { pages: 1, landscape: true }),
                        ] {
                            let on = match (cur, l) {
                                (Layout::Infinite, Layout::Infinite) => true,
                                (Layout::A4 { landscape: a, .. }, Layout::A4 { landscape: b, .. }) => a == b,
                                _ => false,
                            };
                            if ui.selectable_label(on, label).clicked() && !on {
                                self.set_layout(l, now);
                            }
                        }
                    });
                    }
                    if let Layout::A4 { pages, .. } = self.doc.layout {
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new(format!("{pages} página{}", if pages == 1 { "" } else { "s" })).color(g.fg()));
                            if g.text_button(ui, "+ página").clicked() {
                                self.add_page(now);
                            }
                            if pages > 1 && g.text_button(ui, "− última").clicked() {
                                self.remove_last_page(now);
                            }
                        });
                    }
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new("Táctil de la tableta").size(12.0).color(g.dim()));
                    ui.add(egui::Slider::new(&mut self.ink.touch_sensitivity, 500.0..=8000.0).logarithmic(true).show_value(false).text("sensibilidad"));
                    ui.checkbox(&mut self.debug, "Modo debug (tecla D)");
                    if item(ui, "Detectar botones de la tableta…", "") {
                        self.start_button_detector();
                    }
                });
            });
    }

    fn dlog(&mut self, now: f64, msg: String) {
        self.debug_log.push_front((now, msg));
        self.debug_log.truncate(10);
    }

    /// Panel del modo debug: mapa de la tableta con dedos, palmas y lápiz,
    /// más el estado de todo y los últimos eventos.
    fn debug_panel(&mut self, ctx: &egui::Context, now: f64) {
        use crate::touch::Kind;
        let g = self.glass();
        let green = Color32::from_rgb(48, 209, 88);
        let amber = Color32::from_rgb(255, 179, 64);
        let red = Color32::from_rgb(255, 69, 58);
        let blue = ACCENT;
        let purple = Color32::from_rgb(191, 90, 242);
        let mono = |t: String, c: Color32| egui::RichText::new(t).monospace().size(11.5).color(c);
        let light = |ui: &mut egui::Ui, on: bool, name: &str, c: Color32| {
            let (r, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
            ui.painter().circle_filled(r.center(), 4.5, if on { c } else { Color32::from_gray(90) });
            ui.label(egui::RichText::new(name).size(11.5).color(if on { g.fg() } else { g.dim() }));
        };
        let screen = ctx.content_rect();
        egui::Area::new(egui::Id::unique("debug-panel"))
            .pivot(Align2::LEFT_BOTTOM)
            .fixed_pos(pos2(screen.min.x + 14.0, screen.max.y - 60.0))
            .order(egui::Order::Foreground)
            .interactable(false)
            .show(ctx, |ui| {
                g.frame().inner_margin(egui::Margin::same(12)).show(ui, |ui| {
                    ui.set_width(380.0);
                    ui.spacing_mut().item_spacing = vec2(6.0, 3.0);
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("Debug de la tableta").size(14.0).strong().color(g.fg()));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(egui::RichText::new("D para cerrar").size(11.0).color(g.dim()));
                        });
                    });

                    // --- Mapa de la superficie (proporción real 1,6:1)
                    let (map, _) = ui.allocate_exact_size(vec2(380.0, 380.0 / 1.6), Sense::hover());
                    let p = ui.painter().with_clip_rect(map);
                    p.rect_filled(map, 8.0, Color32::from_rgba_unmultiplied(20, 22, 28, 230));
                    // Franja donde se apoya la mano.
                    let m = self.ink.palm_margin;
                    let zone = Color32::from_rgba_unmultiplied(255, 69, 58, 28);
                    if self.ink.palm_side != touch::PalmSide::Off {
                        p.rect_filled(Rect::from_min_max(pos2(map.min.x, map.max.y - m * map.height()), map.max), 0.0, zone);
                        let side = if self.ink.palm_side == touch::PalmSide::Right {
                            Rect::from_min_max(pos2(map.max.x - m * map.width(), map.min.y), map.max)
                        } else {
                            Rect::from_min_max(map.min, pos2(map.min.x + m * map.width(), map.max.y))
                        };
                        p.rect_filled(side, 0.0, zone);
                    }
                    let at = |x: f32, y: f32| pos2(map.min.x + x * map.width(), map.min.y + y * map.height());
                    let font = egui::FontId::monospace(10.0);
                    for d in &self.touch.debug {
                        let col = match d.kind {
                            Kind::Active => green,
                            Kind::Resting => amber,
                            Kind::Palm => red,
                        };
                        let c = at(d.c.x, d.c.y);
                        // Tamaño del contacto (unidades de la tableta ≈ 2,3 px en el mapa).
                        let r = vec2(d.c.w as f32, d.c.h as f32) * 2.3;
                        p.add(egui::epaint::EllipseShape { center: c, radius: r, fill: col.gamma_multiply(0.35), stroke: EStroke::new(1.5, col), angle: 0.0 });
                        p.text(c + vec2(r.x + 4.0, -6.0), Align2::LEFT_CENTER, format!("#{} {}×{}", d.slot, d.c.w, d.c.h), font.clone(), col);
                    }
                    if let Some(s) = self.pen.last.filter(|s| s.in_range) {
                        let c = at(s.x, s.y);
                        let col = if s.eraser { purple } else { blue };
                        p.line_segment([c - vec2(7.0, 0.0), c + vec2(7.0, 0.0)], EStroke::new(1.5, col));
                        p.line_segment([c - vec2(0.0, 7.0), c + vec2(0.0, 7.0)], EStroke::new(1.5, col));
                        if s.tip {
                            p.circle_stroke(c, 4.0 + 16.0 * s.pressure, EStroke::new(2.0, col));
                        }
                    }
                    ui.horizontal(|ui| {
                        light(ui, true, "dedo activo", green);
                        light(ui, true, "dedo quieto (ignorado)", amber);
                        light(ui, true, "palma", red);
                        light(ui, true, "lápiz", blue);
                    });
                    ui.add_space(4.0);

                    // --- Lápiz
                    let pen_state = match (self.pen.status(), self.pen.last) {
                        (pen::STATUS_SEARCHING, _) => "sin conectar".to_owned(),
                        (_, Some(s)) if s.tip => "tocando".to_owned(),
                        (_, Some(s)) if s.in_range => "cerca".to_owned(),
                        _ => "lejos".to_owned(),
                    };
                    ui.label(egui::RichText::new(format!("Lápiz · {pen_state}")).size(12.5).strong().color(g.fg()));
                    if let Some(s) = self.pen.last {
                        ui.horizontal(|ui| {
                            ui.label(mono(format!("x {:5.0}  y {:5.0}", s.x * pen::MAX_X, s.y * pen::MAX_Y), g.fg()));
                            let (r, _) = ui.allocate_exact_size(vec2(110.0, 10.0), Sense::hover());
                            ui.painter().rect_filled(r, 3.0, Color32::from_gray(70));
                            ui.painter().rect_filled(Rect::from_min_size(r.min, vec2(r.width() * s.pressure, r.height())), 3.0, blue);
                            ui.label(mono(format!("{:4.0}/1023", s.pressure * pen::MAX_PRESSURE), g.fg()));
                        });
                        ui.horizontal(|ui| {
                            light(ui, s.tip, "punta", blue);
                            light(ui, s.eraser && s.in_range, "goma", purple);
                            light(ui, s.button1, &format!("abajo ({})", self.ink.pen_lower.label()), green);
                            light(ui, s.button2, &format!("arriba ({})", self.ink.pen_upper.label()), red);
                        });
                    }
                    ui.add_space(4.0);

                    // --- Táctil
                    let (mut act, mut rest, mut palm) = (0, 0, 0);
                    for d in &self.touch.debug {
                        match d.kind {
                            Kind::Active => act += 1,
                            Kind::Resting => rest += 1,
                            Kind::Palm => palm += 1,
                        }
                    }
                    ui.label(egui::RichText::new(format!("Táctil · {}", self.touch.mode)).size(12.5).strong().color(g.fg()));
                    ui.label(mono(format!("{act} activos · {rest} quietos · {palm} palmas · {} paquetes", self.touch.packets), g.fg()));
                    for d in &self.touch.debug {
                        let k = match d.kind {
                            Kind::Active => "activo",
                            Kind::Resting => "quieto",
                            Kind::Palm => "palma ",
                        };
                        ui.label(mono(
                            format!("#{} {k}  x {:4.0} y {:4.0}  {}×{}  recorrido {:.3}", d.slot, d.c.x * 4096.0, d.c.y * 4096.0, d.c.w, d.c.h, d.path),
                            g.dim(),
                        ));
                    }
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("Botones de la tableta").size(11.5).color(g.dim()));
                        for i in 0..4 {
                            light(ui, self.touch.buttons & (1 << i) != 0, &format!("{}", i + 1), amber);
                        }
                        ui.label(mono(format!("0x{:02x}", self.touch.buttons), g.dim()));
                    });
                    let raw: String = self.touch.last_raw.iter().take(26).map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ");
                    ui.label(mono(format!("if1: {}", if raw.is_empty() { "—" } else { &raw }), g.dim()));
                    if !self.touch.unknown.is_empty() {
                        ui.label(egui::RichText::new("Paquetes desconocidos (¿botones?)").size(12.0).color(amber));
                        for (_, d) in &self.touch.unknown {
                            let h: String = d.iter().take(16).map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ");
                            ui.label(mono(h, amber));
                        }
                    }
                    ui.add_space(4.0);

                    // --- Qué entradas HID de la tableta se vieron y cuál se abrió
                    // (en Windows hay varias por interfaz; ver tablet.rs).
                    ui.label(egui::RichText::new("Dispositivos HID").size(12.5).strong().color(g.fg()));
                    for line in self.pen.device_log().iter().chain(&self.touch.device_log()).take(12) {
                        let short: String = line.chars().take(64).collect();
                        ui.label(mono(short, g.dim()));
                    }
                    ui.add_space(4.0);

                    // --- Eventos
                    ui.label(egui::RichText::new("Últimos eventos").size(12.5).strong().color(g.fg()));
                    if self.debug_log.is_empty() {
                        ui.label(mono("—".into(), g.dim()));
                    }
                    for (t, m) in &self.debug_log {
                        ui.label(mono(format!("{:5.1}s  {m}", now - t), g.dim()));
                    }
                });
            });
    }

    /// Ejecuta la acción asociada a un gesto y lo anuncia brevemente.
    fn run_action(&mut self, ctx: &egui::Context, a: Action, now: f64) {
        let step = |i: usize, n: usize, fwd: bool| if fwd { (i + 1) % n } else { (i + n - 1) % n };
        match a {
            Action::Nothing => return,
            Action::Undo => self.undo(),
            Action::Redo => self.redo(),
            Action::NextTool | Action::PrevTool => {
                let i = Tool::ALL.iter().position(|t| *t == self.tool).unwrap_or(0);
                self.set_tool(Tool::ALL[step(i, Tool::ALL.len(), a == Action::NextTool)]);
                self.builder = None;
            }
            Action::NextColor | Action::PrevColor => {
                let i = PALETTE.iter().position(|c| *c == self.color).unwrap_or(0);
                self.color = PALETTE[step(i, PALETTE.len(), a == Action::NextColor)];
            }
            Action::NextPaper | Action::PrevPaper => {
                let mut bg = self.doc.background;
                let i = Paper::ALL.iter().position(|p| *p == bg.paper).unwrap_or(0);
                bg.paper = Paper::ALL[step(i, Paper::ALL.len(), a == Action::NextPaper)];
                self.set_background(ctx, bg);
            }
            Action::NextPattern => {
                let mut bg = self.doc.background;
                let i = Pattern::ALL.iter().position(|p| *p == bg.pattern).unwrap_or(0);
                bg.pattern = Pattern::ALL[step(i, Pattern::ALL.len(), true)];
                self.set_background(ctx, bg);
            }
            Action::ToggleFocus => {
                self.focus = !self.focus;
                self.popup = Popup::None;
            }
            Action::FitAll => self.fit_document(),
            Action::Zoom100 => {
                let c = self.canvas_rect.center();
                self.zoom_at(c, 1.0 / self.zoom);
            }
            Action::Delete => {
                // Escribiendo, el botón no borra nada (sería el elemento
                // entero, no la letra).
                let typing = self.editing_text.is_some() || self.nodes.editing.is_some() || self.edges.editing.is_some() || ctx.egui_wants_keyboard_input();
                let lasso = self.lasso.has_selection();
                if typing {
                    self.flash("Estás escribiendo: sal del texto para suprimir", now);
                } else if !self.delete_selection(now) {
                    self.flash("Nada seleccionado: elige algo con Mover o con el lazo", now);
                } else if !lasso {
                    // (El lazo ya avisa él de cuántos ha borrado.)
                    self.flash("Suprimido · ⌘Z para deshacer", now);
                }
                ctx.request_repaint();
                return;
            }
        }
        if !self.focus {
            self.flash(a.label(), now);
        }
        ctx.request_repaint();
    }

    /// Borra lo seleccionado: la selección de lazo o el elemento elegido con
    /// Mover. Devuelve si había algo que borrar.
    fn delete_selection(&mut self, now: f64) -> bool {
        if self.lasso.has_selection() {
            self.delete_lasso_selection(now);
            return true;
        }
        let Some(i) = self.selected.take() else { return false };
        if i >= self.doc.items.len() {
            return false;
        }
        self.checkpoint();
        self.doc.items.remove(i);
        // Una nota se lleva lo que tuviera escrito encima.
        self.after_items_removed();
        true
    }

    /// Encuadra el documento: la primera página en A4, todo en infinito.
    fn fit_document(&mut self) {
        if let Some(first) = self.doc.pages().first().copied() {
            // Hueco libre entre la barra de arriba y los controles de abajo.
            let view = Rect::from_min_max(
                self.canvas_rect.min + vec2(40.0, 64.0),
                self.canvas_rect.max - vec2(40.0, 64.0),
            );
            if view.is_positive() {
                // La página entera a la vista (ancho y alto).
                self.zoom = (view.width() / first.width()).min(view.height() / first.height()).clamp(0.1, 2.0);
                let c = view.center() - self.canvas_rect.min;
                self.offset = c - first.center().to_vec2() * self.zoom;
            }
        } else {
            self.fit_all();
        }
    }

    /// Cambia el formato (infinito / A4). Pone las páginas que hagan falta
    /// para que quepa lo que ya hay dibujado.
    fn set_layout(&mut self, layout: Layout, now: f64) {
        // Un documento sobre PDF no cambia de formato (perdería sus páginas).
        if self.doc.layout == layout || self.doc.layout.is_pdf() || layout.is_pdf() {
            return;
        }
        self.checkpoint();
        self.doc.layout = match layout {
            Layout::A4 { landscape, .. } => {
                let probe = Layout::A4 { pages: 1, landscape };
                let bottom = self.doc.content_bounds().map_or(0.0, |b| b.max.y);
                Layout::A4 { pages: probe.pages_for(bottom), landscape }
            }
            l => l,
        };
        self.fit_document();
        self.flash(
            match self.doc.layout {
                Layout::Infinite => "Lienzo infinito".to_owned(),
                Layout::A4 { landscape: false, .. } => "A4 vertical".to_owned(),
                Layout::A4 { landscape: true, .. } => "A4 horizontal".to_owned(),
                Layout::Pdf { .. } => "PDF".to_owned(),
            },
            now,
        );
    }

    fn add_page(&mut self, now: f64) {
        if let Layout::A4 { pages, landscape } = self.doc.layout {
            self.checkpoint();
            self.doc.layout = Layout::A4 { pages: pages + 1, landscape };
            self.flash(format!("Página {} añadida", pages + 1), now);
        }
    }

    fn remove_last_page(&mut self, now: f64) {
        if let Layout::A4 { pages, landscape } = self.doc.layout {
            if pages > 1 {
                self.checkpoint();
                self.doc.layout = Layout::A4 { pages: pages - 1, landscape };
                self.flash(format!("Quedan {} páginas", pages - 1), now);
            }
        }
    }

    fn export_pdf(&mut self, now: f64) {
        let name = self.file.as_deref().map(project_name).unwrap_or_else(|| "Pizarra".into());
        let Some(path) = rfd::FileDialog::new()
            .add_filter("PDF", &["pdf"])
            .set_directory(dirs::document_dir().unwrap_or_default())
            .set_file_name(format!("{name}.pdf"))
            .save_file()
        else {
            return;
        };
        match crate::pdf::export(&self.doc, &path) {
            Ok(n) => {
                let pages = if n == 1 { "1 página".to_owned() } else { format!("{n} páginas") };
                self.flash(format!("PDF exportado · {pages}"), now);
            }
            Err(e) => self.flash(format!("No se pudo exportar: {e}"), now),
        }
    }

    /// Crea un proyecto nuevo en la carpeta del gestor y lo abre.
    fn new_project(&mut self, ctx: &egui::Context, name: &str, layout: Layout, now: f64) {
        let doc = Doc { layout, background: self.doc.background, ..Doc::default() };
        self.new_project_with(ctx, name, doc, now);
    }

    /// Elige un PDF (o usa `path`), crea con él un proyecto nuevo en la
    /// carpeta del gestor —con el nombre del PDF— y lo abre.
    fn import_pdf(&mut self, ctx: &egui::Context, path: Option<PathBuf>, now: f64) {
        let path = path.or_else(|| rfd::FileDialog::new().add_filter("PDF", &["pdf"]).pick_file());
        let Some(path) = path else { return };
        let res = std::fs::read(&path).map_err(|e| e.to_string()).and_then(crate::pdf_doc::import);
        match res {
            Ok(doc) => self.new_project_with(ctx, &project_name(&path), doc, now),
            Err(e) => self.flash(format!("No se pudo abrir el PDF: {e}"), now),
        }
    }

    /// Guarda `doc` como proyecto nuevo en la carpeta del gestor y lo abre.
    fn new_project_with(&mut self, ctx: &egui::Context, name: &str, doc: Doc, now: f64) {
        if self.dirty {
            self.last_autosave = f64::MIN;
            self.autosave(now);
        }
        let dir = if self.pm.dir.as_os_str().is_empty() { projects::root() } else { self.pm.dir.clone() };
        let path = projects::unique(&dir, name, Some(projects::EXT));
        let bg = doc.background;
        match serde_json::to_vec(&doc).map_err(|e| e.to_string()).and_then(|b| std::fs::write(&path, b).map_err(|e| e.to_string())) {
            Ok(()) => {
                self.doc = doc;
                self.undo.clear();
                self.redo.clear();
                self.textures.clear();
                self.after_doc_swap();
                self.set_background(ctx, bg);
                self.dirty = false;
                projects::set_last_project(Some(&path));
                self.flash(format!("Proyecto nuevo · {}", project_name(&path)), now);
                self.file = Some(path);
                self.fit_document();
                self.popup = Popup::None;
            }
            Err(e) => self.flash(format!("No se pudo crear: {e}"), now),
        }
    }

    fn refresh_projects(&mut self) {
        if self.pm.dir.as_os_str().is_empty() || !self.pm.dir.exists() {
            self.pm.dir = projects::root();
        }
        self.pm.entries = projects::list(&self.pm.dir);
    }

    fn open_projects(&mut self, form: Form) {
        if self.pm.dir.as_os_str().is_empty() {
            // Empezar en la carpeta del proyecto abierto.
            self.pm.dir = self
                .file
                .as_deref()
                .and_then(|f| f.parent())
                .filter(|d| d.starts_with(projects::root()))
                .map(|d| d.to_path_buf())
                .unwrap_or_else(projects::root);
        }
        self.refresh_projects();
        self.pm.name = match form {
            Form::NewProject => "Sin título".into(),
            Form::NewFolder => "Carpeta nueva".into(),
            _ => String::new(),
        };
        self.pm.layout = self.doc.layout.is_pages().then_some(Layout::A4 { pages: 1, landscape: false }).unwrap_or_default();
        self.pm.focus_name = form != Form::None;
        self.pm.form = form;
        self.popup = Popup::Projects;
    }

    fn fit_all(&mut self) {
        let mut b = Rect::NOTHING;
        for it in &self.doc.items {
            let r = match it {
                Item::Stroke(s) => {
                    let k = s.bounds();
                    Rect::from_min_max(pos2(k[0], k[1]), pos2(k[2], k[3]))
                }
                Item::Text(t) => Rect::from_min_size(pos2(t.pos[0], t.pos[1]), vec2(t.size * t.text.chars().count().max(1) as f32 * 0.55, t.size * 1.3)),
                Item::Image(im) => Rect::from_min_size(pos2(im.pos[0], im.pos[1]), vec2(im.size[0], im.size[1])),
                Item::Node(n) => n.bounds(),
                Item::Edge(e) => edges::route(e, &self.doc.items).map_or(Rect::NOTHING, |r| edges::bounds(e, &r)),
            };
            b = b.union(r);
        }
        let view = self.canvas_rect.shrink2(vec2(80.0, 90.0));
        if !b.is_positive() || !view.is_positive() {
            self.offset = Vec2::ZERO;
            self.zoom = 1.0;
            return;
        }
        self.zoom = (view.width() / b.width()).min(view.height() / b.height()).clamp(0.05, 4.0);
        self.offset = view.center() - self.canvas_rect.min - b.center().to_vec2() * self.zoom;
    }

    fn set_tool(&mut self, t: Tool) {
        self.finish_text_edit();
        self.finish_node_edit();
        self.finish_edge_edit();
        if t != Tool::Select {
            self.selected = None;
        }
        self.switch_tool(t);
    }

    fn switch_tool(&mut self, next: Tool) {
        self.selection_return.switch(&mut self.tool, next);
    }

    fn leave_selection(&mut self) {
        self.selected = None;
        self.drag = None;
        self.selection_return.restore(&mut self.tool);
    }

    fn recolor_selection(&mut self) {
        let c = self.color.to_array();
        if let Some(i) = self.selected.or(self.editing_text) {
            if matches!(self.doc.items.get(i), Some(Item::Node(_))) {
                self.set_node_stroke(i, c);
                return;
            }
            if matches!(self.doc.items.get(i), Some(Item::Edge(_))) {
                self.set_edge_stroke(i, c);
                return;
            }
            if let Some(Item::Text(tb)) = self.doc.items.get(i) {
                if tb.color != c {
                    self.checkpoint();
                    if let Some(Item::Text(tb)) = self.doc.items.get_mut(i) {
                        tb.color = c;
                    }
                }
            }
        }
    }

    /// Índice de lo seleccionado si la herramienta permite editarlo (con el
    /// lápiz en la mano, el grosor es el del lápiz, no el de la selección).
    fn editable_selection(&self) -> Option<usize> {
        if matches!(self.tool, Tool::Select | Tool::Connector | Tool::Text) { self.selected.or(self.editing_text) } else { None }
    }

    /// Grosor de lo seleccionado (figura, conector o trazo), si hay algo.
    fn selection_width(&self) -> Option<f32> {
        match self.doc.items.get(self.editable_selection()?)? {
            Item::Node(n) => Some(n.line_width),
            Item::Edge(e) => Some(e.line_width),
            Item::Stroke(s) => s.points.iter().map(|p| p.w).fold(None, |m, w| Some(m.map_or(w, |m: f32| m.max(w)))),
            _ => None,
        }
    }

    fn selection_text_size(&self) -> Option<f32> {
        match self.doc.items.get(self.editable_selection()?)? {
            Item::Text(t) => Some(t.size),
            _ => None,
        }
    }

    /// Guarda un paso de deshacer al empezar a arrastrar el grosor.
    fn width_checkpoint(&mut self) {
        if !self.width_gesture {
            self.checkpoint();
            self.width_gesture = true;
        }
    }

    /// Cambia el grosor al vuelo: el de lo seleccionado o, si no hay nada, el
    /// del lápiz. En un trazo a mano se escalan todos sus puntos por igual, así
    /// conserva la forma que le dio la presión.
    fn set_width_live(&mut self, w: f32) {
        let Some(i) = self.editable_selection().filter(|&i| self.selection_width_at(i)) else {
            self.width = w;
            return;
        };
        self.width_checkpoint();
        match self.doc.items.get_mut(i) {
            Some(Item::Node(n)) => n.line_width = w,
            Some(Item::Edge(e)) => e.line_width = w,
            Some(Item::Stroke(s)) => {
                let max = s.points.iter().map(|p| p.w).fold(0.0_f32, f32::max);
                if max > 0.0 {
                    let k = w / max;
                    for p in &mut s.points {
                        p.w *= k;
                    }
                    s.cache = Default::default();
                }
            }
            _ => {}
        }
        self.dirty = true;
    }

    fn selection_width_at(&self, i: usize) -> bool {
        matches!(self.doc.items.get(i), Some(Item::Node(_) | Item::Edge(_) | Item::Stroke(_)))
    }

    fn set_text_size_live(&mut self, ts: f32) {
        if let Some(i) = self.editable_selection().filter(|&i| matches!(self.doc.items.get(i), Some(Item::Text(_)))) {
            self.width_checkpoint();
            if let Some(Item::Text(t)) = self.doc.items.get_mut(i) {
                t.size = ts;
            }
            self.dirty = true;
        } else {
            self.text_size = ts;
        }
    }

    /// Con el lápiz sobre la barra de herramientas o un panel no se ve la
    /// flecha del sistema (en modo Wacom no se mueve), así que se pinta una
    /// flecha propia por encima de todo.
    fn pen_pointer_over_ui(&self, ctx: &egui::Context) {
        let Some(p) = self.pen_pos else { return };
        if !self.pen.in_range() || ctx.layer_id_at(p).is_none_or(|l| l.order == egui::Order::Background) {
            return;
        }
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("pen-pointer")));
        // Flecha clásica con la punta exactamente en `p`.
        let arrow = [(0.0, 0.0), (0.0, 16.0), (4.2, 12.3), (7.0, 18.5), (9.6, 17.4), (6.9, 11.3), (12.0, 11.3)];
        let pts: Vec<Pos2> = arrow.iter().map(|&(x, y)| p + vec2(x, y)).collect();
        let fill = if self.pen_down { ACCENT } else { Color32::BLACK };
        painter.add(egui::Shape::Path(egui::epaint::PathShape::closed_line(pts.clone(), EStroke::new(2.5, Color32::from_black_alpha(90)))));
        // egui solo rellena bien polígonos convexos: cabeza y cola por separado.
        let at = |i: usize| pts[i];
        painter.add(egui::Shape::convex_polygon(vec![at(0), at(1), at(6)], fill, EStroke::NONE));
        painter.add(egui::Shape::convex_polygon(vec![at(2), at(3), at(4), at(5)], fill, EStroke::NONE));
        painter.add(egui::Shape::Path(egui::epaint::PathShape::closed_line(pts, EStroke::new(1.0, Color32::WHITE))));
    }

    fn finish_text_edit(&mut self) {
        if let Some(i) = self.editing_text.take() {
            if let Some(Item::Text(tb)) = self.doc.items.get(i) {
                if tb.text.trim().is_empty() {
                    self.doc.items.remove(i);
                    self.selected = None;
                }
            }
            self.dirty = true;
        }
    }

    // ---------------------------------------------------------------- lienzo

    fn item_screen_rect(&self, painter: &egui::Painter, origin: Pos2, item: &Item) -> Rect {
        match item {
            Item::Stroke(s) => {
                let b = s.bounds();
                Rect::from_two_pos(self.to_screen(origin, pos2(b[0], b[1])), self.to_screen(origin, pos2(b[2], b[3])))
            }
            Item::Text(t) => {
                let galley = painter.layout_no_wrap(
                    if t.text.is_empty() { " ".into() } else { t.text.clone() },
                    FontId::proportional(t.size * self.zoom),
                    Color32::BLACK,
                );
                Rect::from_min_size(self.to_screen(origin, pos2(t.pos[0], t.pos[1])), galley.size())
            }
            Item::Image(im) => Rect::from_min_size(
                self.to_screen(origin, pos2(im.pos[0], im.pos[1])),
                vec2(im.size[0], im.size[1]) * self.zoom,
            ),
            Item::Node(n) => {
                let b = n.bounds();
                Rect::from_min_max(self.to_screen(origin, b.min), self.to_screen(origin, b.max))
            }
            Item::Edge(e) => match edges::route(e, &self.doc.items) {
                Some(r) => {
                    let b = edges::bounds(e, &r);
                    Rect::from_min_max(self.to_screen(origin, b.min), self.to_screen(origin, b.max))
                }
                None => Rect::NOTHING,
            },
        }
    }

    /// Elemento que hay bajo el punto `p` (pantalla): el de más arriba.
    ///
    /// Las zonas de los diagramas se pintan detrás de todo, así que también
    /// se miran las últimas (y solo se dejan coger por el borde o el título).
    /// Los conectores van justo encima de las zonas y debajo de lo demás.
    fn hit_test(&self, painter: &egui::Painter, origin: Pos2, p: Pos2) -> Option<usize> {
        let w = self.to_world(origin, p);
        let hit = |i: usize| {
            let item = &self.doc.items[i];
            // Un conector se coge por su línea (o su etiqueta), no por su caja.
            if let Item::Edge(e) = item {
                return edges::hit_at(e, &self.doc.items, w, edges_ui::HIT_PX / self.zoom);
            }
            let r = self.item_screen_rect(painter, origin, item);
            if !r.expand(4.0).contains(p) {
                return false;
            }
            match item {
                Item::Stroke(s) => s.points.iter().any(|q| (pos2(q.x, q.y) - w).length() * self.zoom < q.w * self.zoom / 2.0 + 6.0),
                Item::Node(n) => n.hit(w, 5.0 / self.zoom),
                _ => true,
            }
        };
        let is_zone = |i: usize| matches!(&self.doc.items[i], Item::Node(n) if n.is_zone());
        let is_edge = |i: usize| matches!(&self.doc.items[i], Item::Edge(_));
        let n = self.doc.items.len();
        (0..n)
            .rev()
            .find(|&i| !is_zone(i) && !is_edge(i) && hit(i))
            .or_else(|| (0..n).rev().find(|&i| is_edge(i) && hit(i)))
            .or_else(|| (0..n).rev().find(|&i| is_zone(i) && hit(i)))
    }

    fn resize_handle(&self, painter: &egui::Painter, origin: Pos2) -> Option<(usize, Rect)> {
        let i = self.selected?;
        match self.doc.items.get(i)? {
            Item::Image(_) => {
                let r = self.item_screen_rect(painter, origin, &self.doc.items[i]);
                Some((i, Rect::from_center_size(r.max, vec2(14.0, 14.0))))
            }
            _ => None,
        }
    }

    fn canvas(&mut self, ui: &mut egui::Ui, now: f64) {
        let ctx = ui.ctx().clone();
        let (response, painter) = ui.allocate_painter(ui.available_size(), Sense::click_and_drag());
        let rect = response.rect;
        self.canvas_rect = rect;
        let origin = rect.min;
        let pointer = response.hover_pos().or(response.interact_pointer_pos());
        let typing = self.editing_text.is_some() || self.nodes.editing.is_some() || self.edges.editing.is_some();
        self.canvas_hovered = response.hovered() || response.dragged();

        if response.clicked() || response.drag_started() {
            self.popup = Popup::None;
        }

        // --- Trackpad del Mac: igual que el táctil de la tableta.
        // Dos dedos = mover, pellizcar (o ⌘/Ctrl + rueda) = zoom.
        // Se usan los eventos crudos, sin el suavizado de egui ni la inercia
        // de macOS (eventos "Momentum"): la inercia, si se quiere, es la propia.
        let mut manual_pan = Vec2::ZERO;
        let mut fingers_lifted = false;
        if response.hovered() {
            let (zoom_delta, scroll) = ctx.input(|i| {
                let mut d = Vec2::ZERO;
                for e in &i.events {
                    if let Event::MouseWheel { unit, delta, source, modifiers, phase } = e {
                        if matches!(phase, egui::TouchPhase::End | egui::TouchPhase::Cancel) {
                            fingers_lifted = true;
                        }
                        if *source == egui::MouseWheelSource::Momentum || modifiers.command || modifiers.ctrl {
                            continue;
                        }
                        d += match unit {
                            egui::MouseWheelUnit::Point => *delta,
                            egui::MouseWheelUnit::Line => *delta * 40.0,
                            egui::MouseWheelUnit::Page => *delta * rect.height(),
                        };
                    }
                }
                (i.zoom_delta(), d)
            });
            if zoom_delta != 1.0 || scroll != Vec2::ZERO {
                let anchor = if self.ink.zoom_to_screen_center { rect.center() } else { pointer.unwrap_or(rect.center()) };
                if zoom_delta != 1.0 {
                    self.zoom_at(anchor, zoom_delta);
                } else {
                    self.offset += scroll;
                    manual_pan += scroll;
                }
                self.touch_center = Some(anchor);
            }
        }

        // --- Táctil de la tableta: los mismos gestos
        self.touch.sensitivity = self.ink.touch_sensitivity;
        self.touch.separate_pan_zoom = self.ink.separate_pan_zoom;
        self.touch.one_finger_mouse = self.ink.one_finger_mouse;
        // El lápiz manda sobre el táctil (rechazo de palma, ver `PenGuard`):
        // - Con la punta apoyada (o recién levantada) no se mueve nada, y lo
        //   que toque la tableta en ese momento (la palma) no cuenta hasta
        //   que se levante.
        // - Con el lápiz solo cerca (sobre la ventana, o hasta 0,4 s después
        //   de alejarlo) mueven el lienzo los dedos que se apoyan de nuevo, si
        //   son dos o más. Antes no se movía nada: al pasar rápido de escribir a
        //   deslizar con dos dedos, la mano aún sostiene el lápiz cerca y el
        //   primer deslizamiento se perdía entero.
        let pen_on_paper = self.pen.in_range() && self.pen_pos.is_some_and(|p| ctx.content_rect().contains(p));
        if pen_on_paper || self.builder.is_some() {
            self.pen_last_near = now;
        }
        if self.builder.is_some() || self.pen.last.is_some_and(|p| p.tip) {
            self.pen_last_tip = now;
        }
        let guard = if !self.ink.palm_rejection {
            touch::PenGuard::Off
        } else if now - self.pen_last_tip < 0.15 {
            touch::PenGuard::Writing
        } else if now - self.pen_last_near < 0.4 {
            touch::PenGuard::Hover
        } else {
            touch::PenGuard::Off
        };
        self.touch.swipe_step = self.ink.gestures.swipe_step;
        self.touch.multi_enabled = self.ink.gestures.needs_multi();
        self.touch.palm = touch::PalmFilter { side: self.ink.palm_side, margin: self.ink.palm_margin, size: self.ink.palm_size };
        let g = self.touch.poll(guard);
        if self.debug && self.touch.buttons != self.last_buttons {
            self.dlog(now, format!("botones de la tableta: 0x{:02x} (antes 0x{:02x})", self.touch.buttons, self.last_buttons));
        }
        // Botones de la tableta: cada uno dispara su acción al pulsarlo (no al
        // soltarlo ni mientras se mantiene). Con el detector abierto, no.
        let pressed = self.touch.buttons & !self.last_buttons;
        self.last_buttons = self.touch.buttons;
        if pressed != 0 && self.popup != Popup::Buttons {
            for i in 0..4 {
                // Sin pasar por el detector, se supone el orden de los bits.
                let mask = match self.ink.tablet_buttons[i] {
                    0 => 1 << i,
                    m => m,
                };
                if pressed & mask != 0 {
                    let a = self.ink.tablet_button_actions[i];
                    if self.debug {
                        self.dlog(now, format!("botón {} de la tableta → {}", i + 1, a.label()));
                    }
                    self.run_action(&ctx, a, now);
                }
            }
        }
        for e in &g.events {
            let a = self.ink.gestures.action(*e);
            if self.debug {
                self.dlog(now, format!("{e:?} → {}", a.label()));
            }
            self.run_action(&ctx, a, now);
        }
        // «Un dedo = ratón»: solo con la ventana al frente. Sin el foco, la
        // tableta la maneja el controlador (intuos-mac-driver), que ya mueve la
        // flecha: si Pizarra también lo hiciera, iría doble.
        if self.ink.one_finger_mouse && ctx.input(|i| i.viewport().focused).unwrap_or(true) {
            if g.cursor != Vec2::ZERO {
                let dt = ctx.input(|i| i.unstable_dt);
                let scale = if cfg!(windows) { ctx.pixels_per_point() } else { 1.0 };
                self.finger_mouse.feed(g.cursor, dt, scale);
                // Se ve la flecha normal mientras se mueve con el dedo.
                self.tablet_mode = false;
                self.touch_center = None;
            }
            if g.click {
                crate::syscursor::click();
            }
        }
        if manual_pan != Vec2::ZERO {
            self.pan_from_tablet = false;
        }
        if g.pan != Vec2::ZERO {
            self.offset += g.pan;
            manual_pan += g.pan;
            self.pan_from_tablet = true;
        }

        // --- Inercia propia (0 = ninguna)
        let dt = ctx.input(|i| i.unstable_dt).clamp(0.001, 0.05);
        if manual_pan != Vec2::ZERO {
            self.pan_vel = self.pan_vel * 0.5 + manual_pan / dt * 0.5;
            self.glide = false;
        } else if self.touch.fingers > 0 && g.center.is_none() && self.touch.status() == touch::STATUS_RECEIVING && self.touch_center.is_some() {
            self.pan_vel = Vec2::ZERO; // dedos quietos sobre la tableta
        }
        let lifted = if self.pan_from_tablet { self.touch.fingers == 0 && g.zoom == 1.0 } else { fingers_lifted };
        if lifted && manual_pan == Vec2::ZERO {
            self.glide = true;
        }
        if self.ink.inertia > 0.0 && self.glide && manual_pan == Vec2::ZERO && self.pan_vel.length() > 15.0 {
            self.offset += self.pan_vel * dt;
            // Constante de tiempo: hasta ~0,8 s con la inercia al máximo.
            self.pan_vel *= (-dt / (self.ink.inertia * 0.8)).exp();
            ctx.request_repaint_after(TICK);
        } else if manual_pan == Vec2::ZERO && (self.glide || self.ink.inertia == 0.0) {
            self.pan_vel = Vec2::ZERO;
        }
        let to_screen = |(x, y): (f32, f32)| pos2(rect.min.x + x * rect.width(), rect.min.y + y * rect.height());
        if let Some(c) = g.center.filter(|_| g.cursor == Vec2::ZERO) {
            // La cruz marca el punto hacia el que se hace el zoom.
            self.touch_center = Some(if self.ink.zoom_to_screen_center { rect.center() } else { to_screen(c) });
        }
        // La cruz se queda hasta que se acerca el lápiz o se pinta: la cruz y
        // el puntero del lápiz nunca se ven a la vez.
        if pen_on_paper || self.builder.is_some() || !self.ink.show_touch_cross {
            self.touch_center = None;
        } else if self.ink.zoom_to_screen_center && self.touch_center.is_some() {
            self.touch_center = Some(rect.center()); // sigue en el centro si cambia la ventana
        }
        if g.zoom != 1.0 {
            let anchor = if self.ink.zoom_to_screen_center {
                rect.center()
            } else {
                g.zoom_center.map(to_screen).unwrap_or(rect.center())
            };
            self.zoom_at(anchor, g.zoom);
        }

        // --- Mover el lienzo con espacio, botón central o derecho
        let space = !typing && ctx.input(|i| i.key_down(Key::Space));
        let panning = response.dragged_by(PointerButton::Middle)
            || response.dragged_by(PointerButton::Secondary)
            || (space && response.dragged_by(PointerButton::Primary));
        if panning {
            self.offset += response.drag_delta();
            ctx.set_cursor_icon(CursorIcon::Grabbing);
        } else if space {
            ctx.set_cursor_icon(CursorIcon::Grab);
        }

        // --- Herramientas
        let pen_active = !self.pen_frame.is_empty() || self.pen.in_range();
        // Lazo con un botón del lápiz: esas muestras no pintan.
        let lasso_busy = self.lasso_pen(&ctx, origin, now);
        if self.swallow_press {
            let held = ctx.input(|i| i.pointer.any_down()) || self.pen_frame.iter().any(|(_, s)| s.tip);
            if held {
                self.pen_frame.clear();
            } else {
                self.swallow_press = false;
            }
        }
        if panning || lasso_busy || self.swallow_press {
            // Nada más que hacer con el puntero este frame.
        } else if self.cleanup.picking() {
            // «Pasar a limpio con IA»: se está eligiendo la zona.
            self.cleanup_input(&ctx, &response, origin, now);
        } else if self.lasso.has_selection() {
            // Hay una selección de lazo: se mueve o se quita.
            self.lasso_input(&ctx, &response, origin);
        } else {
            match self.effective_tool() {
                Tool::Pen | Tool::Highlighter if pen_active => self.pen_draw(response.hovered(), origin),
                Tool::Pen | Tool::Highlighter => self.input_draw(&ctx, &response, origin, now),
                Tool::Eraser => self.input_erase(&response, origin),
                Tool::Shape => self.input_shape(&ctx, &response, origin),
                Tool::Connector => self.input_connector(&response, &painter, origin),
                Tool::Text => self.input_text(&response, &painter, origin),
                Tool::Select => self.input_select(&response, &painter, origin),
            }
            match self.tool {
                Tool::Text if response.hovered() => ctx.set_cursor_icon(CursorIcon::Text),
                _ => {}
            }
        }
        // Seguro: un trazo del lápiz se cierra siempre en cuanto la punta deja
        // de apoyar, aunque se pierda el paquete de "levantado" o se cambie de
        // herramienta a mitad (si no, el siguiente trazo se uniría a este).
        if self.pen_stroke {
            let drawing = self.pen.last.is_some_and(|p| p.in_range && p.tip && !p.eraser && self.ink.pen_action(&p) == PenAction::Nothing);
            if self.builder.is_none() {
                self.pen_stroke = false;
            } else if !drawing {
                if let Some(st) = self.builder.take().and_then(InkBuilder::finish) {
                    self.push_stroke(st);
                }
                self.pen_stroke = false;
            }
        }

        self.shapes_tick(&ctx, now);
        self.nodes_tick(&ctx);
        self.edges_tick(&ctx);

        // --- Dibujo
        if self.fit_on_next_frame {
            self.fit_on_next_frame = false;
            self.fit_document();
        }
        // Texturas del PDF de fondo: a más zoom y más densidad de pantalla, más
        // resolución. (Sin PDF, esto suelta las del documento anterior.)
        self.pdf.begin_frame(&ctx, &self.doc, self.zoom * ctx.pixels_per_point(), now);
        if self.doc.layout.is_pages() {
            self.paint_pages(&ui, &painter, rect, origin, now);
        } else {
            background::paint(&painter, rect, origin, self.offset, self.zoom, self.doc.background);
        }
        self.paint_items(&ctx, &painter, origin);
        self.paint_shape_preview(&painter, origin);

        // Selección
        if let Some(i) = self.selected {
            if let Some(Item::Node(n)) = self.doc.items.get(i) {
                // Las figuras tienen su propia selección: 8 tiradores y guías.
                self.paint_node_selection(&painter, origin, n);
            } else if let Some(item) = self.doc.items.get(i).filter(|it| !matches!(it, Item::Edge(_))) {
                let r = self.item_screen_rect(&painter, origin, item).expand(5.0);
                painter.rect_stroke(r, 6.0, EStroke::new(1.5, ACCENT), egui::StrokeKind::Outside);
                if let Some((_, h)) = self.resize_handle(&painter, origin) {
                    painter.circle_filled(h.center(), 7.0, Color32::WHITE);
                    painter.circle_stroke(h.center(), 7.0, EStroke::new(1.5, ACCENT));
                }
            }
        }
        // Conectores: tiradores del seleccionado, puntos de anclaje, el que
        // se está creando…
        self.paint_edges_overlay(&ctx, &painter, origin);
        self.paint_cleanup_overlay(&painter, origin, now);
        self.paint_lasso(&painter, origin, now);

        // Cruz en el centro del zoom (táctil de la tableta y trackpad)
        if let Some(c) = self.touch_center {
            let dark = self.glass().dark;
            let halo = if dark { Color32::from_black_alpha(150) } else { Color32::from_white_alpha(210) };
            let ink = if dark { Color32::from_white_alpha(230) } else { Color32::from_black_alpha(200) };
            for (w, col) in [(3.5, halo), (1.2, ink)] {
                painter.line_segment([c - vec2(12.0, 0.0), c + vec2(12.0, 0.0)], EStroke::new(w, col));
                painter.line_segment([c - vec2(0.0, 12.0), c + vec2(0.0, 12.0)], EStroke::new(w, col));
            }
        }

        // Cursor del lápiz (el del sistema no se mueve en modo Wacom)
        // Mientras se usa el táctil (o el trackpad) no se ve el puntero.
        // (La palma apoyada al escribir no cuenta como dedos, y con el lápiz
        // cerca un solo contacto tampoco: su puntero se sigue viendo.)
        let touching = self.touch.fingers > 0 && (guard == touch::PenGuard::Off || self.touch.fingers >= 2);
        // Solo aparece con el lápiz cerca de la tableta.
        // Sobre un panel el puntero se dibuja encima de él (ver `pen_pointer_over_ui`).
        let over_ui = |p: Pos2| ctx.layer_id_at(p).is_some_and(|l| l.order != egui::Order::Background);
        if let Some(p) = self.pen_pos.filter(|&p| !touching && !over_ui(p)) {
            let r = match self.effective_tool() {
                Tool::Eraser => self.eraser_radius(),
                Tool::Highlighter => self.width * 2.5,
                _ => (self.width / 2.0).max(2.5),
            };
            let ring = if self.glass().dark { Color32::from_white_alpha(170) } else { Color32::from_black_alpha(140) };
            painter.circle_stroke(p, r + 1.5, EStroke::new(1.0, ring));
            painter.circle_filled(p, 1.5, if self.pen_down { ACCENT } else { ring });
        }

        // Editor de texto flotante
        self.text_editor(&ctx, origin);
        self.node_text_editor(&ctx, &painter, origin);
        self.edge_label_editor(&ctx, &painter, origin);
    }

    fn eraser_radius(&self) -> f32 {
        (self.width * 2.5).max(8.0)
    }

    /// Herramienta activa teniendo en cuenta el lápiz: la goma del lápiz o
    /// el botón que tenga la acción «Goma» borran sin cambiar de herramienta.
    fn effective_tool(&self) -> Tool {
        match self.pen.last {
            Some(p) if p.in_range && (p.eraser || self.ink.pen_action(&p) == PenAction::Eraser) => Tool::Eraser,
            _ => self.tool,
        }
    }

    /// Dibujo con el lápiz en modo Wacom: presión real (1024 niveles) y la
    /// hora exacta de cada paquete, directamente al motor de tinta.
    fn pen_draw(&mut self, hovered: bool, origin: Pos2) {
        let view = origin.to_vec2() + self.offset;
        let th = self.ink.pressure_threshold.clamp(0.0, 0.5);
        let frame = std::mem::take(&mut self.pen_frame);
        for (pos, s) in &frame {
            let drawing = s.tip && !s.eraser && self.ink.pen_action(s) == PenAction::Nothing;
            if drawing {
                if self.builder.is_none() {
                    if !hovered {
                        continue; // empezó encima de un panel
                    }
                    let hl = self.tool == Tool::Highlighter;
                    let width = if hl { self.width * 5.0 } else { self.width };
                    let mut color = self.color;
                    if hl {
                        color = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 90);
                    }
                    self.popup = Popup::None;
                    self.builder = Some(InkBuilder::new(&self.ink, color, hl, width, view, self.zoom));
                    self.pen_stroke = true;
                }
                if let Some(b) = &mut self.builder {
                    let p = ((s.pressure - th) / (1.0 - th)).clamp(0.0, 1.0);
                    b.set_view(view, self.zoom);
                    b.pen_sample(pos.x, pos.y, Some(p), s.t);
                }
            } else if let Some(st) = self.builder.take().and_then(InkBuilder::finish) {
                self.push_stroke(st);
            }
        }
        self.pen_frame = frame;
    }

    fn input_draw(&mut self, ctx: &egui::Context, r: &egui::Response, origin: Pos2, now: f64) {
        let view = origin.to_vec2() + self.offset;
        let start = r.drag_started_by(PointerButton::Primary) || (r.clicked() && self.builder.is_none());
        if start {
            let hl = self.tool == Tool::Highlighter;
            let width = if hl { self.width * 5.0 } else { self.width };
            let mut color = self.color;
            if hl {
                color = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 90);
            }
            let mut b = InkBuilder::new(&self.ink, color, hl, width, view, self.zoom);
            // Empezar donde se apoyó el lápiz, no donde egui detectó el arrastre.
            if let Some(p0) = ctx.input(|i| i.pointer.press_origin()).or(r.interact_pointer_pos()) {
                b.pen_sample(p0.x, p0.y, None, self.last_frame_t);
            }
            self.builder = Some(b);
        }

        if let Some(b) = &mut self.builder {
            b.set_view(view, self.zoom);
            if r.dragged_by(PointerButton::Primary) || start {
                // Todas las posiciones del ratón de este frame, no solo la última:
                // a 60 Hz de pantalla, la tableta manda ~2 por frame.
                let moves: Vec<Pos2> = ctx.input(|i| {
                    i.events
                        .iter()
                        .filter_map(|e| if let Event::PointerMoved(p) = e { Some(*p) } else { None })
                        .collect()
                });
                let n = moves.len();
                let t0 = self.last_frame_t;
                for (k, p) in moves.into_iter().enumerate() {
                    // Los eventos no traen hora: se reparten a lo largo del frame.
                    let t = t0 + (now - t0) * (k + 1) as f64 / n as f64;
                    b.pen_sample(p.x, p.y, None, t);
                }
            }
        }

        if r.drag_stopped() || r.clicked() {
            if let Some(s) = self.builder.take().and_then(InkBuilder::finish) {
                self.push_stroke(s);
            }
        }
    }

    fn input_erase(&mut self, r: &egui::Response, origin: Pos2) {
        if r.drag_started_by(PointerButton::Primary) || r.clicked() {
            self.erase_snapshot = Some(self.doc.clone());
        }
        if r.dragged_by(PointerButton::Primary) || r.clicked() {
            if let Some(p) = r.interact_pointer_pos() {
                let w = self.to_world(origin, p);
                let rad = self.eraser_radius() / self.zoom;
                // Las figuras se borran enteras al tocarlas (las zonas, por el
                // borde o el título, igual que al seleccionarlas). Las notas
                // adhesivas son para escribir encima: pasar la goma por ellas
                // solo borra la tinta; la nota se va con un toque suelto de la
                // goma sobre el papel limpio. Los textos se borran al tocarlos
                // y en una relación, tocar su etiqueta borra solo la etiqueta.
                let tap = r.clicked() && !crate::erase::over_ink(&self.doc.items, w, rad);
                let done = crate::erase::erase_at(&mut self.doc.items, w, rad, tap, &mut self.erase_spared);
                if done.any() {
                    self.erase_changed = true;
                }
                if done.removed > 0 {
                    // Con una nota se va lo escrito encima; los índices cambian.
                    self.after_items_removed();
                }
            }
        }
        if r.drag_stopped() || r.clicked() {
            self.erase_spared.clear();
            if let Some(snap) = self.erase_snapshot.take() {
                if std::mem::take(&mut self.erase_changed) {
                    self.undo.push(snap);
                    self.redo.clear();
                    self.dirty = true;
                }
            }
        }
    }

    fn input_text(&mut self, r: &egui::Response, painter: &egui::Painter, origin: Pos2) {
        if !r.clicked() {
            return;
        }
        let Some(p) = r.interact_pointer_pos() else { return };
        self.finish_text_edit();
        if let Some(i) = self.hit_test(painter, origin, p).filter(|&i| matches!(self.doc.items[i], Item::Text(_))) {
            self.checkpoint();
            self.editing_text = Some(i);
        } else {
            let w = self.to_world(origin, p);
            self.checkpoint();
            self.doc.items.push(Item::Text(TextBox {
                pos: [w.x, w.y - self.text_size / 2.0],
                text: String::new(),
                size: self.text_size,
                color: self.color.to_array(),
            }));
            self.editing_text = Some(self.doc.items.len() - 1);
        }
        self.selected = self.editing_text;
        self.focus_text = true;
    }

    fn input_select(&mut self, r: &egui::Response, painter: &egui::Painter, origin: Pos2) {
        // Los conectores van primero: sus tiradores y las flechitas de
        // "conexión rápida" quedan fuera de las figuras.
        if self.edges_input_edit(r, painter, origin) {
            return;
        }
        // Las figuras de diagrama tienen su propia lógica (tiradores, guías,
        // zonas que arrastran lo de dentro…): si el gesto era suyo, ya está.
        if self.nodes_input_select(r, painter, origin) {
            return;
        }
        if r.double_clicked() {
            if let Some(p) = r.interact_pointer_pos() {
                if let Some(i) = self.hit_test(painter, origin, p) {
                    if matches!(self.doc.items[i], Item::Text(_)) {
                        self.checkpoint();
                        self.editing_text = Some(i);
                        self.focus_text = true;
                        return;
                    }
                }
            }
        }
        if r.clicked() {
            self.finish_text_edit();
            self.finish_node_edit();
            self.selected = r.interact_pointer_pos().and_then(|p| self.hit_test(painter, origin, p));
            if self.selected.is_none() {
                self.leave_selection();
                return;
            }
        }
        if r.drag_started_by(PointerButton::Primary) {
            let Some(p) = r.interact_pointer_pos() else { return };
            let p0 = p - r.drag_delta();
            self.drag = match self.resize_handle(painter, origin) {
                Some((i, h)) if h.expand(4.0).contains(p0) => Some(DragOp::Resize(i)),
                _ => {
                    self.selected = self.hit_test(painter, origin, p0);
                    if self.selected.is_none() {
                        self.leave_selection();
                        self.swallow_press = true;
                        return;
                    }
                    self.selected.map(DragOp::Move)
                }
            };
            if self.drag.is_some() {
                self.checkpoint();
            }
        }
        if r.dragged_by(PointerButton::Primary) {
            let d = r.drag_delta() / self.zoom;
            match self.drag {
                Some(DragOp::Move(i)) => match &mut self.doc.items[i] {
                    Item::Stroke(s) => {
                        s.points.iter_mut().for_each(|q| {
                            q.x += d.x;
                            q.y += d.y;
                        });
                        s.cache = Default::default();
                    }
                    Item::Text(t) => {
                        t.pos[0] += d.x;
                        t.pos[1] += d.y;
                    }
                    Item::Image(im) => {
                        im.pos[0] += d.x;
                        im.pos[1] += d.y;
                    }
                    // Las figuras se mueven en `nodes_input_select` y los
                    // conectores, en `edges_input_edit`.
                    Item::Node(_) | Item::Edge(_) => {}
                },
                Some(DragOp::Resize(i)) => {
                    if let Item::Image(im) = &mut self.doc.items[i] {
                        let aspect = im.size[1] / im.size[0];
                        let nw = (im.size[0] + d.x).max(20.0 / self.zoom);
                        im.size = [nw, nw * aspect];
                    }
                }
                None => {}
            }
        }
        if r.drag_stopped() {
            // Un trazo movido a mano puede haber acabado sobre otra nota.
            if let Some(DragOp::Move(i)) = self.drag {
                self.reattach_stroke(i);
            }
            self.drag = None;
        }
    }

    fn text_editor(&mut self, ctx: &egui::Context, origin: Pos2) {
        let Some(i) = self.editing_text else { return };
        let Some(Item::Text(tb)) = self.doc.items.get(i) else {
            self.editing_text = None;
            return;
        };
        let pos = self.to_screen(origin, pos2(tb.pos[0], tb.pos[1]));
        let font = FontId::proportional(tb.size * self.zoom);
        let color = Color32::from_rgba_unmultiplied(tb.color[0], tb.color[1], tb.color[2], tb.color[3]);
        let mut text = tb.text.clone();
        let focus = std::mem::take(&mut self.focus_text);

        let mut done = false;
        egui::Area::new(egui::Id::unique("text-editor"))
            .fixed_pos(pos)
            .order(egui::Order::Middle)
            .show(ctx, |ui| {
                let edit = egui::TextEdit::multiline(&mut text)
                    .font(font)
                    .text_color(color)
                    .frame(egui::Frame::NONE)
                    .desired_rows(1)
                    .desired_width(1600.0_f32.min((ctx.content_rect().max.x - pos.x - 20.0).max(120.0)))
                    .hint_text("Escribe…");
                let out = ui.add(edit);
                ui.painter().rect_stroke(out.rect.expand(4.0), 6.0, EStroke::new(1.0, ACCENT.linear_multiply(0.7)), egui::StrokeKind::Outside);
                if focus {
                    out.request_focus();
                }
                if out.lost_focus() || ui.input(|i| i.key_pressed(Key::Escape)) {
                    done = true;
                }
            });

        if let Some(Item::Text(tb)) = self.doc.items.get_mut(i) {
            tb.text = text;
        }
        if done {
            self.finish_text_edit();
        }
    }

    /// Curva de un trazo, desde la caché o calculada ahora. Se recalcula si el
    /// zoom ha cambiado mucho (para mantener la densidad de muestras).
    fn geometry(&self, s: &mut Stroke) -> Arc<ink::Geometry> {
        if let Some(g) = &s.cache.0 {
            let r = self.zoom / g.built_zoom;
            if (0.5..=2.0).contains(&r) {
                return g.clone();
            }
        }
        let g = Arc::new(ink::build_geometry(&s.points, self.ink.curve_spacing / self.zoom, self.zoom));
        s.cache.0 = Some(g.clone());
        g
    }

    fn stroke_color(s: &Stroke) -> Color32 {
        Color32::from_rgba_unmultiplied(s.color[0], s.color[1], s.color[2], s.color[3])
    }

    /// Pinta todos los elementos en orden. Los trazos seguidos se juntan en
    /// una sola malla (una llamada de dibujo) y se descartan los que no se ven.
    fn paint_items(&mut self, ctx: &egui::Context, painter: &egui::Painter, origin: Pos2) {
        let t_start = std::time::Instant::now();
        let xf = Transform { origin: origin.to_vec2() + self.offset, zoom: self.zoom };
        let clip = painter.clip_rect();
        let view_world = Rect::from_two_pos(self.to_world(origin, clip.min), self.to_world(origin, clip.max));
        let mut mesh = egui::epaint::Mesh::default();
        let mut visible = 0;
        let mut vertices = 0;
        let flush = |mesh: &mut egui::epaint::Mesh, vertices: &mut usize| {
            if !mesh.is_empty() {
                *vertices += mesh.vertices.len();
                painter.add(egui::Shape::mesh(std::mem::take(mesh)));
            }
        };

        let mut items = std::mem::take(&mut self.doc.items);
        // Primero las zonas de los diagramas (DMZ, LAN…): son el "suelo" y van
        // detrás de todo lo demás, estén donde estén en la lista.
        for (i, item) in items.iter().enumerate() {
            if let Item::Node(n) = item {
                if n.is_zone() {
                    self.paint_node(painter, origin, n, Some(i) == self.nodes.editing);
                }
            }
        }
        // Después los conectores: encima de las zonas y debajo de las
        // figuras (así las flechas "mueren" en el borde de cada figura).
        for (i, item) in items.iter().enumerate() {
            if let Item::Edge(e) = item {
                self.paint_edge(painter, origin, e, &items, Some(i) == self.edges.editing);
            }
        }
        for (i, item) in items.iter_mut().enumerate() {
            if Some(i) == self.editing_text {
                continue;
            }
            match item {
                Item::Node(n) => {
                    if !n.is_zone() {
                        flush(&mut mesh, &mut vertices);
                        self.paint_node(painter, origin, n, Some(i) == self.nodes.editing);
                    }
                }
                Item::Edge(_) => {} // ya pintados, justo encima de las zonas
                Item::Stroke(s) => {
                    // Descarte barato antes de calcular nada.
                    let b = match &s.cache.0 {
                        Some(g) => g.bounds,
                        None => {
                            let k = s.bounds();
                            Rect::from_min_max(pos2(k[0], k[1]), pos2(k[2], k[3]))
                        }
                    };
                    if !b.intersects(view_world) {
                        continue;
                    }
                    let g = self.geometry(s);
                    ink::emit(&g, &mut mesh, &xf, Self::stroke_color(s), !s.highlighter);
                    visible += 1;
                }
                other => {
                    flush(&mut mesh, &mut vertices);
                    self.paint_item(ctx, painter, origin, other);
                }
            }
        }
        self.doc.items = items;

        // Trazo en curso (+ predicción)
        if let Some(b) = &self.builder {
            let mut pts = b.stroke.points.clone();
            pts.extend(b.predicted());
            let g = ink::build_geometry(&pts, self.ink.curve_spacing / self.zoom, self.zoom);
            ink::emit(&g, &mut mesh, &xf, Self::stroke_color(&b.stroke), !b.stroke.highlighter);
        }
        flush(&mut mesh, &mut vertices);

        let ms = t_start.elapsed().as_secs_f32() * 1000.0;
        self.perf = Perf { paint_ms: self.perf.paint_ms * 0.9 + ms * 0.1, visible, vertices };
    }

    fn paint_item(&mut self, ctx: &egui::Context, painter: &egui::Painter, origin: Pos2, item: &Item) {
        match item {
            Item::Stroke(_) | Item::Node(_) | Item::Edge(_) => {} // se pintan en paint_items
            Item::Text(t) => {
                painter.text(
                    self.to_screen(origin, pos2(t.pos[0], t.pos[1])),
                    Align2::LEFT_TOP,
                    &t.text,
                    FontId::proportional(t.size * self.zoom),
                    Color32::from_rgba_unmultiplied(t.color[0], t.color[1], t.color[2], t.color[3]),
                );
            }
            Item::Image(im) => {
                let r = self.item_screen_rect(painter, origin, item);
                if !r.intersects(painter.clip_rect()) {
                    return;
                }
                match self.texture(ctx, im) {
                    Some(t) => {
                        if crate::svg::is_svg(&im.data) {
                            painter.image(t.id(), r, Rect::from_min_max(pos2(0.,0.),pos2(1.,1.)),Color32::WHITE);
                            return;
                        }
                        // Sombra suave para que la imagen "flote" sobre el papel.
                        painter.add(
                            egui::Shadow { offset: [0, 4], blur: 16, spread: 0, color: Color32::from_black_alpha(30) }
                                .as_shape(r, egui::CornerRadius::same(4)),
                        );
                        painter.image(t.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                    }
                    None => {
                        painter.rect_filled(r, 4.0, Color32::from_gray(225));
                        painter.text(r.center(), Align2::CENTER_CENTER, "imagen no válida", FontId::proportional(13.0), Color32::GRAY);
                    }
                }
            }
        }
    }

    // ---------------------------------------------------------------- páginas A4

    /// Mesa gris con las páginas A4 encima (sombra, papel y patrón), su número
    /// y el botón para añadir otra al final.
    fn paint_pages(&mut self, ui: &egui::Ui, painter: &egui::Painter, rect: Rect, origin: Pos2, now: f64) {
        let dark = self.doc.background.paper.is_dark();
        let g = self.glass();
        painter.rect_filled(rect, 0.0, if dark { Color32::from_rgb(12, 13, 16) } else { Color32::from_rgb(222, 223, 228) });
        let pages = self.doc.pages();
        // Sobre un PDF cada página se pinta con su contenido (pdf_doc.rs) en
        // lugar del papel.
        let is_pdf = self.doc.layout.is_pdf();
        for (i, pr) in pages.iter().enumerate() {
            let sr = Rect::from_two_pos(self.to_screen(origin, pr.min), self.to_screen(origin, pr.max));
            if !sr.expand(30.0).intersects(rect) {
                continue;
            }
            painter.add(
                egui::Shadow { offset: [0, 6], blur: 26, spread: 0, color: Color32::from_black_alpha(if dark { 140 } else { 42 }) }
                    .as_shape(sr, egui::CornerRadius::ZERO),
            );
            if is_pdf {
                self.pdf.paint_page(painter, i, *pr, sr, rect);
            } else {
                let clip = painter.with_clip_rect(sr.intersect(rect));
                background::paint(&clip, sr, origin, self.offset, self.zoom, self.doc.background);
            }
            painter.text(
                pos2(sr.max.x, sr.max.y + 8.0),
                Align2::RIGHT_TOP,
                format!("{} / {}", i + 1, pages.len()),
                FontId::proportional(11.5),
                g.dim(),
            );
        }
        if is_pdf {
            self.pdf.end_frame();
        }
        // (A un PDF no se le añaden páginas: tiene las que tiene.)
        if let Some(last) = pages.last().filter(|_| !is_pdf) {
            let at = self.to_screen(origin, pos2(last.center().x, last.max.y)) + vec2(0.0, 34.0);
            let r = Rect::from_center_size(at, vec2(150.0, 32.0));
            if rect.contains_rect(r) {
                let resp = ui.interact(r, egui::Id::unique("add-page-button"), Sense::click());
                let fill = if resp.hovered() { ACCENT.linear_multiply(0.22) } else if dark { Color32::from_white_alpha(18) } else { Color32::from_white_alpha(170) };
                painter.rect(r, 16.0, fill, EStroke::new(1.0, g.dim().linear_multiply(0.4)), egui::StrokeKind::Inside);
                painter.text(r.center(), Align2::CENTER_CENTER, "+  Añadir página", FontId::proportional(13.0), g.fg());
                if resp.clicked() {
                    self.add_page(now);
                }
            }
        }
    }

    // ---------------------------------------------------------------- gestor de proyectos

    fn projects_popup(&mut self, ctx: &egui::Context, now: f64) {
        #[derive(Clone)]
        enum Act {
            Nav(PathBuf),
            Open(PathBuf),
            Submit,
            Cancel,
            Form(Form),
            Duplicate(PathBuf),
            Move(PathBuf, PathBuf),
            Trash(PathBuf),
            OpenFile,
            ImportPdf,
            Close,
        }
        let g = self.glass();
        let screen = ctx.content_rect();
        let size = vec2((screen.width() - 120.0).clamp(600.0, 1400.0), (screen.height() - 140.0).max(380.0));
        let mut act: Option<Act> = None;

        // Fondo oscurecido: clic fuera = cerrar.
        egui::Area::new(egui::Id::unique("pm-backdrop"))
            .order(egui::Order::Middle)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let r = ui.allocate_rect(screen, Sense::click());
                ui.painter().rect_filled(screen, 0.0, Color32::from_black_alpha(if g.dark { 110 } else { 60 }));
                if r.clicked() {
                    act = Some(Act::Close);
                }
            });

        let current = self.file.clone();
        let root = projects::root();
        egui::Area::new(egui::Id::unique("pm-window"))
            .order(egui::Order::Foreground)
            .pivot(Align2::CENTER_CENTER)
            .fixed_pos(screen.center())
            .show(ctx, |ui| {
                let solid = if g.dark { Color32::from_rgb(30, 32, 38) } else { Color32::from_rgb(248, 248, 250) };
                g.frame().fill(solid).inner_margin(egui::Margin::same(18)).show(ui, |ui| {
                    ui.set_width(size.x);
                    ui.set_min_height(size.y);

                    // --- Cabecera: título, ruta y acciones (todo centrado en una línea)
                    ui.horizontal(|ui| {
                        // Altura fija: así todo (títulos, ruta y botones) queda centrado en la misma línea.
                        ui.set_min_height(34.0);
                        ui.label(egui::RichText::new("Proyectos").size(20.0).strong().color(g.fg()));
                        ui.add_space(10.0);
                        ui.label(egui::RichText::new("|").size(16.0).color(g.dim().linear_multiply(0.5)));
                        ui.add_space(6.0);
                        let mut crumbs = vec![("Inicio".to_owned(), root.clone())];
                        if let Ok(rel) = self.pm.dir.strip_prefix(&root) {
                            let mut acc = root.clone();
                            for c in rel.components() {
                                acc = acc.join(c);
                                crumbs.push((c.as_os_str().to_string_lossy().into_owned(), acc.clone()));
                            }
                        }
                        let n = crumbs.len();
                        for (i, (name, path)) in crumbs.into_iter().enumerate() {
                            if i > 0 {
                                ui.label(egui::RichText::new("›").color(g.dim()));
                            }
                            if i + 1 == n {
                                ui.label(egui::RichText::new(name).strong().color(g.fg()));
                            } else if g.text_button(ui, &name).clicked() {
                                act = Some(Act::Nav(path));
                            }
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            if g.text_button(ui, "Cerrar").on_hover_text("Volver al lienzo  (Esc)").clicked() {
                                act = Some(Act::Close);
                            }
                            if g.text_button(ui, "Abrir archivo…").clicked() {
                                act = Some(Act::OpenFile);
                            }
                            if g.text_button(ui, "Importar PDF…").on_hover_text("Crea aquí un proyecto con las páginas del PDF para anotarlo").clicked() {
                                act = Some(Act::ImportPdf);
                            }
                            if g.text_button(ui, "Nueva carpeta").clicked() {
                                act = Some(Act::Form(Form::NewFolder));
                            }
                            if g.text_button(ui, "+ Nuevo proyecto").clicked() {
                                act = Some(Act::Form(Form::NewProject));
                            }
                        });
                    });

                    ui.add_space(6.0);
                    ui.separator();
                    // --- Formulario (nuevo proyecto / carpeta / renombrar)
                    if self.pm.form != Form::None {
                        ui.add_space(6.0);
                        egui::Frame::new()
                            .fill(if g.dark { Color32::from_white_alpha(10) } else { Color32::from_black_alpha(8) })
                            .corner_radius(10.0)
                            .inner_margin(egui::Margin::symmetric(14, 10))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.set_min_height(32.0);
                                    ui.spacing_mut().item_spacing.x = 8.0;
                                    let title = match &self.pm.form {
                                        Form::NewProject => "Nuevo proyecto".to_owned(),
                                        Form::NewFolder => "Nueva carpeta".to_owned(),
                                        Form::Rename(p) => format!("Renombrar «{}»", project_name(p)),
                                        Form::None => String::new(),
                                    };
                                    ui.label(egui::RichText::new(title).strong().color(g.fg()));
                                    let te = ui.add(
                                        egui::TextEdit::singleline(&mut self.pm.name)
                                            .desired_width(300.0)
                                            .margin(egui::Margin::symmetric(8, 6))
                                            .hint_text("Nombre"),
                                    );
                                    if self.pm.focus_name {
                                        te.request_focus();
                                        self.pm.focus_name = false;
                                    }
                                    if te.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                                        act = Some(Act::Submit);
                                    }
                                    if self.pm.form == Form::NewProject {
                                        ui.add_space(8.0);
                                        ui.label(egui::RichText::new("Lienzo").color(g.dim()));
                                        for (label, l) in [
                                            ("Infinito", Layout::Infinite),
                                            ("A4 vertical", Layout::A4 { pages: 1, landscape: false }),
                                            ("A4 horizontal", Layout::A4 { pages: 1, landscape: true }),
                                        ] {
                                            ui.selectable_value(&mut self.pm.layout, l, label);
                                        }
                                    }
                                    let ok = match self.pm.form {
                                        Form::Rename(_) => "Renombrar",
                                        _ => "Crear",
                                    };
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        if g.text_button(ui, "Cancelar").clicked() {
                                            act = Some(Act::Cancel);
                                        }
                                        let b = egui::Button::new(egui::RichText::new(ok).strong().color(Color32::WHITE))
                                            .fill(ACCENT)
                                            .corner_radius(8.0)
                                            .min_size(vec2(84.0, 30.0));
                                        if ui.add(b).clicked() {
                                            act = Some(Act::Submit);
                                        }
                                    });
                                });
                            });
                    }
                    ui.add_space(10.0);

                    // --- Cuadrícula de carpetas y proyectos
                    let folders = projects::all_folders();
                    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                        if self.pm.entries.is_empty() {
                            ui.add_space((ui.available_height() * 0.35).max(40.0));
                            ui.vertical_centered(|ui| {
                                let (r, _) = ui.allocate_exact_size(vec2(64.0, 54.0), Sense::hover());
                                Icon::Folder.paint(ui.painter(), r, g.dim().linear_multiply(0.6));
                                ui.add_space(6.0);
                                ui.label(egui::RichText::new("Esta carpeta está vacía").size(15.0).color(g.fg()));
                                ui.label(egui::RichText::new("Crea un proyecto o una carpeta con los botones de arriba.").color(g.dim()));
                            });
                        }
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = vec2(14.0, 14.0);
                            for e in self.pm.entries.clone() {
                                let is_current = current.as_deref() == Some(e.path.as_path());
                                let r = project_tile(ui, &e, is_current, g);
                                if r.clicked() {
                                    act = Some(if e.is_dir { Act::Nav(e.path.clone()) } else { Act::Open(e.path.clone()) });
                                }
                                r.context_menu(|ui| {
                                    if ui.button(if e.is_dir { "Abrir carpeta" } else { "Abrir" }).clicked() {
                                        act = Some(if e.is_dir { Act::Nav(e.path.clone()) } else { Act::Open(e.path.clone()) });
                                    }
                                    if ui.button("Renombrar…").clicked() {
                                        act = Some(Act::Form(Form::Rename(e.path.clone())));
                                    }
                                    if !e.is_dir && ui.button("Duplicar").clicked() {
                                        act = Some(Act::Duplicate(e.path.clone()));
                                    }
                                    ui.menu_button("Mover a", |ui| {
                                        for f in &folders {
                                            let here = e.path.parent() == Some(f.as_path());
                                            let inside = e.is_dir && f.starts_with(&e.path);
                                            if ui.add_enabled(!here && !inside, egui::Button::new(projects::display(f))).clicked() {
                                                act = Some(Act::Move(e.path.clone(), f.clone()));
                                            }
                                        }
                                    });
                                    ui.separator();
                                    if ui.button("Mover a la papelera").clicked() {
                                        act = Some(Act::Trash(e.path.clone()));
                                    }
                                });
                            }
                        });
                    });
                });
            });

        // --- Acciones (fuera de los cierres para poder tocar self)
        let Some(a) = act else { return };
        self.swallow_press = true;
        let in_path = |file: &Option<PathBuf>, p: &PathBuf| file.as_ref().is_some_and(|f| f == p || f.starts_with(p));
        match a {
            Act::Close => self.popup = Popup::None,
            Act::Cancel => self.pm.form = Form::None,
            Act::Nav(d) => {
                self.pm.dir = d;
                self.pm.form = Form::None;
                self.refresh_projects();
            }
            Act::Form(f) => {
                self.pm.name = match &f {
                    Form::NewProject => "Sin título".into(),
                    Form::NewFolder => "Carpeta nueva".into(),
                    Form::Rename(p) => project_name(p),
                    Form::None => String::new(),
                };
                self.pm.focus_name = true;
                self.pm.form = f;
            }
            Act::Open(p) => {
                if self.file.as_ref() != Some(&p) {
                    if self.dirty {
                        self.last_autosave = f64::MIN;
                        self.autosave(now);
                    }
                    self.open(ctx, Some(p), now);
                }
                self.popup = Popup::None;
            }
            Act::OpenFile => {
                self.popup = Popup::None;
                self.open(ctx, None, now);
            }
            // El proyecto se crea en la carpeta que se está viendo; si se
            // cancela el diálogo, el gestor sigue abierto.
            Act::ImportPdf => self.import_pdf(ctx, None, now),
            Act::Submit => {
                let name = self.pm.name.clone();
                match self.pm.form.clone() {
                    Form::NewProject => {
                        let l = self.pm.layout;
                        self.pm.form = Form::None;
                        self.new_project(ctx, &name, l, now);
                    }
                    Form::NewFolder => match projects::create_folder(&self.pm.dir, &name) {
                        Ok(p) => {
                            self.flash(format!("Carpeta creada · {}", project_name(&p)), now);
                            self.pm.form = Form::None;
                        }
                        Err(e) => self.flash(format!("No se pudo crear la carpeta: {e}"), now),
                    },
                    Form::Rename(p) => match projects::rename(&p, &name) {
                        Ok(to) => {
                            if in_path(&self.file, &p) {
                                let f = self.file.take().unwrap();
                                let nf = to.join(f.strip_prefix(&p).unwrap_or(std::path::Path::new("")));
                                let nf = if f == p { to.clone() } else { nf };
                                projects::set_last_project(Some(&nf));
                                self.file = Some(nf);
                            }
                            self.flash(format!("Renombrado · {}", project_name(&to)), now);
                            self.pm.form = Form::None;
                        }
                        Err(e) => self.flash(format!("No se pudo renombrar: {e}"), now),
                    },
                    Form::None => {}
                }
                self.refresh_projects();
            }
            Act::Duplicate(p) => {
                match projects::duplicate(&p) {
                    Ok(to) => self.flash(format!("Duplicado · {}", project_name(&to)), now),
                    Err(e) => self.flash(format!("No se pudo duplicar: {e}"), now),
                }
                self.refresh_projects();
            }
            Act::Move(p, dir) => {
                match projects::move_to(&p, &dir) {
                    Ok(to) => {
                        if in_path(&self.file, &p) {
                            let f = self.file.take().unwrap();
                            let nf = if f == p { to.clone() } else { to.join(f.strip_prefix(&p).unwrap_or(std::path::Path::new(""))) };
                            projects::set_last_project(Some(&nf));
                            self.file = Some(nf);
                        }
                        self.flash(format!("Movido a {}", projects::display(&dir)), now);
                    }
                    Err(e) => self.flash(format!("No se pudo mover: {e}"), now),
                }
                self.refresh_projects();
            }
            Act::Trash(p) => {
                match projects::trash(&p) {
                    Ok(_) => {
                        if in_path(&self.file, &p) {
                            // Lo que hay en pantalla se conserva en el autoguardado.
                            self.file = None;
                            projects::set_last_project(None);
                            self.dirty = true;
                        }
                        self.flash(format!("«{}» está en la Papelera (se puede recuperar)", project_name(&p)), now);
                    }
                    Err(e) => self.flash(format!("No se pudo mover a la papelera: {e}"), now),
                }
                self.refresh_projects();
            }
        }
    }

    // ---------------------------------------------------------------- teclado y portapapeles

    fn handle_global_input(&mut self, ctx: &egui::Context, now: f64, view_center: Pos2, view_w: f32) {
        // Escribiendo: en un texto del lienzo, en una figura o en cualquier
        // casilla (el buscador de figuras, un nombre de proyecto…). Entonces
        // las teclas son letras, no atajos.
        let typing = self.editing_text.is_some() || self.nodes.editing.is_some() || self.edges.editing.is_some() || ctx.egui_wants_keyboard_input();
        let events = ctx.input(|i| i.events.clone());
        for ev in &events {
            match ev {
                Event::PasteImage(img) => self.add_color_image(img, view_center, view_w),
                Event::Paste(text) if !typing => {
                    self.checkpoint();
                    let size = self.text_size;
                    self.doc.items.push(Item::Text(TextBox {
                        pos: [view_center.x - 100.0, view_center.y],
                        text: text.clone(),
                        size,
                        color: self.color.to_array(),
                    }));
                    self.selected = Some(self.doc.items.len() - 1);
                    self.switch_tool(Tool::Select);
                }
                _ => {}
            }
        }

        // Archivos arrastrados a la ventana
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        for f in dropped {
            let path = f.path().to_path_buf();
            if path.extension().is_some_and(|e| e == "pizarra") {
                self.open(ctx, Some(path), now);
            } else if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf")) {
                self.import_pdf(ctx, Some(path), now);
            } else if let Ok(bytes) = f.bytes() {
                if !self.add_image_bytes(bytes, view_center, view_w) {
                    self.flash("Ese archivo no es una imagen", now);
                }
            }
        }

        let (cmd, shift) = ctx.input(|i| (i.modifiers.command, i.modifiers.shift));
        let pressed = |k: Key| ctx.input(|i| i.key_pressed(k));
        if cmd && pressed(Key::S) {
            self.save(shift, now);
        }
        if cmd && pressed(Key::O) {
            self.open(ctx, None, now);
        }
        if cmd && pressed(Key::P) {
            if self.popup == Popup::Projects {
                self.popup = Popup::None;
            } else {
                self.open_projects(Form::None);
            }
        }
        if cmd && pressed(Key::N) {
            self.open_projects(Form::NewProject);
        }
        if cmd && pressed(Key::E) {
            self.export_pdf(now);
        }
        if cmd && pressed(Key::J) {
            self.toggle_chat();
        }
        if cmd && pressed(Key::Num0) {
            let c = self.canvas_rect.center();
            self.zoom_at(c, 1.0 / self.zoom);
        }
        if typing {
            return;
        }
        if cmd && pressed(Key::Z) {
            if shift { self.redo() } else { self.undo() }
        }
        if !cmd && pressed(Key::D) {
            self.debug = !self.debug;
        }
        if cmd && pressed(Key::D) {
            self.duplicate_selected_node();
        }
        if !cmd && pressed(Key::N) {
            self.toggle_nodes_panel();
        }
        if !cmd {
            for t in Tool::ALL {
                if pressed(t.key()) {
                    self.set_tool(t);
                }
            }
            if pressed(Key::Delete) || pressed(Key::Backspace) {
                self.delete_selection(now);
            }
            if pressed(Key::Escape) {
                self.leave_selection();
                self.lasso.clear();
                self.popup = Popup::None;
                self.focus = false;
            }
        }
    }
}

/// Tarjeta del selector de fondo: miniatura + nombre.
fn tile(ui: &mut egui::Ui, bg: Background, name: &str, selected: bool, g: Glass) -> egui::Response {
    let (rect, r) = ui.allocate_exact_size(vec2(72.0, 70.0), Sense::click());
    let thumb = Rect::from_min_size(rect.min, vec2(72.0, 50.0));
    let p = ui.painter();
    background::paint_preview(&p.with_clip_rect(thumb), thumb, bg);
    let edge = if selected { EStroke::new(2.0, ACCENT) } else { EStroke::new(1.0, if g.dark { Color32::from_white_alpha(30) } else { Color32::from_black_alpha(25) }) };
    p.rect_stroke(thumb, 8.0, edge, egui::StrokeKind::Inside);
    if r.hovered() && !selected {
        p.rect_stroke(thumb, 8.0, EStroke::new(1.5, ACCENT.linear_multiply(0.6)), egui::StrokeKind::Inside);
    }
    p.text(pos2(rect.center().x, rect.max.y - 8.0), Align2::CENTER_CENTER, name, FontId::proportional(11.5), if selected { ACCENT } else { g.fg() });
    r
}

impl eframe::App for Pizarra {
    /// Mete las lecturas del lápiz en la entrada de egui como si fueran un
    /// ratón: así funcionan también los botones, el texto y "Mover".
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        // Para los hilos de la tableta (ver `tablet::has_focus`).
        crate::tablet::set_focus(raw.viewports.get(&raw.viewport_id).and_then(|v| v.focused).unwrap_or(raw.focused));
        self.pen_frame.clear();
        // El ratón o el trackpad del Mac (un dedo) movieron la flecha de verdad
        // (los movimientos del lápiz se añaden más abajo): fuera la cruz, se ve
        // la flecha.
        if !self.pen.in_range() {
            for e in &raw.events {
                if let egui::Event::PointerMoved(p) = e {
                    if let Some(l) = self.mouse_last {
                        self.mouse_travel += (*p - l).length();
                    }
                    self.mouse_last = Some(*p);
                }
            }
            if self.mouse_travel > 4.0 {
                self.tablet_mode = false;
                self.touch_center = None;
            }
        }
        if self.tablet_mode {
            // Mientras se usa la tableta no cuenta lo que se mueva el ratón.
            if self.pen.in_range() || self.touch_hides_arrow() {
                self.mouse_travel = 0.0;
            }
        } else {
            self.mouse_travel = 0.0;
        }
        let samples = self.pen.drain();
        if samples.is_empty() {
            return;
        }
        let content = ctx.content_rect();
        let target = if self.ink.map_to_window {
            content
        } else {
            let (inner, monitor) = ctx.input(|i| (i.viewport().inner_rect, i.viewport().monitor_size));
            match (inner, monitor) {
                // Pantalla completa, expresada en coordenadas de la ventana.
                (Some(inner), Some(m)) => Rect::from_min_size(pos2(-inner.min.x, -inner.min.y), m),
                _ => content,
            }
        };
        let modifiers = ctx.input(|i| i.modifiers);
        for s in samples {
            let pos = pen::map_to(target, self.ink.keep_aspect, s.x, s.y);
            let was_in_range = self.pen_prev.is_some_and(|p| p.in_range);
            if self.debug {
                let t = ctx.input(|i| i.time);
                let p = self.pen_prev.unwrap_or(PenSample { in_range: false, tip: false, eraser: false, button1: false, button2: false, ..s });
                for (now_on, was_on, name) in [
                    (s.in_range, p.in_range, "lápiz cerca"),
                    (s.tip, p.tip, "punta apoyada"),
                    (s.eraser && s.in_range, p.eraser && p.in_range, "goma"),
                    (s.button1, p.button1, "botón 1 del lápiz"),
                    (s.button2, p.button2, "botón 2 del lápiz"),
                ] {
                    if now_on != was_on {
                        self.dlog(t, format!("{name}: {}", if now_on { "sí" } else { "no" }));
                    }
                }
            }
            if s.in_range {
                let action = self.ink.pen_action(&s);
                // Botón con la acción «Mover el lienzo».
                if action == PenAction::Pan {
                    if let Some(lp) = self.pen_pan_last {
                        self.offset += pos - lp;
                    }
                    self.pen_pan_last = Some(pos);
                } else {
                    self.pen_pan_last = None;
                }
                raw.events.push(Event::PointerMoved(pos));
                let down = s.tip && !action.blocks_tip();
                if down != self.pen_down {
                    raw.events.push(Event::PointerButton { pos, button: PointerButton::Primary, pressed: down, modifiers });
                    self.pen_down = down;
                }
                self.pen_pos = Some(pos);
            } else if was_in_range {
                if self.pen_down {
                    raw.events.push(Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, modifiers });
                    self.pen_down = false;
                }
                raw.events.push(Event::PointerGone);
                self.pen_pan_last = None;
                self.pen_pos = None;
            }
            self.pen_frame.push((pos, s));
            self.pen_prev = Some(s);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let now = ctx.input(|i| i.time);
        if let Some((_, t)) = &mut self.status {
            if *t == 0.0 {
                *t = now;
            }
        }

        let screen = ctx.content_rect();
        if !self.canvas_rect.is_positive() {
            self.canvas_rect = screen;
        }
        let center = self.to_world(self.canvas_rect.min, screen.center());
        let view_w = screen.width() / self.zoom;

        self.handle_global_input(&ctx, now, center, view_w);
        egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| self.canvas(ui, now));
        self.floating_ui(&ctx, now, center, view_w);
        self.cleanup_tick(&ctx, now);
        self.chat_tick(&ctx, now);
        self.cleanup_terminal(&ctx, now);
        // Si el detector de botones se cerró por fuera (Esc, clic en el
        // lienzo), se guarda igualmente lo capturado.
        if self.popup != Popup::Buttons && self.touch.capture.is_some() {
            self.finish_detector();
        }
        // La flecha del ratón desaparece en cuanto se usa la tableta (lápiz o
        // táctil) y no vuelve hasta que se mueva el ratón o el trackpad del Mac.
        // Con la cruz del zoom visible tampoco se ve.
        if self.pen.in_range() || self.touch_hides_arrow() {
            if !self.tablet_mode {
                self.mouse_travel = 0.0;
            }
            self.tablet_mode = true;
        }
        if self.tablet_mode || self.touch_center.is_some() {
            ctx.set_cursor_icon(CursorIcon::None);
        }
        self.pen_pointer_over_ui(&ctx);
        if self.debug {
            self.debug_panel(&ctx, now);
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }

        self.autosave(now);
        self.last_frame_t = now;
        if self.builder.is_some() || self.ink.show_perf {
            // Con el lápiz, cada paquete (~133 por segundo) ya pide un frame
            // nuevo desde el hilo lector. Esto solo mantiene vivos los relojes
            // (forma automática, ratón quieto). Con `request_repaint()` sin
            // pausa, el modo sin vsync dibujaría miles de frames por segundo
            // para nada y competiría con los que traen muestras nuevas.
            ctx.request_repaint_after(TICK);
        } else {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(AUTOSAVE_SECS));
        }
    }

    fn on_exit(&mut self) {
        self.last_autosave = f64::MIN;
        self.dirty = true;
        self.autosave(0.0);
    }
}

/// Dibuja en `rect` una muestra sintética procesada con los ajustes `s`:
/// curva que acelera y frena, con algo de temblor, a 133 muestras/s.
fn preview_stroke(p: &egui::Painter, rect: Rect, s: &InkSettings, color: Color32) {
    let mut b = InkBuilder::new(s, color, false, 5.0, rect.min.to_vec2(), 1.0);
    let mut t = 0.0;
    let mut x = 16.0;
    let mut k: u32 = 7;
    while x < rect.width() - 16.0 {
        let u = x / rect.width();
        // Velocidad variable: lento en los extremos, rápido en el centro.
        let speed = 250.0 + 2200.0 * (u * std::f32::consts::PI).sin().powi(2);
        k = k.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        let jitter = ((k >> 16) % 100) as f32 / 100.0 - 0.5;
        let y = rect.height() / 2.0 + (u * 11.0).sin() * 22.0 + jitter * 2.5;
        // El constructor trabaja en coordenadas de pantalla.
        b.pen_sample(rect.min.x + x, rect.min.y + y, None, t);
        t += 1.0 / 133.0;
        x += speed / 133.0;
    }
    if let Some(st) = b.finish() {
        let g = ink::build_geometry(&st.points, s.curve_spacing, 1.0);
        let mut mesh = egui::epaint::Mesh::default();
        ink::emit(&g, &mut mesh, &Transform { origin: rect.min.to_vec2(), zoom: 1.0 }, color, true);
        p.add(egui::Shape::mesh(mesh));
    }
}

/// Explicación corta de cada punta (cabe en una línea del selector).
fn short_help(tip: Tip) -> &'static str {
    match tip {
        Tip::Round => "Grosor fijo · acaba redonda, sin afilar",
        Tip::RoundPressure => "Grosor con presión · acaba redonda",
        Tip::Pen => "Grosor con presión · final afilado",
        Tip::Brush => "Mucho contraste · final largo y fino",
    }
}

/// Trazo de muestra (una ola) con los ajustes dados, para elegir la punta.
/// Lleva presión: sube al apoyar, cae al levantar, como con el lápiz de verdad.
fn preview_tip(p: &egui::Painter, rect: Rect, s: &InkSettings, color: Color32, width: f32) {
    let mut b = InkBuilder::new(s, color, false, width, Vec2::ZERO, 1.0);
    let n = 48;
    for k in 0..=n {
        let u = k as f32 / n as f32;
        let x = rect.min.x + u * rect.width();
        let y = rect.center().y - (u * std::f32::consts::TAU).sin() * rect.height() * 0.38;
        let pr = (u * 6.0).min(1.0).min((1.0 - u) * 6.0) * 0.75 + 0.05 * (u * 9.0).sin();
        b.pen_sample(x, y, Some(pr.clamp(0.0, 1.0)), k as f64 * 0.008);
    }
    if let Some(st) = b.finish() {
        let g = ink::build_geometry(&st.points, s.curve_spacing, 1.0);
        let mut mesh = egui::epaint::Mesh::default();
        ink::emit(&g, &mut mesh, &Transform { origin: Vec2::ZERO, zoom: 1.0 }, color, true);
        p.add(egui::Shape::mesh(mesh));
    }
}

/// Ficha de una carpeta o un proyecto en el gestor.
fn project_tile(ui: &mut egui::Ui, e: &projects::Entry, current: bool, g: Glass) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(196.0, 168.0), Sense::click());
    let p = ui.painter();
    let base = if g.dark { Color32::from_white_alpha(10) } else { Color32::from_white_alpha(140) };
    let fill = if resp.hovered() { ACCENT.linear_multiply(0.16) } else { base };
    let border = if current { EStroke::new(2.0, ACCENT) } else { EStroke::new(1.0, g.dim().linear_multiply(0.25)) };
    p.rect(rect, 14.0, fill, border, egui::StrokeKind::Inside);

    // Miniatura
    let art = Rect::from_min_max(rect.min + vec2(12.0, 12.0), pos2(rect.max.x - 12.0, rect.min.y + 108.0));
    if e.is_dir {
        let r = Rect::from_center_size(art.center(), vec2(84.0, 70.0));
        Icon::Folder.paint(p, r, ACCENT);
    } else {
        let paper = if g.dark { Color32::from_rgb(38, 40, 48) } else { Color32::WHITE };
        let page = match e.layout {
            Some(Layout::A4 { landscape: true, .. }) => Rect::from_center_size(art.center(), vec2(96.0, 68.0)),
            Some(Layout::A4 { .. } | Layout::Pdf { .. }) => Rect::from_center_size(art.center(), vec2(66.0, 92.0)),
            _ => art.shrink2(vec2(18.0, 6.0)),
        };
        p.add(egui::Shadow { offset: [0, 3], blur: 10, spread: 0, color: Color32::from_black_alpha(35) }.as_shape(page, egui::CornerRadius::same(3)));
        p.rect_filled(page, 3.0, paper);
        if matches!(e.layout, Some(Layout::Pdf { .. })) {
            // Proyecto sobre PDF: renglones de "texto impreso" y la etiqueta PDF.
            for k in 0..7 {
                let y = page.min.y + 12.0 + k as f32 * 7.0;
                p.line_segment([pos2(page.min.x + 8.0, y), pos2(page.max.x - 8.0 - (k % 3) as f32 * 9.0, y)], EStroke::new(1.0, g.dim().linear_multiply(0.4)));
            }
            let tag = Rect::from_min_size(pos2(page.min.x + 8.0, page.max.y - 26.0), vec2(34.0, 16.0));
            p.rect_filled(tag, 4.0, Color32::from_rgb(226, 61, 52));
            p.text(tag.center(), Align2::CENTER_CENTER, "PDF", FontId::proportional(10.5), Color32::WHITE);
        } else if matches!(e.layout, Some(Layout::A4 { .. })) {
            for k in 0..5 {
                let y = page.min.y + 14.0 + k as f32 * 9.0;
                p.line_segment([pos2(page.min.x + 9.0, y), pos2(page.max.x - 9.0 - (k % 2) as f32 * 14.0, y)], EStroke::new(1.5, g.dim().linear_multiply(0.45)));
            }
        } else {
            let mut y = page.min.y + 10.0;
            while y < page.max.y - 4.0 {
                let mut x = page.min.x + 10.0;
                while x < page.max.x - 4.0 {
                    p.circle_filled(pos2(x, y), 1.0, g.dim().linear_multiply(0.5));
                    x += 12.0;
                }
                y += 12.0;
            }
        }
    }

    // Nombre y detalle
    let mut name = e.name.clone();
    if name.chars().count() > 24 {
        name = name.chars().take(23).collect::<String>() + "…";
    }
    p.text(pos2(rect.min.x + 14.0, rect.max.y - 46.0), Align2::LEFT_TOP, name, FontId::proportional(13.5), g.fg());
    let detail = if e.is_dir {
        match e.count {
            0 => "Carpeta vacía".to_owned(),
            1 => "1 elemento".to_owned(),
            n => format!("{n} elementos"),
        }
    } else {
        let kind = match e.layout {
            Some(Layout::A4 { landscape: true, .. }) => "A4 horizontal",
            Some(Layout::A4 { .. }) => "A4",
            Some(Layout::Pdf { .. }) => "PDF",
            _ => "Infinito",
        };
        format!("{kind} · {}", projects::ago(e.modified))
    };
    p.text(pos2(rect.min.x + 14.0, rect.max.y - 26.0), Align2::LEFT_TOP, detail, FontId::proportional(11.5), g.dim());
    resp
}

/// Nombre del proyecto a partir de su archivo.
fn project_name(p: &std::path::Path) -> String {
    p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Sin título".into())
}

fn autosave_path() -> Option<PathBuf> {
    dirs::document_dir().map(|d| d.join("Pizarra").join("autoguardado.pizarra"))
}


#[cfg(test)]
mod selection_tests {
    use super::{SelectionReturn, Tool};

    #[test]
    fn al_salir_recupera_cada_herramienta_incluso_tras_otra_insercion() {
        for original in Tool::ALL.into_iter().filter(|t| *t != Tool::Select) {
            let mut active = original;
            let mut selection = SelectionReturn::default();
            selection.switch(&mut active, Tool::Select);
            selection.switch(&mut active, Tool::Select);
            assert!(active == Tool::Select);
            selection.restore(&mut active);
            assert!(active == original);
        }
    }

    #[test]
    fn respeta_el_cambio_manual_y_actualiza_el_retorno() {
        let mut active = Tool::Highlighter;
        let mut selection = SelectionReturn::default();
        selection.switch(&mut active, Tool::Select);
        selection.switch(&mut active, Tool::Eraser);
        selection.restore(&mut active);
        assert!(active == Tool::Eraser);
        selection.switch(&mut active, Tool::Select);
        selection.restore(&mut active);
        assert!(active == Tool::Eraser);
    }
}
