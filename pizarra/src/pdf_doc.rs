//! PDF como fondo del lienzo: abrirlo, pintarlo nítido a cualquier zoom y
//! dejar que el resto de la app dibuje encima como si fueran páginas A4.
//!
//! Ideas clave (para quien lea esto aprendiendo):
//!
//! - **El PDF no se convierte en imágenes al importarlo.** Se guarda tal cual
//!   dentro del proyecto (`Doc::pdf`) y se *dibuja* cada vez que hace falta con
//!   el motor de PDF del sistema: Quartz en macOS (el de Vista Previa) y
//!   `Windows.Data.Pdf` en Windows (el de Edge). Por eso no hay ninguna
//!   biblioteca externa (.dylib / .dll) que repartir con la app.
//!
//! - **Un motor por sistema, una sola interfaz.** Cada motor vive en su módulo
//!   (`quartz`, `winrt`) y ofrece exactamente lo mismo: `Renderer::open`,
//!   `page_count`, `page_size_pt` y `render`. Más abajo, un `use … as motor`
//!   con `#[cfg]` elige cuál se compila; todo lo demás (teselas, niveles,
//!   hilos, caché) es código común que no sabe en qué sistema está.
//!
//! - **Nitidez con zoom: teselas.** Una textura con la página entera a zoom
//!   12× ocuparía gigas. En su lugar la página se parte en una rejilla de
//!   teselas de 1024 × 1024 píxeles *a la resolución de la pantalla* y solo se
//!   dibujan las que se ven. Así el coste depende de lo que cabe en la ventana,
//!   no del zoom, y el texto se ve siempre nítido.
//!
//! - **Niveles de zoom.** Si se redibujara a cada cambio minúsculo de zoom
//!   (un pellizco genera decenas por segundo) no daría tiempo. La resolución
//!   se redondea hacia arriba a "niveles" que crecen de √2 en √2: una tesela
//!   vale para todo un tramo de zoom y nunca se estira más allá de su tamaño
//!   (como mucho se encoge un 30 %, que no se nota).
//!
//! - **Fuera del hilo de la interfaz.** Dibujar una página puede tardar
//!   decenas de milisegundos; lo hacen dos hilos de trabajo. Mientras llega la
//!   tesela nítida se ve lo que ya había: una miniatura de la página entera
//!   (siempre en memoria mientras la página esté a la vista) y, encima, las
//!   teselas del nivel anterior.
//!
//! - **Memoria acotada.** Las texturas se guardan en una caché con un tope
//!   (`BUDGET_BYTES`); al superarlo se tiran las que llevan más tiempo sin verse.

use crate::background::{Background, Paper, Pattern};
use crate::model::{Doc, Layout, PdfSource};
use eframe::egui::{self, Color32, Painter, Rect, TextureHandle, pos2, vec2};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};

/// Un punto PDF (1/72 de pulgada) en unidades del mundo (1/96 de pulgada).
pub const PT_TO_WORLD: f32 = 96.0 / 72.0;

/// Lado de una tesela, en píxeles.
const TILE: u32 = 1024;
/// Lado mayor de la miniatura de página entera, en píxeles.
const BASE_SIDE: f32 = 1024.0;
/// Tope de memoria de texturas (teselas + miniaturas).
const BUDGET_BYTES: usize = 384 * 1024 * 1024;
/// Cuánto debe quedarse quieto el zoom antes de redibujar a otro nivel.
const SETTLE_SECS: f64 = 0.12;
/// Hilos que dibujan (cada uno con su propia copia abierta del PDF).
const WORKERS: usize = 2;
/// "Nivel" reservado para la miniatura de página entera.
const BASE: i32 = i32::MIN;

// ---------------------------------------------------------------- motor según el sistema
//
// `#[cfg(condición)]` hace que la línea de debajo solo exista al compilar para
// ese sistema. De estas tres parejas siempre queda exactamente una, así que
// `motor::Renderer` existe en todos los sistemas y siempre con los mismos
// métodos. (`windows` es la forma corta de `target_os = "windows"`.)
#[cfg(target_os = "macos")]
use quartz as motor;

#[cfg(windows)]
mod winrt;
#[cfg(windows)]
use winrt as motor;

#[cfg(not(any(target_os = "macos", windows)))]
use sin_motor as motor;

/// Ejecuta `f` en un hilo aparte y espera su resultado.
///
/// Solo hace falta en Windows: su API de PDF es asíncrona y aquí se espera
/// "parado" a que termine. Hacer eso en el hilo de la ventana puede dejarla
/// bloqueada (ese hilo es el que reparte los mensajes del sistema); en un
/// hilo propio, recién creado, no hay ese riesgo. Abrir un PDF o exportarlo
/// se llama desde la interfaz, de ahí este desvío.
#[cfg(windows)]
fn off_ui_thread<T: Send>(f: impl FnOnce() -> T + Send) -> T {
    // `scope` permite que el hilo use datos prestados (los bytes del PDF)
    // porque garantiza que termina antes de volver.
    match std::thread::scope(|s| s.spawn(f).join()) {
        Ok(v) => v,
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

/// En macOS Quartz es síncrono: se llama directamente, sin hilo.
#[cfg(not(windows))]
fn off_ui_thread<T>(f: impl FnOnce() -> T) -> T {
    f()
}

// ---------------------------------------------------------------- importar

/// Convierte los bytes de un PDF en un documento nuevo: una página del lienzo
/// por cada página del PDF, con su tamaño propio.
pub fn import(bytes: Vec<u8>) -> Result<Doc, String> {
    let sizes = page_sizes(&bytes)?;
    if sizes.is_empty() {
        return Err("el PDF no tiene páginas".into());
    }
    Ok(Doc {
        layout: Layout::Pdf { pages: sizes.len() as u32 },
        // Sobre un PDF el "papel" es el propio PDF: fondo blanco y sin patrón.
        background: Background { pattern: Pattern::Plain, paper: Paper::White },
        pdf: Some(Arc::new(PdfSource { sizes, data: Arc::new(bytes) })),
        ..Doc::default()
    })
}

/// Tamaño visible de cada página (recorte y giro aplicados), en unidades del mundo.
pub fn page_sizes(bytes: &[u8]) -> Result<Vec<[f32; 2]>, String> {
    off_ui_thread(|| {
        let r = motor::Renderer::open(bytes)?;
        Ok((0..r.page_count())
            .map(|i| {
                // Una página ilegible no debe impedir abrir el resto: se supone A4.
                let [w, h] = r.page_size_pt(i).unwrap_or([595.276, 841.89]);
                [w * PT_TO_WORLD, h * PT_TO_WORLD]
            })
            .collect())
    })
}

/// Dibuja una página entera a `dpi` puntos por pulgada. Devuelve (ancho, alto, RGBA).
/// Se usa al exportar cuando no se puede reutilizar el PDF original.
pub fn rasterize_page(bytes: &[u8], page: usize, dpi: f32) -> Result<(u32, u32, Vec<u8>), String> {
    off_ui_thread(|| {
        let r = motor::Renderer::open(bytes)?;
        let [w, h] = r.page_size_pt(page).ok_or("página no encontrada")?;
        let scale = dpi / 72.0;
        let (pw, ph) = ((w * scale).ceil().max(1.0) as u32, (h * scale).ceil().max(1.0) as u32);
        let rgba = r.render(page, scale as f64, 0, 0, pw, ph).ok_or("no se pudo dibujar la página")?;
        Ok((pw, ph, rgba))
    })
}

// ---------------------------------------------------------------- niveles y teselas

/// Píxeles por unidad del mundo en el nivel `k`: crece de √2 en √2.
fn level_scale(k: i32) -> f32 {
    2f32.powf(k as f32 / 2.0)
}

/// Nivel más bajo cuya resolución alcanza `px_per_world` (redondeo hacia arriba,
/// para que la textura nunca tenga que estirarse).
fn level_for(px_per_world: f32) -> i32 {
    // El pequeño margen evita saltar de nivel por un error de redondeo.
    (2.0 * px_per_world.max(1e-3).log2() - 1e-3).ceil() as i32
}

/// Escala de la miniatura de una página: su lado mayor mide `BASE_SIDE` píxeles.
fn base_scale(size: egui::Vec2) -> f32 {
    BASE_SIDE / size.x.max(size.y).max(1.0)
}

/// Identifica una textura: página, nivel de zoom y posición en la rejilla.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct Key {
    page: u32,
    level: i32,
    tx: u32,
    ty: u32,
}

/// Encargo para los hilos de trabajo: qué trozo de qué página y a qué escala.
#[derive(Clone, Copy, Debug)]
struct Job {
    key: Key,
    /// Píxeles por unidad del mundo.
    scale: f32,
    /// Esquina superior izquierda del trozo, en píxeles de la página a esa escala.
    x: u32,
    y: u32,
    w: u32,
    h: u32,
}

/// Geometría de la rejilla de teselas de una página en un nivel.
struct Grid {
    scale: f32,
    /// Tamaño de la página en píxeles a esta escala.
    px: [u32; 2],
}

impl Grid {
    fn new(size: egui::Vec2, level: i32) -> Self {
        let scale = level_scale(level);
        Self { scale, px: [(size.x * scale).ceil().max(1.0) as u32, (size.y * scale).ceil().max(1.0) as u32] }
    }
    fn cols(&self) -> u32 {
        self.px[0].div_ceil(TILE)
    }
    fn rows(&self) -> u32 {
        self.px[1].div_ceil(TILE)
    }
    /// Rectángulo en píxeles (x, y, ancho, alto) de la tesela: las del borde
    /// derecho e inferior son más pequeñas.
    fn tile_px(&self, tx: u32, ty: u32) -> (u32, u32, u32, u32) {
        let (x, y) = (tx * TILE, ty * TILE);
        (x, y, TILE.min(self.px[0] - x), TILE.min(self.px[1] - y))
    }
    /// La misma tesela en unidades del mundo, relativa a la esquina de la página.
    fn tile_world(&self, tx: u32, ty: u32) -> Rect {
        let (x, y, w, h) = self.tile_px(tx, ty);
        Rect::from_min_size(pos2(x as f32, y as f32) / self.scale, vec2(w as f32, h as f32) / self.scale)
    }
    /// Teselas que tocan `area` (mundo, relativo a la página): rangos inclusivos.
    fn range(&self, area: Rect) -> Option<(u32, u32, u32, u32)> {
        if !area.is_positive() {
            return None;
        }
        let t = TILE as f32 / self.scale;
        let lo = |v: f32| (v / t).floor().max(0.0) as u32;
        let (x0, y0) = (lo(area.min.x), lo(area.min.y));
        let (x1, y1) = (lo(area.max.x).min(self.cols() - 1), lo(area.max.y).min(self.rows() - 1));
        (x0 <= x1 && y0 <= y1).then_some((x0, y0, x1, y1))
    }
}

// ---------------------------------------------------------------- hilos de trabajo

/// Lo que comparten la interfaz y los hilos de trabajo.
#[derive(Default)]
struct Shared {
    /// Encargos pendientes, el más urgente primero. La interfaz la reescribe
    /// entera en cada frame: lo que ya no se ve deja de estar en la cola.
    queue: VecDeque<Job>,
    /// Encargos que algún hilo está dibujando ahora mismo.
    in_flight: HashSet<Key>,
    quit: bool,
}

struct Workers {
    shared: Arc<(Mutex<Shared>, Condvar)>,
    rx: Receiver<(Key, egui::ColorImage)>,
}

impl Workers {
    fn spawn(data: Arc<Vec<u8>>, ctx: &egui::Context) -> Self {
        let shared = Arc::new((Mutex::new(Shared::default()), Condvar::new()));
        let (tx, rx) = channel();
        for i in 0..WORKERS {
            let (shared, data, tx, ctx) = (shared.clone(), data.clone(), tx.clone(), ctx.clone());
            let _ = std::thread::Builder::new().name(format!("pdf-{i}")).spawn(move || worker(shared, data, tx, ctx));
        }
        Self { shared, rx }
    }
}

impl Drop for Workers {
    /// Al cambiar de documento los hilos terminan solos (y cierran su PDF).
    fn drop(&mut self) {
        if let Ok(mut s) = self.shared.0.lock() {
            s.quit = true;
            s.queue.clear();
        }
        self.shared.1.notify_all();
    }
}

fn worker(shared: Arc<(Mutex<Shared>, Condvar)>, data: Arc<Vec<u8>>, tx: Sender<(Key, egui::ColorImage)>, ctx: egui::Context) {
    // Cada hilo abre el PDF por su cuenta: un documento de Quartz no se debe
    // compartir entre hilos, pero varios documentos independientes sí.
    // (En Windows se hace igual: así el código es el mismo.)
    let Ok(renderer) = motor::Renderer::open(&data) else { return };
    let (lock, cond) = &*shared;
    loop {
        let job = {
            let Ok(mut s) = lock.lock() else { return };
            loop {
                if s.quit {
                    return;
                }
                if let Some(j) = s.queue.pop_front() {
                    s.in_flight.insert(j.key);
                    break j;
                }
                s = match cond.wait(s) {
                    Ok(s) => s,
                    Err(_) => return,
                };
            }
        };
        // Escala en píxeles por punto PDF (los motores trabajan en puntos).
        let px_per_pt = (job.scale * PT_TO_WORLD) as f64;
        let image = renderer
            .render(job.key.page as usize, px_per_pt, job.x, job.y, job.w, job.h)
            // Si la página no se puede dibujar se entrega en blanco para no
            // pedirla una y otra vez.
            .unwrap_or_else(|| vec![255; (job.w * job.h * 4) as usize]);
        let image = egui::ColorImage::from_rgba_premultiplied([job.w as usize, job.h as usize], &image);
        // Primero se entrega y después se da por terminada: así la interfaz
        // nunca la ve "ni pendiente ni hecha" y no la encarga dos veces.
        let sent = tx.send((job.key, image)).is_ok();
        if let Ok(mut s) = lock.lock() {
            s.in_flight.remove(&job.key);
        }
        if !sent {
            return;
        }
        ctx.request_repaint();
    }
}

// ---------------------------------------------------------------- la vista

struct Tile {
    tex: TextureHandle,
    bytes: usize,
    /// Último frame en que se pintó (para tirar las más viejas).
    used: u64,
}

/// Caché de texturas del PDF abierto y cola de lo que falta por dibujar.
/// Vive en la app; `app.rs` solo llama a `begin_frame`, `paint_page` y `end_frame`.
#[derive(Default)]
pub struct PdfView {
    /// PDF al que pertenecen las texturas (para detectar que se abrió otro).
    source: Option<Arc<Vec<u8>>>,
    workers: Option<Workers>,
    tiles: HashMap<Key, Tile>,
    bytes: usize,
    frame: u64,
    /// Nivel de zoom que se está pintando.
    level: Option<i32>,
    /// Nivel anterior: sus teselas se siguen viendo hasta que llegan las nuevas.
    prev_level: Option<i32>,
    /// Nivel al que apunta el zoom ahora y desde cuándo (para esperar a que pare).
    candidate: (i32, f64),
    /// Píxeles de pantalla por unidad del mundo en este frame.
    px_per_world: f32,
    /// Lo que se ha echado en falta este frame, con su urgencia (menor = antes).
    wanted: Vec<(f32, Job)>,
    /// Falta alguna tesela nítida de las visibles.
    incomplete: bool,
}

impl PdfView {
    /// Al empezar a pintar: recoge las texturas terminadas y decide el nivel.
    /// `px_per_world` = zoom × píxeles físicos por punto de pantalla.
    pub fn begin_frame(&mut self, ctx: &egui::Context, doc: &Doc, px_per_world: f32, now: f64) {
        let data = doc.pdf.as_ref().filter(|_| doc.layout.is_pdf()).map(|p| p.data.clone());
        let same = match (&self.source, &data) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if !same {
            // Otro documento: se tira todo y se arrancan hilos con el PDF nuevo.
            *self = Self { workers: data.as_ref().map(|d| Workers::spawn(d.clone(), ctx)), source: data, ..Self::default() };
        }
        let Some(w) = &self.workers else { return };
        self.frame += 1;
        self.px_per_world = px_per_world;
        self.wanted.clear();
        self.incomplete = false;

        // Texturas recién dibujadas → a la GPU.
        while let Ok((key, image)) = w.rx.try_recv() {
            let bytes = image.width() * image.height() * 4;
            // La miniatura se ve muy reducida al alejar el zoom: con mipmaps no
            // parpadea. Las teselas se ven casi a tamaño real: no los necesitan.
            let options = egui::TextureOptions {
                mipmap_mode: (key.level == BASE).then_some(egui::TextureFilter::Linear),
                ..egui::TextureOptions::LINEAR
            };
            let tex = ctx.load_texture(format!("pdf-{}-{}-{}-{}", key.page, key.level, key.tx, key.ty), image, options);
            if let Some(old) = self.tiles.insert(key, Tile { tex, bytes, used: self.frame }) {
                self.bytes -= old.bytes;
            }
            self.bytes += bytes;
        }

        // Nivel de zoom: se cambia cuando el zoom lleva un momento quieto.
        let target = level_for(px_per_world);
        match self.level {
            None => self.level = Some(target),
            Some(cur) if cur != target => {
                if self.candidate.0 != target {
                    self.candidate = (target, now);
                }
                if now - self.candidate.1 >= SETTLE_SECS {
                    self.prev_level = Some(cur);
                    self.level = Some(target);
                } else {
                    // Volver a mirar cuando venza la espera aunque nadie toque nada.
                    ctx.request_repaint_after(std::time::Duration::from_secs_f64(SETTLE_SECS));
                }
            }
            Some(cur) => self.candidate = (cur, now),
        }
    }

    /// Pinta la página `page` del PDF. `world` es su rectángulo en el mundo,
    /// `screen` el mismo en pantalla y `view` la parte visible del lienzo.
    pub fn paint_page(&mut self, painter: &Painter, page: usize, world: Rect, screen: Rect, view: Rect) {
        let painter = painter.with_clip_rect(screen.intersect(view));
        // Un PDF no pinta su propio papel: se da por hecho que es blanco.
        painter.rect_filled(screen, 0.0, Color32::WHITE);
        if self.workers.is_none() || !world.is_positive() {
            return;
        }
        let zoom = screen.width() / world.width();
        let page = page as u32;
        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        // Urgencia: lo más cercano al centro de la vista se dibuja antes.
        let urgency = |r: Rect| r.center().distance(view.center());

        // 1) Miniatura de la página entera (lo primero que se pide).
        let bs = base_scale(world.size());
        let base = Key { page, level: BASE, tx: 0, ty: 0 };
        let frame = self.frame;
        if let Some(t) = self.tiles.get_mut(&base) {
            t.used = frame;
            painter.image(t.tex.id(), screen, uv, Color32::WHITE);
        } else {
            let (w, h) = ((world.width() * bs).ceil().max(1.0) as u32, (world.height() * bs).ceil().max(1.0) as u32);
            // Negativo: por delante de cualquier tesela.
            self.wanted.push((urgency(screen) - 1e6, Job { key: base, scale: bs, x: 0, y: 0, w, h }));
        }
        // Con el zoom alejado la miniatura ya tiene resolución de sobra.
        if self.px_per_world <= bs {
            return;
        }

        // 2) Teselas nítidas de la parte visible (con un margen para que al
        //    desplazarse ya estén listas), sobre las del nivel anterior.
        let margin = 256.0;
        let visible = screen.intersect(view.expand(margin));
        let local = Rect::from_min_max(((visible.min - screen.min) / zoom).to_pos2(), ((visible.max - screen.min) / zoom).to_pos2());
        let Some(level) = self.level else { return };
        for (lvl, request) in [(self.prev_level, false), (Some(level), true)] {
            let Some(lvl) = lvl.filter(|l| request || *l != level) else { continue };
            let grid = Grid::new(world.size(), lvl);
            let Some((x0, y0, x1, y1)) = grid.range(local) else { continue };
            for ty in y0..=y1 {
                for tx in x0..=x1 {
                    let key = Key { page, level: lvl, tx, ty };
                    let tw = grid.tile_world(tx, ty);
                    let dest = Rect::from_min_size(screen.min + tw.min.to_vec2() * zoom, tw.size() * zoom);
                    if let Some(t) = self.tiles.get_mut(&key) {
                        t.used = frame;
                        painter.image(t.tex.id(), dest, uv, Color32::WHITE);
                    } else if request {
                        self.incomplete = true;
                        let (x, y, w, h) = grid.tile_px(tx, ty);
                        self.wanted.push((urgency(dest), Job { key, scale: grid.scale, x, y, w, h }));
                    }
                }
            }
        }
    }

    /// Al terminar de pintar: encarga lo que falta y libera memoria.
    pub fn end_frame(&mut self) {
        let Some(w) = &self.workers else { return };
        // Ya está todo nítido: las teselas del nivel anterior sobran.
        if !self.incomplete {
            self.prev_level = None;
        }
        self.wanted.sort_by(|a, b| a.0.total_cmp(&b.0));
        if let Ok(mut s) = w.shared.0.lock() {
            let jobs: VecDeque<Job> = self.wanted.iter().map(|(_, j)| *j).filter(|j| !s.in_flight.contains(&j.key)).collect();
            s.queue = jobs;
        }
        w.shared.1.notify_all();

        // Caché llena: fuera las texturas que más tiempo llevan sin pintarse
        // (nunca las de este frame, aunque se supere el tope un momento).
        if self.bytes > BUDGET_BYTES {
            let mut old: Vec<(u64, Key)> = self.tiles.iter().filter(|(_, t)| t.used < self.frame).map(|(k, t)| (t.used, *k)).collect();
            old.sort_unstable_by_key(|(used, _)| *used);
            for (_, k) in old {
                if self.bytes <= BUDGET_BYTES * 3 / 4 {
                    break;
                }
                if let Some(t) = self.tiles.remove(&k) {
                    self.bytes -= t.bytes;
                }
            }
        }
    }
}

// ---------------------------------------------------------------- Quartz (macOS)

/// Dibujo de páginas con Core Graphics (Quartz). Todo el `unsafe` del módulo
/// está aquí dentro, detrás de una interfaz segura y pequeña.
#[cfg(target_os = "macos")]
mod quartz {
    use objc2_core_foundation::{CFData, CFRetained, CGPoint, CGRect, CGSize};
    use objc2_core_graphics::{
        CGBitmapContextCreate, CGColorSpace, CGContext, CGDataProvider, CGImageAlphaInfo, CGInterpolationQuality, CGPDFBox, CGPDFDocument,
        CGPDFPage,
    };

    pub struct Renderer {
        doc: CFRetained<CGPDFDocument>,
    }

    impl Renderer {
        pub fn open(bytes: &[u8]) -> Result<Self, String> {
            // CFData copia los bytes, así que el documento no depende de `bytes`.
            let data = CFData::from_bytes(bytes);
            let provider = CGDataProvider::with_cf_data(Some(&data)).ok_or("no se pudo leer el PDF")?;
            let doc = CGPDFDocument::with_provider(Some(&provider)).ok_or("el archivo no es un PDF válido")?;
            if CGPDFDocument::is_encrypted(Some(&doc)) && !CGPDFDocument::is_unlocked(Some(&doc)) {
                // Muchos PDF "protegidos" solo limitan imprimir o copiar y se
                // abren con la contraseña vacía.
                let ok = unsafe { CGPDFDocument::unlock_with_password(Some(&doc), std::ptr::NonNull::from(c"").cast()) };
                if !ok {
                    return Err("el PDF está protegido con contraseña".into());
                }
            }
            Ok(Self { doc })
        }

        pub fn page_count(&self) -> usize {
            CGPDFDocument::number_of_pages(Some(&self.doc))
        }

        fn page(&self, index: usize) -> Option<CFRetained<CGPDFPage>> {
            // Quartz numera las páginas desde 1.
            CGPDFDocument::page(Some(&self.doc), index + 1)
        }

        /// Caja visible de la página (CropBox) y su giro en grados (0, 90, 180, 270).
        fn geometry(page: &CGPDFPage) -> (CGRect, i32) {
            let rect = CGPDFPage::box_rect(Some(page), CGPDFBox::CropBox);
            (rect, CGPDFPage::rotation_angle(Some(page)).rem_euclid(360))
        }

        /// Tamaño de la página tal como se ve, en puntos PDF.
        pub fn page_size_pt(&self, index: usize) -> Option<[f32; 2]> {
            let page = self.page(index)?;
            let (r, rot) = Self::geometry(&page);
            let (w, h) = (r.size.width as f32, r.size.height as f32);
            if !(w > 0.0 && h > 0.0) {
                return None;
            }
            Some(if rot == 90 || rot == 270 { [h, w] } else { [w, h] })
        }

        /// Dibuja el trozo (x, y, w, h) —en píxeles, con el origen arriba a la
        /// izquierda— de la página ampliada a `scale` píxeles por punto.
        /// Devuelve RGBA opaco, fila superior primero.
        pub fn render(&self, index: usize, scale: f64, x: u32, y: u32, w: u32, h: u32) -> Option<Vec<u8>> {
            if w == 0 || h == 0 {
                return None;
            }
            // Quartz deja objetos temporales "para soltar luego"; en un hilo
            // propio ese "luego" solo llega si hay un autorelease pool.
            objc2::rc::autoreleasepool(|_| self.render_in_pool(index, scale, x, y, w, h))
        }

        fn render_in_pool(&self, index: usize, scale: f64, x: u32, y: u32, w: u32, h: u32) -> Option<Vec<u8>> {
            let page = self.page(index)?;
            let (rect, rot) = Self::geometry(&page);
            let (dw, dh) = if rot == 90 || rot == 270 { (rect.size.height, rect.size.width) } else { (rect.size.width, rect.size.height) };
            let mut buf = vec![0u8; w as usize * h as usize * 4];
            let space = CGColorSpace::new_device_rgb()?;
            // SAFETY: `buf` mide exactamente w × h × 4 bytes y vive más que el
            // contexto (que se suelta al final de este bloque, antes de devolverlo).
            let ctx = unsafe {
                CGBitmapContextCreate(buf.as_mut_ptr().cast(), w as usize, h as usize, 8, w as usize * 4, Some(&space), CGImageAlphaInfo::PremultipliedLast.0)
            }?;
            let c = Some(&*ctx);
            // Papel blanco debajo (el PDF puede no pintar fondo).
            CGContext::set_rgb_fill_color(c, 1.0, 1.0, 1.0, 1.0);
            CGContext::fill_rect(c, CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: w as f64, height: h as f64 } });
            CGContext::set_interpolation_quality(c, CGInterpolationQuality::High);
            // Quartz tiene el eje Y hacia arriba y el origen abajo a la izquierda.
            // La página entera mediría (dw·scale) × (dh·scale) píxeles; se
            // desplaza para que el trozo pedido caiga dentro del lienzo.
            let full_h = dh * scale;
            CGContext::translate_ctm(c, -(x as f64), -(full_h - y as f64 - h as f64));
            CGContext::scale_ctm(c, scale, scale);
            // Esta matriz coloca la caja visible en (0,0)–(dw,dh) y aplica el
            // giro de la página. Como el rectángulo mide justo lo que la caja,
            // no cambia la escala (esa función nunca amplía, solo reduce).
            let fit = CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: dw, height: dh } };
            CGContext::concat_ctm(c, CGPDFPage::drawing_transform(Some(&page), CGPDFBox::CropBox, fit, 0, true));
            // Nada de lo que quede fuera de la caja visible debe pintarse.
            CGContext::clip_to_rect(c, rect);
            CGContext::draw_pdf_page(c, Some(&page));
            drop(ctx);
            Some(buf)
        }
    }
}

/// En otros sistemas (Linux…) no hay motor: la app compila, pero no abre PDF.
/// Tiene los mismos métodos que los motores de verdad para que el resto del
/// módulo no necesite ningún `#[cfg]`.
#[cfg(not(any(target_os = "macos", windows)))]
mod sin_motor {
    pub struct Renderer;
    impl Renderer {
        pub fn open(_: &[u8]) -> Result<Self, String> {
            Err("Abrir PDF aún no está disponible en este sistema".into())
        }
        pub fn page_count(&self) -> usize {
            0
        }
        pub fn page_size_pt(&self, _: usize) -> Option<[f32; 2]> {
            None
        }
        pub fn render(&self, _: usize, _: f64, _: u32, _: u32, _: u32, _: u32) -> Option<Vec<u8>> {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_round_up_and_never_stretch() {
        for &s in &[0.1f32, 0.5, 0.99, 1.0, 1.01, 1.5, 2.0, 2.9, 7.3, 24.0] {
            let k = level_for(s);
            assert!(level_scale(k) >= s * 0.999, "el nivel {k} no alcanza {s}");
            assert!(level_scale(k - 1) < s, "sobraba con el nivel {}", k - 1);
        }
        assert_eq!(level_for(1.0), 0);
        assert_eq!(level_for(2.0), 2);
    }

    #[test]
    fn grid_covers_the_page_exactly() {
        let size = vec2(793.7, 1122.5);
        let g = Grid::new(size, 4); // 4 px por unidad
        assert_eq!(g.px, [3175, 4490]);
        assert_eq!((g.cols(), g.rows()), (4, 5));
        // Las teselas del borde son más pequeñas y la suma da la página entera.
        let w: u32 = (0..g.cols()).map(|tx| g.tile_px(tx, 0).2).sum();
        let h: u32 = (0..g.rows()).map(|ty| g.tile_px(0, ty).3).sum();
        assert_eq!([w, h], g.px);
        // Solo se piden las teselas que tocan la zona visible.
        let r = g.range(Rect::from_min_max(pos2(300.0, 300.0), pos2(400.0, 600.0))).unwrap();
        assert_eq!(r, (1, 1, 1, 2));
        // Una zona que se sale de la página se recorta a la rejilla.
        assert_eq!(g.range(Rect::from_min_max(pos2(-50.0, -50.0), pos2(9999.0, 9999.0))), Some((0, 0, 3, 4)));
        assert_eq!(g.range(Rect::NOTHING), None);
    }

    /// Con Quartz de verdad: se abre un PDF generado por nuestro exportador y
    /// se comprueba tamaño y contenido de las páginas.
    #[cfg(target_os = "macos")]
    #[test]
    fn quartz_opens_and_renders_our_own_pdf() {
        use crate::model::{Item, Stroke, StrokePoint};
        let mut src = Doc { layout: Layout::A4 { pages: 2, landscape: false }, ..Default::default() };
        src.background = Background { pattern: Pattern::Plain, paper: Paper::White };
        // Una raya negra gruesa en horizontal, en la primera página.
        let points = (0..20).map(|i| StrokePoint { x: 100.0 + i as f32 * 20.0, y: 300.0, w: 40.0 }).collect();
        src.items.push(Item::Stroke(Stroke { points, color: [0, 0, 0, 255], highlighter: false, cache: Default::default(), parent: None }));
        let bytes = crate::pdf::render(&src).unwrap();

        let doc = import(bytes.clone()).unwrap();
        assert_eq!(doc.layout, Layout::Pdf { pages: 2 });
        let pages = doc.pages();
        assert_eq!(pages.len(), 2);
        assert!((pages[0].width() - crate::model::A4_W).abs() < 0.5 && (pages[0].height() - crate::model::A4_H).abs() < 0.5);

        // A 96 ppp un píxel es una unidad del mundo: la raya debe estar en (300, 300).
        let (w, h, rgba) = rasterize_page(&bytes, 0, 96.0).unwrap();
        assert_eq!((w, h), (794, 1123));
        let px = |x: u32, y: u32| {
            let i = ((y * w + x) * 4) as usize;
            [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
        };
        assert_eq!(px(300, 300), [0, 0, 0, 255], "la raya no está donde debe");
        assert_eq!(px(300, 600), [255, 255, 255, 255], "el papel no es blanco");

        // Una tesela suelta coincide con el mismo trozo de la página entera.
        let r = quartz::Renderer::open(&bytes).unwrap();
        let tile = r.render(0, 96.0 / 72.0, 256, 256, 128, 128).unwrap();
        let t = |x: u32, y: u32| tile[((y * 128 + x) * 4) as usize];
        assert_eq!(t(44, 44), 0); // (300, 300) de la página
        assert_eq!(t(44, 120), 255);

        assert!(import(b"esto no es un pdf".to_vec()).is_err());
    }

    /// Lo mismo con el motor de Windows. Las comprobaciones son más holgadas
    /// que las de Quartz (cada motor redondea y suaviza los bordes a su
    /// manera): basta con que el tamaño cuadre y la raya esté en su sitio.
    #[cfg(windows)]
    #[test]
    fn winrt_opens_and_renders_our_own_pdf() {
        use crate::model::{Item, Stroke, StrokePoint};
        let mut src = Doc { layout: Layout::A4 { pages: 2, landscape: false }, ..Default::default() };
        src.background = Background { pattern: Pattern::Plain, paper: Paper::White };
        let points = (0..20).map(|i| StrokePoint { x: 100.0 + i as f32 * 20.0, y: 300.0, w: 40.0 }).collect();
        src.items.push(Item::Stroke(Stroke { points, color: [0, 0, 0, 255], highlighter: false, cache: Default::default(), parent: None }));
        let bytes = crate::pdf::render(&src).unwrap();

        let doc = import(bytes.clone()).unwrap();
        assert_eq!(doc.layout, Layout::Pdf { pages: 2 });
        let pages = doc.pages();
        assert_eq!(pages.len(), 2);
        assert!((pages[0].width() - crate::model::A4_W).abs() < 1.5 && (pages[0].height() - crate::model::A4_H).abs() < 1.5, "{:?}", pages[0]);

        // A 96 ppp un píxel es una unidad del mundo: la raya (40 de gruesa)
        // pasa por (300, 300) y el papel de (300, 600) está en blanco.
        let (w, h, rgba) = rasterize_page(&bytes, 0, 96.0).unwrap();
        assert!((793..=795).contains(&w) && (1122..=1124).contains(&h), "{w} × {h}");
        assert_eq!(rgba.len(), (w * h * 4) as usize);
        let px = |x: u32, y: u32| {
            let i = ((y * w + x) * 4) as usize;
            [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
        };
        assert!(px(300, 300)[0] < 60 && px(300, 300)[3] == 255, "la raya no está donde debe: {:?}", px(300, 300));
        assert!(px(300, 600)[0] > 200, "el papel no es blanco: {:?}", px(300, 600));

        // Una tesela suelta coincide con el mismo trozo de la página entera.
        let r = winrt::Renderer::open(&bytes).unwrap();
        let tile = r.render(0, 96.0 / 72.0, 256, 256, 128, 128).unwrap();
        assert_eq!(tile.len(), 128 * 128 * 4);
        let t = |x: u32, y: u32| tile[((y * 128 + x) * 4) as usize];
        assert!(t(44, 44) < 60, "tesela: falta la raya ({})", t(44, 44)); // (300, 300) de la página
        assert!(t(44, 120) > 200, "tesela: el papel no es blanco ({})", t(44, 120));

        assert!(import(b"esto no es un pdf".to_vec()).is_err());
    }

    /// La maquinaria entera sin ventana: hilos, cola, caché y cambio de nivel.
    /// (egui funciona "en vacío": las texturas se registran aunque no haya GPU.)
    #[cfg(target_os = "macos")]
    #[test]
    fn view_renders_visible_tiles_in_background_and_follows_zoom() {
        let src = Doc { layout: Layout::A4 { pages: 2, landscape: false }, ..Default::default() };
        let doc = import(crate::pdf::render(&src).unwrap()).unwrap();
        let world = doc.pages()[0];
        let ctx = egui::Context::default();
        let mut view = PdfView::default();
        let window = Rect::from_min_size(pos2(0.0, 0.0), vec2(1200.0, 800.0));
        let mut t = 0.0;
        // Pinta frames (uno cada 10 ms) hasta que no falte nada por dibujar.
        let settle = |view: &mut PdfView, doc: &Doc, zoom: f32, t: &mut f64| {
            for _ in 0..500 {
                *t += 0.01;
                let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                    view.begin_frame(ui.ctx(), doc, zoom, *t);
                    let screen = Rect::from_min_size(window.min, world.size() * zoom);
                    view.paint_page(ui.painter(), 0, world, screen, window);
                    view.end_frame();
                });
                // Aquí no hay GPU que reciba las texturas: se descartan.
                out.textures_delta.clear();
                let busy = view.workers.as_ref().is_some_and(|w| {
                    let s = w.shared.0.lock().unwrap();
                    !s.queue.is_empty() || !s.in_flight.is_empty()
                });
                if !busy && !view.incomplete && view.level == Some(level_for(zoom)) && view.prev_level.is_none() {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("las teselas no terminan de llegar");
        };

        // Zoom 2: la página mide 1588 × 2245 px; en una ventana de 1200 × 800
        // (más el margen) se ven 2 × 2 teselas, además de la miniatura.
        settle(&mut view, &doc, 2.0, &mut t);
        assert_eq!(view.level, Some(2));
        let keys = |v: &PdfView, level: i32| {
            let mut k: Vec<_> = v.tiles.keys().filter(|k| k.level == level).map(|k| (k.tx, k.ty)).collect();
            k.sort();
            k
        };
        assert_eq!(keys(&view, BASE), [(0, 0)]);
        assert_eq!(keys(&view, 2), [(0, 0), (0, 1), (1, 0), (1, 1)]);
        // La tesela del borde derecho es más estrecha: 1588 − 1024 = 564 px.
        let edge = &view.tiles[&Key { page: 0, level: 2, tx: 1, ty: 0 }];
        assert_eq!(edge.tex.resolution(), [564, 1024]);
        assert_eq!(view.bytes, view.tiles.values().map(|t| t.bytes).sum::<usize>());

        // Al acercar el zoom se pasa a otro nivel con sus propias teselas.
        settle(&mut view, &doc, 4.0, &mut t);
        assert_eq!(view.level, Some(4));
        assert_eq!(keys(&view, 4), [(0, 0), (0, 1), (1, 0), (1, 1)]);

        // Con el zoom muy alejado basta la miniatura: no se pide nada más.
        let before = view.tiles.len();
        settle(&mut view, &doc, 0.25, &mut t);
        assert_eq!(view.tiles.len(), before);

        // Al cambiar a un documento sin PDF se suelta todo.
        ctx.run_ui(egui::RawInput::default(), |ui| view.begin_frame(ui.ctx(), &src, 1.0, t + 1.0)).textures_delta.clear();
        assert!(view.tiles.is_empty() && view.workers.is_none() && view.source.is_none());
    }
}
