//! Iconos importados (AWS, Azure, Microsoft 365…) dentro del panel «Figuras»
//! y sobre el lienzo.
//!
//! El trabajo de verdad (importar, catálogo, buscar, dibujar a píxeles o a
//! vectores) está en `iconpacks.rs`. Aquí solo hay interfaz:
//!
//! - `TexCache`: las texturas de los iconos ya subidas a la tarjeta gráfica.
//! - `PacksUi`: el catálogo en memoria, qué secciones están desplegadas y el
//!   trabajo en segundo plano (importar o quitar un paquete).
//! - Los trozos del panel: botón de importar, tarjeta de ayuda, una sección
//!   por paquete y los resultados de la búsqueda.
//!
//! Los iconos oficiales van a TODO COLOR y sin deformar: no se tiñen con el
//! color del usuario (sus condiciones de uso no lo permiten).

use super::nodes_ui::{Entry, paint_paths};
use super::*;
use crate::iconpacks::{self, PackIcon};
use crate::nodes;
use std::cell::RefCell;
use std::collections::HashSet;
use std::ops::Range;
use std::path::Path;
use std::sync::mpsc;

/// Texturas nuevas que se preparan, como mucho, en un fotograma. Dibujar un
/// SVG es rápido, pero abrir un grupo con 80 iconos de golpe no debe dejar la
/// pizarra congelada: el resto se pinta como «?» y llega en los siguientes.
const NEW_PER_FRAME: u32 = 4;
/// Tope de texturas vivas. Al pasarlo se tiran las que llevan más sin usarse.
const MAX_TEXTURES: usize = 200;
/// Fotogramas sin usarse tras los que una textura se suelta.
const STALE_FRAMES: u64 = 900;
/// Resultados de iconos importados que enseña la búsqueda.
pub(super) const SEARCH_LIMIT: usize = 60;
/// Hasta este tamaño, un paquete nace con sus grupos desplegados.
const SMALL_PACK: usize = 48;

/// Una textura con el tamaño al que se dibujó y cuándo se usó por última vez.
struct Tex {
    bucket: u32,
    handle: TextureHandle,
    used: u64,
}

/// Texturas de iconos importados, por icono y por tamaño.
///
/// El tamaño se pide en píxeles reales (lado en pantalla × píxeles por punto)
/// y `iconpacks::bucket_px` lo redondea a unos pocos escalones: al hacer zoom
/// el icono se vuelve a dibujar más grande y sigue nítido, pero sin crear una
/// textura distinta por cada nivel de zoom.
#[derive(Default)]
pub(super) struct TexCache {
    map: HashMap<String, Vec<Tex>>,
    /// Iconos que no existen o no se pueden leer: no se reintenta cada fotograma.
    missing: HashSet<String>,
    frame: u64,
    /// Texturas creadas en este fotograma.
    made: u32,
    count: usize,
}

impl TexCache {
    /// Una vez por fotograma: pone a cero el cupo y hace limpieza.
    pub(super) fn begin_frame(&mut self) {
        self.frame += 1;
        self.made = 0;
        let frame = self.frame;
        // Fuera las que llevan mucho sin pintarse…
        self.retain(|t| frame - t.used <= STALE_FRAMES);
        // …y, si aun así sobran, las más antiguas.
        if self.count > MAX_TEXTURES {
            let mut ages: Vec<u64> = self.map.values().flatten().map(|t| t.used).collect();
            ages.sort_unstable();
            let limit = ages[self.count - MAX_TEXTURES];
            self.retain(|t| t.used >= limit);
        }
    }

    fn retain(&mut self, keep: impl Fn(&Tex) -> bool) {
        self.map.retain(|_, v| {
            v.retain(|t| keep(t));
            !v.is_empty()
        });
        self.count = self.map.values().map(Vec::len).sum();
    }

    /// Olvida todo (tras importar o quitar un paquete: los ficheros han cambiado).
    pub(super) fn clear(&mut self) {
        self.map.clear();
        self.missing.clear();
        self.count = 0;
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.count
    }

    /// Textura del icono `id` para pintarlo con `px` píxeles de lado.
    ///
    /// `load` es quien lo dibuja a píxeles (`iconpacks::raster`; los tests
    /// pasan el suyo). Devuelve `None` si el icono no existe o si ya se ha
    /// gastado el cupo de este fotograma y no hay ninguna versión anterior
    /// (aunque sea de otro tamaño) que sirva mientras tanto.
    pub(super) fn get(&mut self, ctx: &egui::Context, id: &str, px: f32, load: impl FnOnce(&str, u32) -> Option<Arc<egui::ColorImage>>) -> Option<TextureHandle> {
        let bucket = iconpacks::bucket_px(px.ceil().clamp(1.0, 4096.0) as u32);
        let frame = self.frame;
        if let Some(list) = self.map.get_mut(id) {
            if let Some(t) = list.iter_mut().find(|t| t.bucket == bucket) {
                t.used = frame;
                return Some(t.handle.clone());
            }
        }
        if self.missing.contains(id) {
            return None;
        }
        if self.made >= NEW_PER_FRAME {
            // Sin cupo: se pide otro fotograma y, de momento, vale la versión
            // de tamaño más parecido que ya exista (se verá algo borrosa).
            ctx.request_repaint();
            let list = self.map.get_mut(id)?;
            let t = list.iter_mut().min_by_key(|t| t.bucket.abs_diff(bucket))?;
            t.used = frame;
            return Some(t.handle.clone());
        }
        let Some(img) = load(id, bucket) else {
            self.missing.insert(id.to_owned());
            return None;
        };
        self.made += 1;
        let handle = ctx.load_texture(format!("pack-{id}-{bucket}"), egui::ImageData::Color(img), egui::TextureOptions::LINEAR);
        self.map.entry(id.to_owned()).or_default().push(Tex { bucket, handle: handle.clone(), used: frame });
        self.count += 1;
        Some(handle)
    }
}

/// Pinta un icono importado en el cuadrado `sq` (pantalla): su textura,
/// centrada y sin deformar ni teñir; o, si no hay (`None`), el recuadro «?».
pub(super) fn paint_pack_art(painter: &egui::Painter, tex: Option<&TextureHandle>, sq: Rect) {
    match tex {
        Some(t) => {
            let size = t.resolution_vec2();
            let k = (sq.width() / size.x.max(1.0)).min(sq.height() / size.y.max(1.0));
            let r = Rect::from_center_size(sq.center(), size * k);
            let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            painter.image(t.id(), r, uv, Color32::WHITE);
        }
        None => paint_paths(painter, &nodes::pack_placeholder_paths(sq), |p| p, 1.0),
    }
}

/// Un paquete del catálogo con sus grupos: cada grupo es un tramo seguido
/// del catálogo (que viene ordenado por paquete, grupo y nombre).
#[derive(Debug, PartialEq)]
pub(super) struct PackSection {
    pub(super) pack: String,
    pub(super) count: usize,
    pub(super) groups: Vec<(String, Range<usize>)>,
}

pub(super) fn sections(catalog: &[PackIcon]) -> Vec<PackSection> {
    let mut out: Vec<PackSection> = Vec::new();
    for (i, icon) in catalog.iter().enumerate() {
        if out.last().is_none_or(|s| s.pack != icon.pack) {
            out.push(PackSection { pack: icon.pack.clone(), count: 0, groups: Vec::new() });
        }
        let Some(sec) = out.last_mut() else { continue };
        sec.count += 1;
        match sec.groups.last_mut() {
            Some((g, range)) if *g == icon.group => range.end = i + 1,
            _ => sec.groups.push((icon.group.clone(), i..i + 1)),
        }
    }
    out
}

/// «1 icono», «812 iconos».
fn icons_word(n: usize) -> String {
    if n == 1 { "1 icono".to_owned() } else { format!("{n} iconos") }
}

/// Importa `src` (un `.zip` o una carpeta) en la carpeta de paquetes `root`
/// y devuelve la línea que se enseña en el panel («AWS: 812 iconos»).
///
/// Usa un `IconPacks` propio y no el global del módulo: el global tiene un
/// candado, y mientras durase la copia la pizarra no podría pintar ningún
/// icono (se quedaría esperando).
pub(super) fn import_into(root: &Path, src: &Path) -> Result<String, String> {
    let rep = iconpacks::IconPacks::new(root.to_path_buf()).import(src, None)?;
    let mut msg = format!("{}: {}", rep.pack, icons_word(rep.svg + rep.png));
    if rep.replaced {
        msg.push_str(" (sustituye al anterior)");
    }
    Ok(msg)
}

/// Estado de los iconos importados que vive en `Pizarra`.
#[derive(Default)]
pub(super) struct PacksUi {
    /// Texturas. Va en un `RefCell` porque el lienzo se pinta con `&self`
    /// (`paint_node`) y aun así tiene que poder crear la textura que falte.
    pub(super) tex: RefCell<TexCache>,
    /// Copia del catálogo (`None`: aún no se ha leído el disco).
    catalog: Option<Arc<Vec<PackIcon>>>,
    sections: Vec<PackSection>,
    /// Secciones a las que se les ha dado la vuelta respecto a como nacen
    /// (clave: `"paquete"` o `"paquete/grupo"`).
    flipped: HashSet<String>,
    /// Trabajo en segundo plano: (qué se está haciendo, por dónde llega el resultado).
    job: Option<(&'static str, mpsc::Receiver<Result<String, String>>)>,
    /// Última línea de resultado y si fue bien.
    result: Option<(String, bool)>,
    /// Se han desplegado las dos opciones de importar (.zip o carpeta).
    import_menu: bool,
    /// Paquete que se ha pedido quitar, a falta de confirmar.
    confirm_remove: Option<String>,
}

impl PacksUi {
    /// El catálogo; la primera vez lee la carpeta de iconos.
    pub(super) fn catalog(&mut self) -> Arc<Vec<PackIcon>> {
        if let Some(c) = &self.catalog {
            return c.clone();
        }
        let c = iconpacks::scan();
        self.sections = sections(&c);
        self.catalog = Some(c.clone());
        c
    }

    /// Lanza `work` en otro hilo. Al acabar se relee el catálogo global y se
    /// despierta a la interfaz para que recoja el resultado.
    fn spawn(&mut self, label: &'static str, ctx: &egui::Context, work: impl FnOnce() -> Result<String, String> + Send + 'static) {
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let res = work();
            iconpacks::reload();
            let _ = tx.send(res);
            ctx.request_repaint();
        });
        self.job = Some((label, rx));
        self.result = None;
    }

    fn open(&self, key: &str, default_open: bool) -> bool {
        default_open ^ self.flipped.contains(key)
    }

    fn toggle(&mut self, key: &str) {
        if !self.flipped.remove(key) {
            self.flipped.insert(key.to_owned());
        }
    }
}

/// Cabecera plegable: triangulito, título y, a la derecha, cuántos hay.
fn fold_header(ui: &mut egui::Ui, g: Glass, open: bool, title: &str, count: usize, main: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), if main { 26.0 } else { 22.0 }), Sense::click());
    let p = ui.painter().with_clip_rect(rect);
    if resp.hovered() {
        p.rect_filled(rect, 6.0, g.dim().linear_multiply(0.14));
    }
    let color = if main { g.fg() } else { g.dim() };
    // El triangulito se dibuja a mano: no todas las fuentes traen ▸ y ▾.
    let c = pos2(rect.min.x + if main { 8.0 } else { 16.0 }, rect.center().y);
    let tri = if open {
        vec![c + vec2(-4.0, -2.5), c + vec2(4.0, -2.5), c + vec2(0.0, 3.5)]
    } else {
        vec![c + vec2(-2.5, -4.0), c + vec2(3.5, 0.0), c + vec2(-2.5, 4.0)]
    };
    p.add(egui::Shape::convex_polygon(tri, color, EStroke::NONE));
    let font = FontId::proportional(if main { 12.5 } else { 11.5 });
    p.text(pos2(c.x + 10.0, rect.center().y), Align2::LEFT_CENTER, title, font, color);
    // El número va sobre un parche del color del panel, por si el título es largo.
    let n = p.layout_no_wrap(count.to_string(), FontId::proportional(10.5), g.dim());
    let at = pos2(rect.max.x - n.size().x - 4.0, rect.center().y - n.size().y / 2.0);
    p.galley(at, n, g.dim());
    resp
}

/// Casilla de un icono importado: su miniatura a color y el nombre debajo.
fn pack_tile(ui: &mut egui::Ui, icon: &PackIcon, g: Glass, tex: &mut TexCache) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(77.0, 80.0), Sense::click_and_drag());
    // Lo que queda fuera de la vista (al desplazar la lista) ni pide textura.
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let p = ui.painter().with_clip_rect(rect);
    if resp.hovered() || resp.dragged() {
        p.rect_filled(rect, 10.0, ACCENT.linear_multiply(0.16));
    }
    let thumb = Rect::from_center_size(rect.center() - vec2(0.0, 12.0), Vec2::splat(40.0));
    let t = tex.get(ui.ctx(), &icon.id, 40.0 * ui.ctx().pixels_per_point(), iconpacks::raster);
    paint_pack_art(&p, t.as_ref(), thumb);
    let mut job = egui::text::LayoutJob::simple(icon.name.clone(), FontId::proportional(10.5), g.fg(), rect.width() - 4.0);
    job.halign = egui::Align::Center;
    job.wrap.max_rows = 2;
    let galley = p.layout_job(job);
    p.galley(pos2(rect.center().x, rect.max.y - 27.0), galley, g.fg());
    resp.on_hover_text(format!("{}\n{} · {}  ·  clic o arrastrar al lienzo", icon.name, icon.pack, icon.group))
}

/// Lo que ha pasado en la lista de iconos importados en este fotograma.
#[derive(Default)]
pub(super) struct PackPick {
    /// Se ha pintado al menos una casilla o sección.
    pub(super) found: bool,
    pub(super) clicked: Option<Entry>,
    pub(super) drag: Option<Entry>,
}

impl Pizarra {
    /// Una vez por fotograma: limpieza de texturas y recoger el resultado
    /// del trabajo en segundo plano, si ha terminado.
    pub(super) fn packs_tick(&mut self) {
        self.packs.tex.borrow_mut().begin_frame();
        let Some((_, rx)) = &self.packs.job else { return };
        let res = match rx.try_recv() {
            Ok(res) => res,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err("el trabajo se ha interrumpido".to_owned()),
        };
        self.packs.job = None;
        self.packs.result = Some(match res {
            Ok(msg) => (msg, true),
            Err(e) => (format!("No se pudo: {e}"), false),
        });
        // Los ficheros han cambiado: catálogo y texturas, de nuevo.
        self.packs.catalog = None;
        self.packs.tex.borrow_mut().clear();
    }

    /// Textura del icono importado `id` para pintarlo con `side` puntos de
    /// lado en pantalla (o `None`: toca el recuadro «?»).
    pub(super) fn pack_texture(&self, ctx: &egui::Context, id: Option<&str>, side: f32) -> Option<TextureHandle> {
        self.packs.tex.borrow_mut().get(ctx, id?, side * ctx.pixels_per_point(), iconpacks::raster)
    }

    /// Cabecera del panel dedicada a los paquetes: el botón de importar, el
    /// aviso de «Importando…», el resultado y la confirmación de quitar.
    pub(super) fn packs_header(&mut self, ui: &mut egui::Ui, g: Glass) {
        let ctx = ui.ctx().clone();
        if let Some((label, _)) = &self.packs.job {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(egui::RichText::new(*label).size(12.0).color(g.fg()));
            });
            // Que el circulito gire aunque no se mueva el puntero.
            ctx.request_repaint_after(std::time::Duration::from_millis(60));
            return;
        }
        if g.text_button(ui, "Importar iconos (AWS, Azure…)…")
            .on_hover_text("Añade los iconos oficiales que hayas descargado: el .zip tal cual o una carpeta")
            .clicked()
        {
            self.packs.import_menu = !self.packs.import_menu;
        }
        if self.packs.import_menu {
            let mut picked: Option<PathBuf> = None;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if g.text_button(ui, "Un .zip…").on_hover_text("El paquete tal como se descarga, sin descomprimir").clicked() {
                    picked = rfd::FileDialog::new().add_filter("Paquete de iconos (.zip)", &["zip"]).pick_file();
                    self.packs.import_menu = false;
                }
                if g.text_button(ui, "Una carpeta…").on_hover_text("Una carpeta con iconos .svg o .png (ya descomprimida)").clicked() {
                    picked = rfd::FileDialog::new().pick_folder();
                    self.packs.import_menu = false;
                }
            });
            if let Some(path) = picked {
                self.packs.spawn("Importando…", &ctx, move || import_into(&iconpacks::icons_dir(), &path));
            }
        }
        if let Some((msg, ok)) = &self.packs.result {
            let color = if *ok { g.dim() } else { Color32::from_rgb(255, 69, 58) };
            ui.label(egui::RichText::new(msg).size(11.0).color(color));
        }
        if let Some(pack) = self.packs.confirm_remove.clone() {
            ui.add_space(2.0);
            ui.label(
                egui::RichText::new(format!("¿Quitar el paquete «{pack}»? Se borra su copia de la carpeta Iconos; las figuras que lo usen se verán como «?» hasta que se vuelva a importar."))
                    .size(11.0)
                    .color(g.fg()),
            );
            ui.horizontal(|ui| {
                if g.text_button(ui, "Quitar").clicked() {
                    self.packs.confirm_remove = None;
                    self.packs.spawn("Quitando…", &ctx, move || {
                        iconpacks::IconPacks::new(iconpacks::icons_dir()).remove_pack(&pack)?;
                        Ok(format!("Paquete «{pack}» quitado"))
                    });
                }
                if g.text_button(ui, "Cancelar").clicked() {
                    self.packs.confirm_remove = None;
                }
            });
        }
    }

    /// La parte de la lista del panel que son iconos importados.
    ///
    /// Sin búsqueda (`query` vacía): una sección plegable por paquete y,
    /// dentro, una por grupo; o la tarjeta de ayuda si no hay ninguno. Con
    /// búsqueda: los mejores resultados de todos los paquetes juntos.
    pub(super) fn packs_list(&mut self, ui: &mut egui::Ui, g: Glass, query: &str) -> PackPick {
        let mut pick = PackPick::default();
        let catalog = self.packs.catalog();
        // Filas de tres casillas, como las figuras propias.
        fn grid(ui: &mut egui::Ui, g: Glass, pick: &mut PackPick, tex: &mut TexCache, icons: &[&PackIcon]) {
            let entry = |icon: &PackIcon| Entry::Pack { id: icon.id.clone(), name: icon.name.clone() };
            for row in icons.chunks(3) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    for &icon in row {
                        let resp = pack_tile(ui, icon, g, tex);
                        if resp.clicked() {
                            pick.clicked = Some(entry(icon));
                        }
                        if resp.drag_started() {
                            pick.drag = Some(entry(icon));
                        }
                    }
                });
            }
        }

        if !query.is_empty() {
            let hits = iconpacks::search_in(&catalog, query, SEARCH_LIMIT);
            if hits.is_empty() {
                return pick;
            }
            pick.found = true;
            ui.add_space(6.0);
            ui.label(egui::RichText::new("Iconos importados").size(11.5).strong().color(g.dim()));
            ui.add_space(2.0);
            let icons: Vec<&PackIcon> = hits.iter().map(|&i| &catalog[i]).collect();
            grid(ui, g, &mut pick, &mut self.packs.tex.borrow_mut(), &icons);
            if hits.len() == SEARCH_LIMIT {
                ui.label(egui::RichText::new(format!("Se enseñan los {SEARCH_LIMIT} mejores: afina la búsqueda para ver otros.")).size(10.5).color(g.dim()));
            }
            return pick;
        }

        if catalog.is_empty() {
            ui.add_space(10.0);
            egui::Frame::new().fill(g.dim().linear_multiply(0.12)).corner_radius(10).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
                ui.label(egui::RichText::new("Iconos oficiales de AWS y Azure").size(12.0).strong().color(g.fg()));
                ui.add_space(2.0);
                ui.label(
                    egui::RichText::new(
                        "No vienen incluidos: su licencia no deja repartirlos. Se descargan gratis de sus páginas oficiales:\n\
                         • AWS: «AWS Architecture Icons» (aws.amazon.com/architecture/icons), el «Icon package».\n\
                         • Azure: «Azure icons» en Microsoft Learn (learn.microsoft.com/azure/architecture/icons). En Learn están también los de Microsoft 365.\n\
                         Después pulsa «Importar iconos…» arriba y elige el .zip tal cual. Aparecerán aquí y en el buscador (eks, s3, key vault, sharepoint…).",
                    )
                    .size(10.5)
                    .color(g.dim()),
                );
            });
            return pick;
        }

        pick.found = true;
        for s in 0..self.packs.sections.len() {
            let (pack, count, n_groups) = {
                let sec = &self.packs.sections[s];
                (sec.pack.clone(), sec.count, sec.groups.len())
            };
            ui.add_space(6.0);
            let open = self.packs.open(&pack, true);
            let head = fold_header(ui, g, open, &pack, count, true).on_hover_text("Clic: plegar o desplegar  ·  clic derecho: quitar el paquete");
            if head.clicked() {
                self.packs.toggle(&pack);
            }
            head.context_menu(|ui| {
                if ui.button("Quitar paquete…").clicked() {
                    self.packs.confirm_remove = Some(pack.clone());
                    ui.close();
                }
            });
            if !open {
                continue;
            }
            for k in 0..n_groups {
                let (group, range) = self.packs.sections[s].groups[k].clone();
                let key = format!("{pack}/{group}");
                // Un paquete grande (AWS trae cientos) nace con los grupos
                // plegados: se abre solo el que interesa.
                let open = self.packs.open(&key, count <= SMALL_PACK);
                if fold_header(ui, g, open, &group, range.len(), false).clicked() {
                    self.packs.toggle(&key);
                }
                if open {
                    let icons: Vec<&PackIcon> = catalog[range].iter().collect();
                    grid(ui, g, &mut pick, &mut self.packs.tex.borrow_mut(), &icons);
                }
            }
        }
        pick
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(px: u32) -> Option<Arc<egui::ColorImage>> {
        Some(Arc::new(egui::ColorImage::filled([px as usize, px as usize], Color32::RED)))
    }

    fn icon(pack: &str, group: &str, name: &str) -> PackIcon {
        PackIcon { id: format!("{pack}/{group}/{name}.svg"), pack: pack.into(), group: group.into(), name: name.into(), keywords: vec![name.to_lowercase()], path: PathBuf::new() }
    }

    #[test]
    fn textures_are_cached_by_bucket_and_rationed_per_frame() {
        let ctx = egui::Context::default();
        let mut cache = TexCache::default();
        cache.begin_frame();
        let calls = std::cell::Cell::new(0);
        let load = |_: &str, px: u32| {
            calls.set(calls.get() + 1);
            image(px)
        };
        // 60 y 64 píxeles caen en el mismo escalón: una sola textura.
        let a = cache.get(&ctx, "p/a.svg", 60.0, load).unwrap();
        let b = cache.get(&ctx, "p/a.svg", 64.0, load).unwrap();
        assert_eq!((a.id(), calls.get(), cache.len()), (b.id(), 1, 1));
        assert_eq!(a.resolution(), [64, 64]);
        // Con más zoom, otra más grande (nítida).
        let big = cache.get(&ctx, "p/a.svg", 300.0, load).unwrap();
        assert_eq!((big.resolution(), cache.len()), ([384, 384], 2));
        // Cupo por fotograma: del quinto icono nuevo en adelante, nada…
        for k in 0..10 {
            cache.get(&ctx, &format!("p/n{k}.svg"), 64.0, load);
        }
        assert_eq!(calls.get(), NEW_PER_FRAME as usize);
        // …salvo que haya otra versión del mismo icono: sirve de apaño.
        let fallback = cache.get(&ctx, "p/a.svg", 1000.0, load).unwrap();
        assert_eq!(fallback.id(), big.id(), "la de tamaño más parecido");
        // En el fotograma siguiente llegan las que faltaban.
        cache.begin_frame();
        assert!(cache.get(&ctx, "p/n9.svg", 64.0, load).is_some());
    }

    #[test]
    fn a_missing_icon_is_asked_for_only_once_and_never_panics() {
        let ctx = egui::Context::default();
        let mut cache = TexCache::default();
        let calls = std::cell::Cell::new(0);
        for _ in 0..5 {
            cache.begin_frame();
            let t = cache.get(&ctx, "AWS/borrado.svg", 72.0, |_, _| {
                calls.set(calls.get() + 1);
                None
            });
            assert!(t.is_none());
        }
        assert_eq!(calls.get(), 1);
        // Tras importar de nuevo se vuelve a intentar.
        cache.clear();
        assert!(cache.get(&ctx, "AWS/borrado.svg", 72.0, |_, px| image(px)).is_some());
        // Tamaños absurdos (zoom enorme, cero, NaN) tampoco rompen nada.
        for px in [0.0, -5.0, 1e9, f32::NAN] {
            cache.begin_frame();
            assert!(cache.get(&ctx, "AWS/borrado.svg", px, |_, px| image(px)).is_some());
        }
    }

    #[test]
    fn unused_textures_are_evicted() {
        let ctx = egui::Context::default();
        let mut cache = TexCache::default();
        // Muchos iconos distintos a lo largo de muchos fotogramas: el total
        // no pasa del tope.
        for k in 0..(MAX_TEXTURES + 50) {
            cache.begin_frame();
            cache.get(&ctx, &format!("p/{k}.svg"), 24.0, |_, px| image(px));
        }
        cache.begin_frame();
        assert!(cache.len() <= MAX_TEXTURES, "{}", cache.len());
        // Y lo que deja de pintarse acaba soltándose.
        for _ in 0..=STALE_FRAMES {
            cache.begin_frame();
        }
        assert_eq!(cache.len(), 0);
    }

    #[test]
    fn placeholder_and_texture_paint_headless() {
        let ctx = egui::Context::default();
        let mut cache = TexCache::default();
        cache.begin_frame();
        let mut out = ctx.run_ui(Default::default(), |ui| {
            let sq = Rect::from_min_size(pos2(10.0, 10.0), Vec2::splat(72.0));
            // Falta el fichero: recuadro «?».
            let none = cache.get(ui.ctx(), "AWS/no-existe.svg", 72.0, |_, _| None);
            paint_pack_art(ui.painter(), none.as_ref(), sq);
            // Existe (y no es cuadrado): se pinta sin deformar.
            let wide = cache.get(ui.ctx(), "AWS/ancho.svg", 72.0, |_, _| Some(Arc::new(egui::ColorImage::filled([96, 48], Color32::BLUE))));
            paint_pack_art(ui.painter(), wide.as_ref(), sq.translate(vec2(100.0, 0.0)));
            // Y las cabeceras plegables de paquete y de grupo.
            for (open, main) in [(true, true), (false, false)] {
                fold_header(ui, Glass { dark: false }, open, "AWS", 812, main);
            }
        });
        out.textures_delta.clear();
        assert!(!ctx.tessellate(out.shapes, out.pixels_per_point).is_empty());
    }

    #[test]
    fn catalog_is_split_into_packs_and_groups() {
        let cat = vec![
            icon("AWS", "Containers", "EKS"),
            icon("AWS", "Containers", "ECS"),
            icon("AWS", "Storage", "S3"),
            icon("Azure", "Storage", "Blob"),
        ];
        let secs = sections(&cat);
        assert_eq!(secs.len(), 2);
        assert_eq!((secs[0].pack.as_str(), secs[0].count), ("AWS", 3));
        assert_eq!(secs[0].groups, vec![("Containers".to_owned(), 0..2), ("Storage".to_owned(), 2..3)]);
        // Mismo nombre de grupo en otro paquete: es otro grupo.
        assert_eq!(secs[1].groups, vec![("Storage".to_owned(), 3..4)]);
        assert!(sections(&[]).is_empty());
    }

    #[test]
    fn importing_reports_the_pack_and_how_many_icons() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("mis-iconos");
        std::fs::create_dir_all(src.join("red")).unwrap();
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8" fill="#f90"/></svg>"##;
        std::fs::write(src.join("red/uno.svg"), svg).unwrap();
        std::fs::write(src.join("red/dos.svg"), svg).unwrap();
        let root = tmp.path().join("Iconos");
        assert_eq!(import_into(&root, &src).unwrap(), "mis-iconos: 2 iconos");
        assert_eq!(import_into(&root, &src).unwrap(), "mis-iconos: 2 iconos (sustituye al anterior)");
        assert!(import_into(&root, &tmp.path().join("no-existe.zip")).is_err());
        assert_eq!(icons_word(1), "1 icono");
    }
}
