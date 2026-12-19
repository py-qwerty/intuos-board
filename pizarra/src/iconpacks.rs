//! Paquetes de iconos importados por el usuario (AWS, Azure, Microsoft 365…).
//!
//! Los iconos oficiales de AWS y Microsoft se pueden usar en diagramas de
//! arquitectura, pero NO redistribuir, así que no van dentro del repositorio:
//! cada persona descarga el paquete oficial y lo importa (ver
//! `docs/iconos-aws-azure.md`). Este módulo hace cuatro cosas:
//!
//! 1. **Importar** (`import_path`): recibe un `.zip` o una carpeta, busca todos
//!    los `.svg` (y los `.png` que no tengan un `.svg` equivalente) y los copia
//!    a `~/Documents/Pizarra/Iconos/<paquete>/…`. Reimportar sustituye el paquete.
//! 2. **Catálogo** (`scan`, `search`): recorre esa carpeta y deduce de cada
//!    fichero un nombre legible, un grupo y unas palabras clave (con alias como
//!    «eks» o «vnet»). Si un icono viene en varios tamaños se queda el mayor.
//! 3. **Pantalla** (`raster`): dibuja el SVG a píxeles con `resvg`, con una
//!    caché LRU por (icono, tamaño) para pedir una textura nítida según el zoom.
//! 4. **PDF** (`vector`, `pdf_ops`): convierte el SVG en una lista de trazados
//!    con color y la escribe como operadores de PDF, para que el icono siga
//!    siendo vectorial al exportar.
//!
//! El estado (catálogo y cachés) vive en un `IconPacks`. Las funciones libres
//! del módulo usan uno global apuntando a la carpeta del usuario; los tests
//! crean el suyo sobre una carpeta temporal.

use eframe::egui;
use resvg::{tiny_skia, usvg};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

// ───────────────────────────── Tipos públicos ─────────────────────────────

/// Un icono del catálogo.
#[derive(Clone, Debug, PartialEq)]
pub struct PackIcon {
    /// Identificador estable: `"<paquete>/<ruta relativa>"` (siempre con `/`).
    /// Es lo que debe guardar un nodo del documento.
    pub id: String,
    /// Paquete al que pertenece («AWS», «Azure»…): la carpeta dentro de `Iconos`.
    pub pack: String,
    /// Grupo deducido de las carpetas («Containers», «Identity»…).
    pub group: String,
    /// Nombre legible («Amazon Elastic Kubernetes Service»).
    pub name: String,
    /// Palabras para buscar, en minúsculas: las del nombre, el grupo y alias
    /// conocidos («eks», «vnet», «azure ad»…).
    pub keywords: Vec<String>,
    /// Fichero en disco.
    pub path: PathBuf,
}

/// Resultado de una importación.
#[derive(Clone, Debug)]
pub struct ImportReport {
    /// Nombre del paquete creado (carpeta dentro de `Iconos`).
    pub pack: String,
    /// Carpeta donde han quedado los iconos.
    #[allow(dead_code)] // Informativo: la interfaz solo enseña el total.
    pub dest: PathBuf,
    /// Ficheros SVG copiados.
    pub svg: usize,
    /// Ficheros PNG copiados (solo los que no tienen un SVG equivalente).
    pub png: usize,
    /// Iconos descartados: PNG duplicados de un SVG, ficheros enormes o ilegibles.
    #[allow(dead_code)] // Informativo: la interfaz solo enseña el total.
    pub skipped: usize,
    /// `true` si ya existía un paquete con ese nombre y se ha sustituido.
    pub replaced: bool,
}

/// Un tramo de un trazado, con las coordenadas ya transformadas.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PathCmd {
    MoveTo([f32; 2]),
    LineTo([f32; 2]),
    /// Curva de Bézier cúbica: dos puntos de control y el punto final.
    CubicTo([f32; 2], [f32; 2], [f32; 2]),
    Close,
}

/// Una forma del icono: un trazado con su relleno y/o su línea.
#[derive(Clone, Debug, PartialEq)]
pub struct VShape {
    pub path: Vec<PathCmd>,
    /// Color de relleno RGBA (alfa sin premultiplicar).
    pub fill: Option<[u8; 4]>,
    /// Color y grosor de la línea, en unidades del `view_box`.
    pub stroke: Option<([u8; 4], f32)>,
    /// Regla de relleno par-impar (si no, la de «número de vueltas»).
    pub even_odd: bool,
}

/// Un icono en vectores, listo para escribirlo en un PDF.
///
/// Aproximaciones (el PDF que escribe Pizarra es deliberadamente sencillo):
/// - Los **degradados** se sustituyen por su color medio. Los iconos de Azure
///   los usan mucho; el resultado es un color plano muy parecido.
/// - Los recortes (`clip-path`), máscaras, filtros, patrones, imágenes
///   incrustadas y texto se ignoran.
/// - La opacidad de un grupo se reparte entre sus hijos (solo se nota si se
///   solapan). Las líneas discontinuas salen continuas.
///
/// Cuando se ha aplicado alguna, `approximate` vale `true`: quien exporta puede
/// preferir entonces incrustar el icono como imagen (`raster`).
#[derive(Clone, Debug, PartialEq)]
pub struct VectorIcon {
    /// `[x, y, ancho, alto]` del lienzo del icono. Las formas están en estas unidades.
    pub view_box: [f32; 4],
    /// De abajo arriba, en el orden en que se pintan.
    pub shapes: Vec<VShape>,
    pub approximate: bool,
}

// ─────────────────────────── API global del módulo ───────────────────────────

/// Carpeta donde se guardan los paquetes: `~/Documents/Pizarra/Iconos`.
pub fn icons_dir() -> PathBuf {
    dirs::document_dir().unwrap_or_else(|| PathBuf::from(".")).join("Pizarra").join("Iconos")
}

fn global() -> MutexGuard<'static, IconPacks> {
    static G: OnceLock<Mutex<IconPacks>> = OnceLock::new();
    G.get_or_init(|| Mutex::new(IconPacks::new(icons_dir())))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// Importa un `.zip` o una carpeta de iconos. El nombre del paquete sale del
/// nombre del fichero (ver `pack_name`).
#[allow(dead_code)] // La interfaz no lo usa (todavía).
pub fn import_path(path: &Path) -> Result<ImportReport, String> {
    global().import(path, None)
}

/// Igual que `import_path`, pero eligiendo el nombre del paquete.
#[allow(dead_code)] // La interfaz no lo usa (todavía).
pub fn import_path_as(path: &Path, pack: &str) -> Result<ImportReport, String> {
    global().import(path, Some(pack))
}

/// Catálogo completo, ordenado por paquete, grupo y nombre. La primera llamada
/// lee el disco; las siguientes devuelven la copia en memoria (un `Arc`, así
/// que clonarlo no cuesta nada). Para releer, `reload`.
pub fn scan() -> Arc<Vec<PackIcon>> {
    global().scan()
}

/// Vuelve a leer la carpeta (por si se han añadido ficheros a mano) y vacía las cachés.
pub fn reload() -> Arc<Vec<PackIcon>> {
    let mut g = global();
    g.invalidate();
    g.scan()
}

/// Nombres de los paquetes instalados.
#[allow(dead_code)] // La interfaz no lo usa (todavía).
pub fn packs() -> Vec<String> {
    global().packs()
}

/// Borra un paquete importado (solo la copia de `Iconos`, no la descarga original).
#[allow(dead_code)] // La interfaz no lo usa (todavía).
pub fn remove_pack(pack: &str) -> Result<(), String> {
    global().remove_pack(pack)
}

/// Busca iconos: todas las palabras de `query` tienen que aparecer. Los mejores
/// primero; como mucho `limit` resultados. Con la consulta vacía devuelve los
/// primeros del catálogo.
#[allow(dead_code)] // La interfaz no lo usa (todavía).
pub fn search(query: &str, limit: usize) -> Vec<PackIcon> {
    global().search(query, limit)
}

/// Datos de un icono por su `id`.
#[allow(dead_code)] // La interfaz no lo usa (todavía).
pub fn get(id: &str) -> Option<PackIcon> {
    global().get(id)
}

/// Icono dibujado a píxeles: el lado mayor mide `bucket_px(px)`, se conserva la
/// proporción y el fondo es transparente. Úsalo con una textura por
/// `(id, bucket_px(px))`.
pub fn raster(id: &str, px: u32) -> Option<Arc<egui::ColorImage>> {
    global().raster(id, px)
}

/// Icono en vectores para el PDF. `None` si no existe, no se puede leer o es un PNG.
pub fn vector(id: &str) -> Option<Arc<VectorIcon>> {
    global().vector(id)
}

// ─────────────────────────────── IconPacks ───────────────────────────────

/// Catálogo y cachés sobre una carpeta de paquetes.
pub struct IconPacks {
    root: PathBuf,
    catalog: Option<Arc<Vec<PackIcon>>>,
    by_id: HashMap<String, usize>,
    rasters: RasterCache,
    /// Iconos que no se han podido dibujar: no se reintenta en cada fotograma.
    broken: HashSet<String>,
    vectors: HashMap<String, Option<Arc<VectorIcon>>>,
}

impl IconPacks {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            catalog: None,
            by_id: HashMap::new(),
            rasters: RasterCache::default(),
            broken: HashSet::new(),
            vectors: HashMap::new(),
        }
    }

    /// Olvida el catálogo y las cachés: lo siguiente que se pida se lee del disco.
    pub fn invalidate(&mut self) {
        self.catalog = None;
        self.by_id.clear();
        self.rasters = RasterCache::default();
        self.broken.clear();
        self.vectors.clear();
    }

    pub fn scan(&mut self) -> Arc<Vec<PackIcon>> {
        if let Some(c) = &self.catalog {
            return c.clone();
        }
        let icons = Arc::new(scan_dir(&self.root));
        self.by_id = icons.iter().enumerate().map(|(i, ic)| (ic.id.clone(), i)).collect();
        self.catalog = Some(icons.clone());
        icons
    }

    #[allow(dead_code)] // La interfaz no lo usa (todavía).
    pub fn packs(&mut self) -> Vec<String> {
        let mut v: Vec<String> = self.scan().iter().map(|i| i.pack.clone()).collect();
        v.dedup(); // el catálogo ya viene ordenado por paquete
        v
    }

    pub fn get(&mut self, id: &str) -> Option<PackIcon> {
        let cat = self.scan();
        self.by_id.get(id).map(|&i| cat[i].clone())
    }

    pub fn remove_pack(&mut self, pack: &str) -> Result<(), String> {
        let name = sanitize(pack);
        if name.is_empty() {
            return Err("nombre de paquete no válido".into());
        }
        let dir = self.root.join(&name);
        if dir.is_dir() {
            fs::remove_dir_all(&dir).map_err(|e| e.to_string())?;
        }
        self.invalidate();
        Ok(())
    }

    #[allow(dead_code)] // La interfaz no lo usa (todavía).
    pub fn search(&mut self, query: &str, limit: usize) -> Vec<PackIcon> {
        let cat = self.scan();
        search_in(&cat, query, limit).into_iter().map(|i| cat[i].clone()).collect()
    }

    // ── Importar ──

    pub fn import(&mut self, src: &Path, name: Option<&str>) -> Result<ImportReport, String> {
        let pack = match name {
            Some(n) => sanitize(n),
            None => pack_name(src),
        };
        if pack.is_empty() {
            return Err("no se puede deducir un nombre para el paquete".into());
        }
        let is_dir = src.is_dir();
        let is_zip = src.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip"));
        if !is_dir && !is_zip {
            return Err("hay que elegir un .zip o una carpeta con iconos".into());
        }
        fs::create_dir_all(&self.root).map_err(|e| format!("no se puede crear {}: {e}", self.root.display()))?;
        // Importar la propia carpeta de iconos se copiaría sobre sí misma.
        if is_dir
            && let (Ok(a), Ok(b)) = (src.canonicalize(), self.root.canonicalize())
            && (a.starts_with(&b) || b.starts_with(&a))
        {
            return Err("esa carpeta ya es la de iconos de Pizarra".into());
        }

        // Se copia a una carpeta temporal (oculta para el catálogo) y solo al
        // final sustituye al paquete anterior: si algo falla no se pierde nada.
        let tmp = self.root.join(format!(".importando-{pack}"));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
        let copied = if is_dir { copy_from_dir(src, &tmp) } else { copy_from_zip(src, &tmp) };
        let c = match copied {
            Ok(c) if c.svg + c.png > 0 => c,
            Ok(_) => {
                let _ = fs::remove_dir_all(&tmp);
                return Err("no se ha encontrado ningún icono .svg ni .png".into());
            }
            Err(e) => {
                let _ = fs::remove_dir_all(&tmp);
                return Err(e);
            }
        };
        let dest = self.root.join(&pack);
        let replaced = dest.exists();
        if replaced {
            fs::remove_dir_all(&dest).map_err(|e| e.to_string())?;
        }
        fs::rename(&tmp, &dest).map_err(|e| e.to_string())?;
        self.invalidate();
        Ok(ImportReport { pack, dest, svg: c.svg, png: c.png, skipped: c.skipped, replaced })
    }

    // ── Dibujar ──

    pub fn raster(&mut self, id: &str, px: u32) -> Option<Arc<egui::ColorImage>> {
        let px = bucket_px(px);
        let key = (id.to_owned(), px);
        if let Some(img) = self.rasters.get(&key) {
            return Some(img);
        }
        if self.broken.contains(id) {
            return None;
        }
        let path = self.get(id)?.path;
        match raster_file(&path, px) {
            Some(img) => {
                let img = Arc::new(img);
                self.rasters.put(key, img.clone());
                Some(img)
            }
            None => {
                self.broken.insert(id.to_owned());
                None
            }
        }
    }

    pub fn vector(&mut self, id: &str) -> Option<Arc<VectorIcon>> {
        if let Some(v) = self.vectors.get(id) {
            return v.clone();
        }
        let v = self
            .get(id)
            .filter(|ic| is_ext(&ic.path, "svg"))
            .and_then(|ic| load_svg(&ic.path))
            .map(|tree| Arc::new(vector_from_tree(&tree)));
        self.vectors.insert(id.to_owned(), v.clone());
        v
    }
}

// ─────────────────────────────── Importación ───────────────────────────────

/// Tamaño máximo de un icono (un SVG normal pesa unos pocos kB): protege de
/// ficheros absurdos y de «bombas zip».
const MAX_FILE: u64 = 16 << 20;
/// Tope de ficheros por paquete (los oficiales rondan los 5 000).
const MAX_FILES: usize = 60_000;

#[derive(Default)]
struct Copied {
    svg: usize,
    png: usize,
    skipped: usize,
}

/// Nombre del paquete a partir del `.zip` o la carpeta.
///
/// Los paquetes oficiales tienen nombres con fecha o versión
/// (`Icon-package_01302026.<hash>.zip`, `Azure_Public_Service_Icons_V23.zip`),
/// así que los conocidos se reducen a un nombre fijo: al importar una versión
/// nueva se sustituye la anterior y los `id` de los iconos no cambian.
pub fn pack_name(src: &Path) -> String {
    let stem = if src.is_dir() { src.file_name() } else { src.file_stem() };
    let stem = stem.map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let low = normalize(&stem);
    let has = |w: &str| format!(" {low} ").contains(&format!(" {w} "));
    if low.starts_with("icon package") || low.starts_with("asset package") || has("aws") || has("amazon") {
        "AWS".into()
    } else if has("azure") {
        "Azure".into()
    } else if has("dynamics") {
        "Dynamics 365".into()
    } else if low.contains("power platform") {
        "Power Platform".into()
    } else if low.contains("microsoft 365") || has("m365") || has("office") {
        "Microsoft 365".into()
    } else {
        sanitize(&stem)
    }
}

/// Deja un nombre válido como carpeta: sin separadores, sin puntos iniciales.
fn sanitize(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| if c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.' | '+' | '(' | ')' | '@' | ',' | '&') { c } else { '_' })
        .collect();
    s.trim().trim_matches('.').trim().chars().take(80).collect()
}

fn is_ext(p: &Path, ext: &str) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case(ext))
}

/// Ruta relativa segura para guardar un fichero del paquete, por componentes.
/// `None` si hay que ignorarlo (ocultos, `__MACOSX`, rutas con `..`).
///
/// A las carpetas se les quita la fecha final (`Architecture-Service-Icons_01302026`
/// → `Architecture-Service-Icons`) para que el `id` del icono sea el mismo
/// aunque se importe una versión más reciente del paquete.
fn safe_rel(rel: &Path) -> Option<Vec<String>> {
    let mut out = Vec::new();
    for c in rel.components() {
        let Component::Normal(c) = c else { return None };
        let c = c.to_str()?;
        if c.starts_with('.') || c == "__MACOSX" {
            return None;
        }
        out.push(sanitize(c));
    }
    let n = out.len();
    if n == 0 || out.iter().any(|c| c.is_empty()) {
        return None;
    }
    for dir in &mut out[..n - 1] {
        if let Some(i) = dir.rfind('_') {
            let tail = &dir[i + 1..];
            if i > 0 && tail.len() >= 6 && tail.chars().all(|c| c.is_ascii_digit()) {
                dir.truncate(i);
            }
        }
    }
    Some(out)
}

/// Clave para saber si un PNG es «el mismo icono» que un SVG: carpeta + nombre
/// sin extensión ni multiplicador (`@5x`).
fn twin_key(rel: &[String]) -> String {
    let (file, dirs) = rel.split_last().expect("ruta no vacía");
    let stem = file.rsplit_once('.').map_or(file.as_str(), |(s, _)| s);
    format!("{}/{}", dirs.join("/"), strip_multiplier(stem).0).to_lowercase()
}

/// De una lista de rutas candidatas decide cuáles se copian: todos los SVG y
/// los PNG sin SVG gemelo. Devuelve (índice en la lista, ruta relativa, es PNG).
fn select(rels: Vec<Option<Vec<String>>>, skipped: &mut usize) -> Vec<(usize, Vec<String>, bool)> {
    let mut picked = Vec::new();
    let mut svgs = HashSet::new();
    for (i, rel) in rels.into_iter().enumerate() {
        let Some(rel) = rel else { continue };
        let file = Path::new(rel.last().expect("ruta no vacía"));
        let png = is_ext(file, "png");
        if !png && !is_ext(file, "svg") {
            continue;
        }
        if !png {
            svgs.insert(twin_key(&rel));
        }
        picked.push((i, rel, png));
    }
    picked.retain(|(_, rel, png)| {
        let dup = *png && svgs.contains(&twin_key(rel));
        if dup {
            *skipped += 1;
        }
        !dup
    });
    if picked.len() > MAX_FILES {
        *skipped += picked.len() - MAX_FILES;
        picked.truncate(MAX_FILES);
    }
    picked
}

fn dest_file(tmp: &Path, rel: &[String]) -> Result<PathBuf, String> {
    let dest = rel.iter().fold(tmp.to_path_buf(), |p, c| p.join(c));
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    Ok(dest)
}

fn copy_from_dir(src: &Path, tmp: &Path) -> Result<Copied, String> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(rd) = fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            // `file_type` no sigue enlaces simbólicos: no se sale de la carpeta.
            match e.file_type() {
                Ok(t) if t.is_dir() => walk(&e.path(), out),
                Ok(t) if t.is_file() => out.push(e.path()),
                _ => {}
            }
        }
    }
    let mut files = Vec::new();
    walk(src, &mut files);
    files.sort();
    let mut c = Copied::default();
    let rels = files.iter().map(|f| f.strip_prefix(src).ok().and_then(safe_rel)).collect();
    for (i, rel, png) in select(rels, &mut c.skipped) {
        let big = fs::metadata(&files[i]).map_or(true, |m| m.len() > MAX_FILE);
        if big || fs::copy(&files[i], dest_file(tmp, &rel)?).is_err() {
            c.skipped += 1;
        } else if png {
            c.png += 1;
        } else {
            c.svg += 1;
        }
    }
    Ok(c)
}

fn copy_from_zip(src: &Path, tmp: &Path) -> Result<Copied, String> {
    let file = fs::File::open(src).map_err(|e| format!("no se puede abrir el zip: {e}"))?;
    let mut zip = zip::ZipArchive::new(std::io::BufReader::new(file)).map_err(|e| format!("zip no válido: {e}"))?;
    // `enclosed_name` rechaza rutas absolutas o con `..` que se salgan de la carpeta.
    let rels = (0..zip.len())
        .map(|i| {
            let f = zip.by_index(i).ok()?;
            if f.is_dir() { None } else { f.enclosed_name().as_deref().and_then(safe_rel) }
        })
        .collect();
    let mut c = Copied::default();
    for (i, rel, png) in select(rels, &mut c.skipped) {
        let ok = (|| {
            let f = zip.by_index(i).ok()?;
            if f.size() > MAX_FILE {
                return None;
            }
            // `take` corta aunque la cabecera del zip mienta sobre el tamaño.
            let mut data = Vec::new();
            f.take(MAX_FILE + 1).read_to_end(&mut data).ok()?;
            (data.len() as u64 <= MAX_FILE).then_some(data)
        })();
        match ok {
            Some(data) if fs::write(dest_file(tmp, &rel)?, &data).is_ok() => {
                if png { c.png += 1 } else { c.svg += 1 }
            }
            _ => c.skipped += 1,
        }
    }
    Ok(c)
}

// ──────────────────────────────── Catálogo ────────────────────────────────

/// Tamaños habituales de los iconos. Solo estos se consideran «sufijo de
/// tamaño»: así `Route-53` o `Microsoft-365` no pierden su número.
const SIZES: [u32; 20] = [16, 18, 20, 24, 28, 32, 36, 40, 48, 56, 64, 72, 80, 96, 128, 144, 192, 256, 512, 1024];

/// ¿Es `tok` un tamaño? Acepta `64`, `64px`, `48x48`.
fn size_token(tok: &str) -> Option<u32> {
    let t = tok.to_ascii_lowercase();
    let t = t.strip_suffix("px").unwrap_or(&t);
    let first = match t.split_once('x') {
        Some((a, b)) if !b.is_empty() && b.chars().all(|c| c.is_ascii_digit()) => a,
        Some(_) => return None,
        None => t,
    };
    if first.is_empty() || !first.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    first.parse().ok().filter(|n| SIZES.contains(n))
}

/// Quita un sufijo de tamaño: `Arch_Amazon-EC2_64` → (`Arch_Amazon-EC2`, 64).
fn strip_size(s: &str) -> (&str, Option<u32>) {
    if let Some(i) = s.rfind(['_', '-'])
        && i > 0
        && let Some(n) = size_token(&s[i + 1..])
    {
        return (&s[..i], Some(n));
    }
    (s, None)
}

/// Quita el multiplicador de los PNG de alta densidad: `icono@5x` → (`icono`, 5).
fn strip_multiplier(s: &str) -> (&str, u32) {
    if let Some((base, m)) = s.rsplit_once('@')
        && let Some(n) = m.strip_suffix(['x', 'X'])
        && let Ok(n) = n.parse::<u32>()
    {
        return (base, n.max(1));
    }
    (s, 1)
}

/// Quita un prefijo sin distinguir mayúsculas.
fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    (s.len() >= prefix.len() && s.is_char_boundary(prefix.len()) && s[..prefix.len()].eq_ignore_ascii_case(prefix))
        .then(|| &s[prefix.len()..])
}

/// Nombre legible y tamaño a partir del nombre del fichero (sin extensión).
///
/// - AWS: `Arch_Amazon-Elastic-Kubernetes-Service_64` → «Amazon Elastic Kubernetes Service», 64
/// - AWS: `Res_Amazon-EC2_Instance_48_Dark` → «Amazon EC2 Instance (Dark)», 48
/// - Azure: `10023-icon-service-Kubernetes-Services` → «Kubernetes Services»
pub fn clean_name(stem: &str) -> (String, Option<u32>) {
    let (mut s, mult) = strip_multiplier(stem.trim());
    // Variante de tema que traen algunos iconos de recurso de AWS.
    let mut variant = None;
    for (suffix, label) in [("_dark", "Dark"), ("_light", "Light")] {
        if s.len() > suffix.len() && s.is_char_boundary(s.len() - suffix.len()) && s[s.len() - suffix.len()..].eq_ignore_ascii_case(suffix) {
            s = &s[..s.len() - suffix.len()];
            variant = Some(label);
        }
    }
    let (mut s, size) = strip_size(s);
    for prefix in ["Arch-Category_", "Arch_", "Res_"] {
        if let Some(rest) = strip_prefix_ci(s, prefix) {
            s = rest;
        }
    }
    // Azure: número de catálogo + «icon-service-».
    let digits = s.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits >= 4 && s[digits..].starts_with('-') {
        s = &s[digits + 1..];
    }
    for prefix in ["icon-service-", "icon-"] {
        if let Some(rest) = strip_prefix_ci(s, prefix) {
            s = rest;
            break;
        }
    }
    let mut name = s.replace(['-', '_'], " ").split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        name = stem.to_owned();
    }
    if let Some(v) = variant {
        let _ = write!(name, " ({v})");
    }
    (name, size.map(|n| n * mult))
}

/// Parte «con significado» del nombre de una carpeta, o `None` si solo indica
/// el tamaño (`64`, `Arch_48`) o es genérica (`Icons`, `SVG`).
fn dir_base(dir: &str) -> Option<&str> {
    let mut s = dir;
    for prefix in ["Arch_", "Res_"] {
        if let Some(rest) = strip_prefix_ci(s, prefix) {
            s = rest;
        }
    }
    if size_token(s).is_some() {
        return None;
    }
    let s = strip_size(s).0;
    let generic = ["icons", "icon", "svg", "svgs", "png", "pngs", "assets"];
    (!generic.contains(&s.to_ascii_lowercase().as_str())).then_some(s)
}

/// Grupo a partir de las carpetas que contienen al icono (de fuera adentro):
/// manda la más cercana al fichero que diga algo.
///
/// - AWS: `…/Arch_Containers/64/` → «Containers»
/// - Azure: `…/Icons/containers/` → «Containers»
pub fn group_from_dirs(dirs: &[&str]) -> String {
    let Some(base) = dirs.iter().rev().find_map(|d| dir_base(d)) else {
        return "General".into();
    };
    let base = strip_prefix_ci(base, "Arch-").unwrap_or(base);
    let words: Vec<String> = base
        .replace(['-', '_'], " ")
        .split_whitespace()
        .map(|w| match w {
            "ai" => "AI".into(),
            "iot" => "IoT".into(),
            "devops" => "DevOps".into(),
            // Azure escribe las carpetas en minúsculas: se pone la inicial en mayúscula.
            w if w.chars().all(|c| !c.is_uppercase()) => {
                let mut cs = w.chars();
                cs.next().map(|c| c.to_uppercase().chain(cs).collect()).unwrap_or_default()
            }
            w => w.to_owned(),
        })
        .collect();
    if words.is_empty() { "General".into() } else { words.join(" ") }
}

/// Texto en minúsculas, sin tildes y con todo lo que no sea letra o número
/// convertido en espacios sueltos: la forma en que se comparan las búsquedas.
fn normalize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars().flat_map(char::to_lowercase) {
        let c = match c {
            'á' | 'à' | 'ä' | 'â' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            c => c,
        };
        if c.is_alphanumeric() {
            out.push(c);
        } else if !out.ends_with(' ') && !out.is_empty() {
            out.push(' ');
        }
    }
    out.truncate(out.trim_end().len());
    out
}

/// Alias de búsqueda: si el nombre del icono contiene la frase de la izquierda
/// (como palabras completas), se le añaden las palabras clave de la derecha.
/// Sirve para encontrar los servicios por sus siglas y, de paso, en español.
const ALIASES: &[(&str, &[&str])] = &[
    // ── AWS ──
    ("elastic kubernetes service", &["eks", "kubernetes", "k8s"]),
    ("eks", &["elastic kubernetes service", "kubernetes", "k8s"]),
    ("elastic container service", &["ecs", "contenedores"]),
    ("elastic container registry", &["ecr", "registro"]),
    ("fargate", &["contenedores", "serverless"]),
    ("simple storage service", &["s3", "bucket", "almacenamiento"]),
    ("s3", &["simple storage service", "bucket", "almacenamiento"]),
    ("ec2", &["elastic compute cloud", "instancia", "maquina virtual", "vm"]),
    ("elastic compute cloud", &["ec2"]),
    ("rds", &["relational database service", "base de datos", "sql"]),
    ("relational database service", &["rds"]),
    ("aurora", &["rds", "base de datos", "sql"]),
    ("dynamodb", &["nosql", "base de datos"]),
    ("elasticache", &["redis", "cache"]),
    ("identity and access management", &["iam", "permisos", "roles"]),
    ("iam", &["identity and access management", "permisos", "roles"]),
    ("virtual private cloud", &["vpc", "red"]),
    ("vpc", &["virtual private cloud", "red"]),
    ("elastic load balancing", &["elb", "alb", "nlb", "balanceador", "load balancer"]),
    ("application load balancer", &["alb", "elb", "balanceador"]),
    ("network load balancer", &["nlb", "elb", "balanceador"]),
    ("cloudfront", &["cdn", "cloud front"]),
    ("lambda", &["funcion", "serverless", "faas"]),
    ("simple queue service", &["sqs", "cola"]),
    ("simple notification service", &["sns", "notificaciones"]),
    ("simple email service", &["ses", "correo", "email"]),
    ("key management service", &["kms", "claves", "cifrado"]),
    ("secrets manager", &["secretos"]),
    ("certificate manager", &["acm", "certificados", "tls"]),
    ("waf", &["web application firewall", "cortafuegos"]),
    ("web application firewall", &["waf", "cortafuegos"]),
    ("route 53", &["dns", "route53", "r53"]),
    ("api gateway", &["apigw", "api"]),
    ("elastic block store", &["ebs", "disco", "volumen"]),
    ("elastic file system", &["efs", "nfs"]),
    ("efs", &["elastic file system", "nfs"]),
    ("cloudwatch", &["monitorizacion", "logs", "metricas"]),
    ("cloudtrail", &["auditoria", "logs"]),
    ("cloudformation", &["iac", "infraestructura como codigo"]),
    ("systems manager", &["ssm"]),
    ("guardduty", &["deteccion de amenazas"]),
    ("cognito", &["usuarios", "login", "identidad"]),
    ("eventbridge", &["eventos"]),
    ("step functions", &["orquestacion", "workflow"]),
    ("transit gateway", &["tgw"]),
    ("nat gateway", &["nat"]),
    ("internet gateway", &["igw"]),
    ("direct connect", &["dx"]),
    ("sagemaker", &["ml", "machine learning", "ia"]),
    ("bedrock", &["ia", "llm", "genai"]),
    // ── Azure ──
    ("kubernetes services", &["aks", "k8s", "azure kubernetes service"]),
    ("kubernetes service", &["aks", "k8s"]),
    ("virtual networks", &["vnet", "red virtual"]),
    ("virtual network", &["vnet", "red virtual"]),
    ("entra", &["entra id", "azure ad", "aad", "active directory", "identidad"]),
    ("azure active directory", &["entra id", "azure ad", "aad", "entra"]),
    ("active directory", &["ad", "directorio activo"]),
    ("app services", &["app service", "web app", "webapp"]),
    ("app service", &["web app", "webapp"]),
    ("storage accounts", &["blob storage", "blob", "storage account", "almacenamiento"]),
    ("blob", &["blob storage", "almacenamiento"]),
    ("key vaults", &["key vault", "akv", "secretos", "claves"]),
    ("key vault", &["akv", "secretos", "claves"]),
    ("virtual machine", &["vm", "maquina virtual"]),
    ("virtual machines", &["vm", "maquina virtual"]),
    ("virtual machine scale sets", &["vmss"]),
    ("function apps", &["functions", "azure functions", "funcion", "serverless"]),
    ("load balancers", &["lb", "balanceador"]),
    ("application gateways", &["appgw", "agw", "application gateway", "waf"]),
    ("front door", &["afd", "cdn"]),
    ("container registries", &["acr", "registro"]),
    ("container instances", &["aci", "contenedores"]),
    ("container apps", &["aca", "contenedores"]),
    ("network security groups", &["nsg"]),
    ("api management", &["apim"]),
    ("cosmos db", &["cosmosdb", "nosql", "base de datos"]),
    ("sql database", &["azure sql", "base de datos"]),
    ("log analytics", &["logs", "law"]),
    ("sentinel", &["siem"]),
    ("firewalls", &["firewall", "cortafuegos"]),
    ("firewall", &["cortafuegos"]),
    ("expressroute", &["express route"]),
    ("dns zones", &["dns"]),
    ("service bus", &["cola", "mensajeria"]),
    ("event hubs", &["eventos", "kafka"]),
    // ── Microsoft 365 ──
    ("sharepoint", &["intranet", "share point", "sitio", "spo"]),
    ("teams", &["chat", "reuniones", "videollamada"]),
    ("onedrive", &["one drive", "archivos", "nube"]),
    ("exchange", &["correo", "email", "mail", "exo"]),
    ("outlook", &["correo", "email", "mail"]),
    ("intune", &["mdm", "endpoint manager", "dispositivos"]),
    ("defender", &["antivirus", "edr", "xdr"]),
    ("purview", &["dlp", "cumplimiento"]),
    ("power bi", &["powerbi", "informes"]),
    ("power automate", &["flow", "flujos"]),
];

/// Palabras clave de un icono: las de su nombre, su grupo y los alias que le tocan.
fn keywords(name: &str, group: &str) -> Vec<String> {
    let n = normalize(name);
    let mut out: Vec<String> = n.split(' ').filter(|w| !w.is_empty()).map(str::to_owned).collect();
    out.push(normalize(group));
    let padded = format!(" {n} ");
    for (phrase, extra) in ALIASES {
        if padded.contains(&format!(" {phrase} ")) {
            out.extend(extra.iter().map(|s| (*s).to_owned()));
        }
    }
    let mut seen = HashSet::new();
    out.retain(|w| !w.is_empty() && seen.insert(w.clone()));
    out
}

/// Recorre `root` (una subcarpeta por paquete) y construye el catálogo.
fn scan_dir(root: &Path) -> Vec<PackIcon> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(rd) = fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            if e.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            match e.file_type() {
                Ok(t) if t.is_dir() => walk(&e.path(), out),
                Ok(t) if t.is_file() => out.push(e.path()),
                _ => {}
            }
        }
    }
    let mut files = Vec::new();
    walk(root, &mut files);

    // Un mismo icono suele venir en varios tamaños (carpetas 16/32/48/64 o
    // sufijos _16…_64): se agrupan por «carpeta sin tamaño + nombre» y gana el
    // de mayor puntuación (SVG antes que PNG, luego el más grande).
    let mut best: HashMap<String, ((bool, u32), PackIcon)> = HashMap::new();
    for path in files {
        let svg = is_ext(&path, "svg");
        if !svg && !is_ext(&path, "png") {
            continue;
        }
        let Ok(rel) = path.strip_prefix(root) else { continue };
        let comps: Vec<&str> = rel.components().filter_map(|c| c.as_os_str().to_str()).collect();
        // Hace falta al menos <paquete>/<fichero>.
        let [pack, dirs @ .., file] = comps.as_slice() else { continue };
        let stem = file.rsplit_once('.').map_or(*file, |(s, _)| s);
        let (name, file_size) = clean_name(stem);
        let dir_size = dirs.iter().rev().find_map(|d| {
            let d = strip_prefix_ci(d, "Arch_").or_else(|| strip_prefix_ci(d, "Res_")).unwrap_or(d);
            size_token(d).or(strip_size(d).1)
        });
        let size = file_size.or(dir_size).unwrap_or(1);
        let group = group_from_dirs(dirs);
        let where_: Vec<String> = dirs.iter().filter_map(|d| dir_base(d)).map(str::to_lowercase).collect();
        let key = format!("{pack}|{}|{}", where_.join("/"), name.to_lowercase());
        let score = (svg, size);
        if best.get(&key).is_some_and(|(s, _)| *s >= score) {
            continue;
        }
        let icon = PackIcon {
            id: comps.join("/"),
            pack: (*pack).to_owned(),
            keywords: keywords(&name, &group),
            group,
            name,
            path,
        };
        best.insert(key, (score, icon));
    }
    let mut icons: Vec<PackIcon> = best.into_values().map(|(_, i)| i).collect();
    icons.sort_by(|a, b| (&a.pack, &a.group, &a.name, &a.id).cmp(&(&b.pack, &b.group, &b.name, &b.id)));
    icons
}

/// Búsqueda sobre un catálogo: devuelve índices, los mejores primero.
///
/// Cada palabra de la consulta tiene que coincidir con alguna palabra clave del
/// icono: puntúa más si es idéntica, menos si es su comienzo y menos aún si solo
/// aparece dentro. A igualdad, primero los nombres cortos (el servicio «a secas»
/// antes que sus variantes).
pub fn search_in(icons: &[PackIcon], query: &str, limit: usize) -> Vec<usize> {
    let q = normalize(query);
    let tokens: Vec<&str> = q.split(' ').filter(|t| !t.is_empty()).collect();
    if tokens.is_empty() {
        return (0..icons.len().min(limit)).collect();
    }
    let mut hits: Vec<(u32, usize)> = Vec::new();
    for (i, icon) in icons.iter().enumerate() {
        let mut total = 0;
        let all = tokens.iter().all(|t| {
            let s = icon
                .keywords
                .iter()
                .map(|k| {
                    if k == t {
                        4
                    } else if k.split(' ').any(|w| w == *t) {
                        3
                    } else if k.starts_with(t) {
                        2
                    } else if t.len() >= 2 && k.contains(t) {
                        1
                    } else {
                        0
                    }
                })
                .max()
                .unwrap_or(0);
            total += s;
            s > 0
        });
        if all {
            // Coincidencia con la consulta entera («key vault», «route 53»).
            if tokens.len() > 1 && icon.keywords.iter().any(|k| *k == q) {
                total += 4;
            }
            hits.push((total, i));
        }
    }
    hits.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| icons[a.1].name.len().cmp(&icons[b.1].name.len()))
            .then_with(|| icons[a.1].id.cmp(&icons[b.1].id))
    });
    hits.into_iter().take(limit).map(|(_, i)| i).collect()
}

// ───────────────────────────── Dibujo en pantalla ─────────────────────────────

/// Tamaños (lado mayor, en píxeles) a los que se dibujan los iconos. Pedir
/// cualquier tamaño lo redondea hacia arriba al siguiente de la lista, de modo
/// que al hacer zoom solo se generan unas pocas texturas distintas por icono.
pub const BUCKETS: [u32; 11] = [24, 32, 48, 64, 96, 128, 192, 256, 384, 512, 1024];

/// Tamaño real al que `raster` dibujará una petición de `px` píxeles.
/// El que llama calcula `px` = lado en pantalla × píxeles por punto.
pub fn bucket_px(px: u32) -> u32 {
    BUCKETS.iter().copied().find(|b| *b >= px).unwrap_or(BUCKETS[BUCKETS.len() - 1])
}

/// Memoria máxima de la caché de iconos dibujados.
const RASTER_MAX_BYTES: usize = 96 << 20;

/// Caché LRU: cuando se llena se tira lo que lleva más tiempo sin usarse.
/// Cada entrada apunta su «último uso» con un contador que solo crece.
#[derive(Default)]
struct RasterCache {
    map: HashMap<(String, u32), (Arc<egui::ColorImage>, u64)>,
    tick: u64,
    bytes: usize,
    max_bytes: Option<usize>,
}

impl RasterCache {
    fn get(&mut self, key: &(String, u32)) -> Option<Arc<egui::ColorImage>> {
        self.tick += 1;
        let e = self.map.get_mut(key)?;
        e.1 = self.tick;
        Some(e.0.clone())
    }

    fn put(&mut self, key: (String, u32), img: Arc<egui::ColorImage>) {
        self.tick += 1;
        self.bytes += img.as_raw().len();
        if let Some((old, _)) = self.map.insert(key, (img, self.tick)) {
            self.bytes -= old.as_raw().len();
        }
        let max = self.max_bytes.unwrap_or(RASTER_MAX_BYTES);
        while self.bytes > max && self.map.len() > 1 {
            let Some(oldest) = self.map.iter().min_by_key(|(_, v)| v.1).map(|(k, _)| k.clone()) else { break };
            if let Some((img, _)) = self.map.remove(&oldest) {
                self.bytes -= img.as_raw().len();
            }
        }
    }
}

/// Lee un SVG. No se permite que el SVG cargue otros ficheros del disco
/// (`<image href="/ruta">`): un paquete descargado no tiene por qué leer nada.
fn load_svg(path: &Path) -> Option<usvg::Tree> {
    if fs::metadata(path).ok()?.len() > MAX_FILE {
        return None;
    }
    let data = fs::read(path).ok()?;
    let mut resolvers = usvg::Resolvers::default();
    resolvers.image_href.resolve_string = Box::new(|_, _, _| None);
    usvg::Tree::from_data(&data, &usvg::Options::default(), &resolvers).ok()
}

/// Dibuja un fichero (SVG o PNG) de modo que su lado mayor mida `px`.
fn raster_file(path: &Path, px: u32) -> Option<egui::ColorImage> {
    let px = px.clamp(1, 4096);
    if is_ext(path, "png") {
        if fs::metadata(path).ok()?.len() > MAX_FILE {
            return None;
        }
        let img = image::load_from_memory(&fs::read(path).ok()?).ok()?.to_rgba8();
        let (w, h) = img.dimensions();
        if w == 0 || h == 0 {
            return None;
        }
        // Un PNG no gana nada ampliándolo: como mucho se reduce.
        let k = (px as f32 / w.max(h) as f32).min(1.0);
        let (nw, nh) = (((w as f32 * k).round() as u32).max(1), ((h as f32 * k).round() as u32).max(1));
        let img = if (nw, nh) == (w, h) { img } else { image::imageops::resize(&img, nw, nh, image::imageops::FilterType::Triangle) };
        return Some(egui::ColorImage::from_rgba_unmultiplied([nw as usize, nh as usize], img.as_raw()));
    }
    let tree = load_svg(path)?;
    let (w, h) = (tree.size().width(), tree.size().height());
    if !(w > 0.0 && h > 0.0) {
        return None;
    }
    let k = px as f32 / w.max(h);
    let (pw, ph) = (((w * k).round() as u32).max(1), ((h * k).round() as u32).max(1));
    // El lienzo nace transparente; `resvg` pinta encima.
    let mut pixmap = tiny_skia::Pixmap::new(pw, ph)?;
    resvg::render(&tree, tiny_skia::Transform::from_scale(pw as f32 / w, ph as f32 / h), &mut pixmap.as_mut());
    // tiny-skia guarda el color premultiplicado por el alfa, igual que egui.
    Some(egui::ColorImage::from_rgba_premultiplied([pw as usize, ph as usize], pixmap.data()))
}

// ─────────────────────────────── Vectores / PDF ───────────────────────────────

fn to_u8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// Color medio de un degradado: se integra el color a lo largo del recorrido
/// 0‥1 (antes de la primera parada y tras la última el color es constante).
fn gradient_average(stops: &[usvg::Stop]) -> Option<[f32; 4]> {
    let rgba = |s: &usvg::Stop| {
        let c = s.color();
        [c.red as f32 / 255.0, c.green as f32 / 255.0, c.blue as f32 / 255.0, s.opacity().get()]
    };
    let first = stops.first()?;
    let mut acc = [0.0f32; 4];
    let mut add = |c: [f32; 4], w: f32| (0..4).for_each(|i| acc[i] += c[i] * w);
    let mut prev = (0.0f32, rgba(first));
    for s in stops {
        let (off, c) = (s.offset().get().clamp(prev.0, 1.0), rgba(s));
        // Tramo lineal entre dos paradas: su media es el punto medio.
        add(std::array::from_fn(|i| (prev.1[i] + c[i]) / 2.0), off - prev.0);
        prev = (off, c);
    }
    add(prev.1, 1.0 - prev.0);
    Some(acc)
}

/// Color RGBA de una pintura (con su opacidad). `None` si no se puede aproximar.
fn paint_color(paint: &usvg::Paint, opacity: f32, approximate: &mut bool) -> Option<[u8; 4]> {
    let c = match paint {
        usvg::Paint::Color(c) => [c.red as f32 / 255.0, c.green as f32 / 255.0, c.blue as f32 / 255.0, 1.0],
        usvg::Paint::LinearGradient(g) => {
            *approximate = true;
            gradient_average(g.stops())?
        }
        usvg::Paint::RadialGradient(g) => {
            *approximate = true;
            gradient_average(g.stops())?
        }
        usvg::Paint::Pattern(_) => {
            *approximate = true;
            return None;
        }
    };
    Some([to_u8(c[0]), to_u8(c[1]), to_u8(c[2]), to_u8(c[3] * opacity)])
}

/// Convierte el árbol de `usvg` en formas planas.
///
/// `usvg` ya ha hecho el trabajo difícil: rectángulos, círculos y `<use>` llegan
/// convertidos en trazados, los estilos están resueltos y cada trazado conoce su
/// transformación absoluta (la suma de las de todos sus grupos y del `viewBox`).
/// Aquí solo se aplica esa transformación a los puntos.
pub(crate) fn vector_from_tree(tree: &usvg::Tree) -> VectorIcon {
    fn walk(g: &usvg::Group, opacity: f32, out: &mut Vec<VShape>, approximate: &mut bool) {
        let opacity = opacity * g.opacity().get();
        if g.clip_path().is_some() || g.mask().is_some() || !g.filters().is_empty() {
            *approximate = true;
        }
        for node in g.children() {
            match node {
                usvg::Node::Group(child) => walk(child, opacity, out, approximate),
                usvg::Node::Path(p) => path_shapes(p, opacity, out, approximate),
                usvg::Node::Text(t) => walk(t.flattened(), opacity, out, approximate),
                usvg::Node::Image(_) => *approximate = true,
            }
        }
    }

    fn path_shapes(p: &usvg::Path, opacity: f32, out: &mut Vec<VShape>, approximate: &mut bool) {
        if !p.is_visible() {
            return;
        }
        let ts = p.abs_transform();
        let map = |mut pt: tiny_skia::Point| {
            ts.map_point(&mut pt);
            [pt.x, pt.y]
        };
        let mut path = Vec::new();
        let mut last = [0.0f32; 2];
        for seg in p.data().segments() {
            use tiny_skia::PathSegment as S;
            match seg {
                S::MoveTo(a) => {
                    last = map(a);
                    path.push(PathCmd::MoveTo(last));
                }
                S::LineTo(a) => {
                    last = map(a);
                    path.push(PathCmd::LineTo(last));
                }
                // El PDF no tiene curvas cuadráticas: se sube de grado a cúbica
                // (cada control queda a 2/3 del camino hacia el control original).
                S::QuadTo(q, a) => {
                    let (q, a) = (map(q), map(a));
                    let c1 = [last[0] + (q[0] - last[0]) * 2.0 / 3.0, last[1] + (q[1] - last[1]) * 2.0 / 3.0];
                    let c2 = [a[0] + (q[0] - a[0]) * 2.0 / 3.0, a[1] + (q[1] - a[1]) * 2.0 / 3.0];
                    path.push(PathCmd::CubicTo(c1, c2, a));
                    last = a;
                }
                S::CubicTo(c1, c2, a) => {
                    last = map(a);
                    path.push(PathCmd::CubicTo(map(c1), map(c2), last));
                }
                S::Close => path.push(PathCmd::Close),
            }
        }
        let finite = path.iter().all(|c| match c {
            PathCmd::MoveTo(a) | PathCmd::LineTo(a) => a.iter().all(|v| v.is_finite()),
            PathCmd::CubicTo(a, b, c) => a.iter().chain(b).chain(c).all(|v| v.is_finite()),
            PathCmd::Close => true,
        });
        if path.is_empty() || !finite {
            return;
        }
        let fill = p.fill().and_then(|f| paint_color(f.paint(), f.opacity().get() * opacity, approximate));
        let even_odd = p.fill().is_some_and(|f| f.rule() == usvg::FillRule::EvenOdd);
        let stroke = p.stroke().and_then(|s| {
            if s.dasharray().is_some() {
                *approximate = true;
            }
            // El grosor escala con la transformación (media geométrica de sus dos ejes).
            let k = (ts.sx * ts.sy - ts.kx * ts.ky).abs().sqrt();
            let c = paint_color(s.paint(), s.opacity().get() * opacity, approximate)?;
            Some((c, s.width().get() * k))
        });
        match (fill, stroke) {
            (None, None) => {}
            // `paint-order: stroke`: la línea va debajo del relleno, así que
            // se parte en dos formas para respetar el orden.
            (Some(_), Some(_)) if p.paint_order() == usvg::PaintOrder::StrokeAndFill => {
                out.push(VShape { path: path.clone(), fill: None, stroke, even_odd });
                out.push(VShape { path, fill, stroke: None, even_odd });
            }
            _ => out.push(VShape { path, fill, stroke, even_odd }),
        }
    }

    let mut shapes = Vec::new();
    let mut approximate = false;
    walk(tree.root(), 1.0, &mut shapes, &mut approximate);
    VectorIcon { view_box: [0.0, 0.0, tree.size().width(), tree.size().height()], shapes, approximate }
}

/// Número para el PDF: tres decimales como mucho y sin ceros de relleno.
fn num(v: f32) -> String {
    let s = format!("{v:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" || s.is_empty() { "0".into() } else { s.to_owned() }
}

/// Operadores de PDF que dibujan el icono dentro de `rect_in_world`
/// (`[x, y, ancho, alto]` en unidades del mundo), centrado y sin deformar.
///
/// Sigue las convenciones de `pdf.rs`: las coordenadas van en unidades del
/// mundo (la matriz global de la página ya convierte a puntos y da la vuelta
/// al eje Y) y la transparencia se pide con `/PzGS<alfa> gs`. Devuelve también
/// los alfas usados, para que quien llama los añada a su conjunto `alphas` y
/// queden registrados como ExtGState en los recursos de la página.
///
/// Operadores que emite: `m l c h` (trazado), `rg`/`RG` (color de relleno/línea),
/// `w` (grosor), `f`/`f*` (rellenar, par-impar con asterisco) y `S` (trazar).
/// Todo va entre `q … Q` para no alterar el estado gráfico de lo que venga después.
pub fn pdf_ops(icon: &VectorIcon, rect_in_world: [f32; 4]) -> (String, BTreeSet<u8>) {
    let mut out = String::new();
    let mut alphas = BTreeSet::new();
    let [vx, vy, vw, vh] = icon.view_box;
    let [rx, ry, rw, rh] = rect_in_world;
    if !(vw > 0.0 && vh > 0.0 && rw > 0.0 && rh > 0.0) {
        return (out, alphas);
    }
    // Misma escala en los dos ejes (la menor) y centrado en el hueco sobrante.
    let k = (rw / vw).min(rh / vh);
    let (ox, oy) = (rx + (rw - vw * k) / 2.0 - vx * k, ry + (rh - vh * k) / 2.0 - vy * k);
    let pt = |p: &[f32; 2]| format!("{} {}", num(ox + p[0] * k), num(oy + p[1] * k));
    let trace = |out: &mut String, path: &[PathCmd]| {
        for cmd in path {
            let _ = match cmd {
                PathCmd::MoveTo(a) => writeln!(out, "{} m", pt(a)),
                PathCmd::LineTo(a) => writeln!(out, "{} l", pt(a)),
                PathCmd::CubicTo(a, b, c) => writeln!(out, "{} {} {} c", pt(a), pt(b), pt(c)),
                PathCmd::Close => writeln!(out, "h"),
            };
        }
    };
    let color = |c: [u8; 4]| format!("{:.3} {:.3} {:.3}", c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0);

    // Valores por defecto de SVG para las líneas: extremos rectos, esquinas en
    // inglete con límite 4 y sin discontinuidad.
    out.push_str("q 0 J 0 j 4 M [] 0 d\n");
    for s in &icon.shapes {
        // Relleno y línea se pintan por separado: cada uno puede tener su alfa
        // y un ExtGState de `pdf.rs` fija el mismo para ambos.
        if let Some(c) = s.fill.filter(|c| c[3] > 0) {
            alphas.insert(c[3]);
            let _ = writeln!(out, "/PzGS{} gs {} rg", c[3], color(c));
            trace(&mut out, &s.path);
            out.push_str(if s.even_odd { "f*\n" } else { "f\n" });
        }
        if let Some((c, w)) = s.stroke.filter(|(c, w)| c[3] > 0 && *w > 0.0) {
            alphas.insert(c[3]);
            let _ = writeln!(out, "/PzGS{} gs {} RG {} w", c[3], color(c), num(w * k));
            trace(&mut out, &s.path);
            out.push_str("S\n");
        }
    }
    out.push_str("Q\n");
    (out, alphas)
}

// ────────────────────────────────── Tests ──────────────────────────────────

#[cfg(test)]
mod tests {
    //! Los iconos de verdad no se pueden meter en el repositorio, así que los
    //! tests fabrican SVG sencillos con los mismos nombres y carpetas que usan
    //! los paquetes oficiales.

    use super::*;
    use std::io::Write as _;

    fn svg(size: u32, body: &str) -> String {
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="{size}" height="{size}" viewBox="0 0 {size} {size}">{body}</svg>"#)
    }

    fn square(size: u32) -> String {
        svg(size, &format!(r##"<rect width="{size}" height="{size}" fill="#ff9900"/>"##))
    }

    fn png(size: u32) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(size, size, image::Rgba([0, 120, 212, 255]));
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    fn put(root: &Path, rel: &str, data: impl AsRef<[u8]>) {
        let p = root.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, data).unwrap();
    }

    /// Carpeta con la estructura del paquete «AWS Architecture Icons».
    fn fake_aws(parent: &Path) -> PathBuf {
        let root = parent.join("Icon-package_01302026.31b40d126ed27079b708594940ad577a86150582");
        let services = "Architecture-Service-Icons_01302026";
        for n in [16, 32, 48, 64] {
            let eks = format!("{services}/Arch_Containers/{n}/Arch_Amazon-Elastic-Kubernetes-Service_{n}");
            put(&root, &format!("{eks}.svg"), square(n));
            // Cada SVG trae su PNG gemelo (y uno @5x): no deben importarse.
            put(&root, &format!("{eks}.png"), png(n));
            put(&root, &format!("{eks}@5x.png"), png(n));
        }
        put(&root, &format!("{services}/Arch_Storage/64/Arch_Amazon-Simple-Storage-Service_64.svg"), square(64));
        put(&root, &format!("{services}/Arch_Networking-Content-Delivery/64/Arch_Amazon-Route-53_64.svg"), square(64));
        put(&root, "Resource-Icons_01302026/Res_Containers/Res_Amazon-Elastic-Container-Service_Task_48.svg", square(48));
        put(&root, "Category-Icons_01302026/Arch-Category_64/Arch-Category_Containers_64.svg", square(64));
        put(&root, "Category-Icons_01302026/Arch-Category_32/Arch-Category_Containers_32.svg", square(32));
        put(&root, "__MACOSX/._basura.svg", "no es un svg");
        put(&root, ".DS_Store", "x");
        put(&root, "Leeme.txt", "texto");
        root
    }

    /// Carpeta con la estructura de «Azure Public Service Icons».
    fn fake_azure(parent: &Path) -> PathBuf {
        let root = parent.join("Azure_Public_Service_Icons_V23");
        let icons = "Azure_Public_Service_Icons/Icons";
        put(&root, &format!("{icons}/containers/10023-icon-service-Kubernetes-Services.svg"), square(18));
        put(&root, &format!("{icons}/identity/10221-icon-service-Azure-Active-Directory.svg"), square(18));
        put(&root, &format!("{icons}/networking/10061-icon-service-Virtual-Networks.svg"), square(18));
        put(&root, &format!("{icons}/ai + machine learning/10162-icon-service-Cognitive-Services.svg"), square(18));
        put(&root, &format!("{icons}/security/10245-icon-service-Key-Vaults.svg"), square(18));
        root
    }

    fn zip_dir(dir: &Path, zip_path: &Path) {
        fn walk(base: &Path, dir: &Path, zw: &mut zip::ZipWriter<fs::File>) {
            for e in fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(base, &p, zw);
                } else {
                    let name = p.strip_prefix(base).unwrap().to_string_lossy().replace('\\', "/");
                    zw.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
                    zw.write_all(&fs::read(&p).unwrap()).unwrap();
                }
            }
        }
        let mut zw = zip::ZipWriter::new(fs::File::create(zip_path).unwrap());
        walk(dir, dir, &mut zw);
        zw.finish().unwrap();
    }

    fn by_name<'a>(icons: &'a [PackIcon], name: &str) -> &'a PackIcon {
        icons.iter().find(|i| i.name == name).unwrap_or_else(|| panic!("falta «{name}» en {:?}", icons.iter().map(|i| &i.name).collect::<Vec<_>>()))
    }

    #[test]
    fn clean_name_strips_prefixes_ids_and_sizes() {
        let n = |s: &str| clean_name(s);
        assert_eq!(n("Arch_Amazon-Elastic-Kubernetes-Service_64"), ("Amazon Elastic Kubernetes Service".into(), Some(64)));
        assert_eq!(n("Res_Amazon-Elastic-Container-Service_Task_48"), ("Amazon Elastic Container Service Task".into(), Some(48)));
        assert_eq!(n("Res_Amazon-EC2_Instance_48_Dark"), ("Amazon EC2 Instance (Dark)".into(), Some(48)));
        assert_eq!(n("Arch-Category_Containers_64"), ("Containers".into(), Some(64)));
        assert_eq!(n("10023-icon-service-Kubernetes-Services"), ("Kubernetes Services".into(), None));
        assert_eq!(n("SharePoint-24"), ("SharePoint".into(), Some(24)));
        assert_eq!(n("Teams_48x48"), ("Teams".into(), Some(48)));
        assert_eq!(n("Arch_AWS-Lambda_64@5x"), ("AWS Lambda".into(), Some(320)));
        // Números que forman parte del nombre: se quedan.
        assert_eq!(n("Arch_Amazon-Route-53_64"), ("Amazon Route 53".into(), Some(64)));
        assert_eq!(n("Amazon-Route-53"), ("Amazon Route 53".into(), None));
        assert_eq!(n("Microsoft-365"), ("Microsoft 365".into(), None));
    }

    #[test]
    fn groups_come_from_the_nearest_meaningful_folder() {
        assert_eq!(group_from_dirs(&["Architecture-Service-Icons", "Arch_Containers", "64"]), "Containers");
        assert_eq!(group_from_dirs(&["Architecture-Service-Icons", "Arch_Front-End-Web-Mobile", "Arch_48"]), "Front End Web Mobile");
        assert_eq!(group_from_dirs(&["Resource-Icons", "Res_Containers"]), "Containers");
        assert_eq!(group_from_dirs(&["Category-Icons", "Arch-Category_64"]), "Category");
        assert_eq!(group_from_dirs(&["Azure_Public_Service_Icons", "Icons", "containers"]), "Containers");
        assert_eq!(group_from_dirs(&["Icons", "ai + machine learning"]), "AI + Machine Learning");
        assert_eq!(group_from_dirs(&["SVG", "64"]), "General");
        assert_eq!(group_from_dirs(&[]), "General");
    }

    #[test]
    fn pack_names_of_official_downloads_are_stable() {
        assert_eq!(pack_name(Path::new("/x/Icon-package_01302026.31b40d126ed27079b708594940ad577a86150582.zip")), "AWS");
        assert_eq!(pack_name(Path::new("/x/Azure_Public_Service_Icons_V23.zip")), "Azure");
        assert_eq!(pack_name(Path::new("/x/Microsoft-365-content-icons.zip")), "Microsoft 365");
        assert_eq!(pack_name(Path::new("/x/Mis iconos: red/v2.zip")), "v2");
        assert_eq!(pack_name(Path::new("/x/Kubernetes..zip")), "Kubernetes");
    }

    #[test]
    fn imports_a_folder_dedups_sizes_and_builds_the_catalog() {
        let tmp = tempfile::tempdir().unwrap();
        let mut lib = IconPacks::new(tmp.path().join("Iconos"));
        let rep = lib.import(&fake_aws(tmp.path()), None).unwrap();
        assert_eq!(rep.pack, "AWS");
        assert!(!rep.replaced);
        assert_eq!(rep.svg, 4 + 5, "todos los SVG");
        assert_eq!(rep.png, 0, "los PNG con SVG gemelo no se copian");
        assert_eq!(rep.skipped, 8);
        assert!(!rep.dest.join("__MACOSX").exists() && !rep.dest.join("Leeme.txt").exists());

        let icons = lib.scan();
        assert_eq!(icons.len(), 5, "un icono por servicio, no uno por tamaño: {icons:#?}");
        let eks = by_name(&icons, "Amazon Elastic Kubernetes Service");
        // La fecha de la carpeta se quita para que el id sobreviva a otra versión del paquete.
        assert_eq!(eks.id, "AWS/Architecture-Service-Icons/Arch_Containers/64/Arch_Amazon-Elastic-Kubernetes-Service_64.svg");
        assert_eq!((eks.pack.as_str(), eks.group.as_str()), ("AWS", "Containers"));
        assert!(eks.path.is_file());
        assert_eq!(by_name(&icons, "Amazon Elastic Container Service Task").group, "Containers");
        let cat = by_name(&icons, "Containers");
        assert_eq!(cat.group, "Category");
        assert!(cat.id.ends_with("_64.svg"), "se queda el tamaño mayor");
        assert_eq!(lib.packs(), ["AWS"]);
        assert_eq!(lib.get(&eks.id).as_ref(), Some(eks));

        // Reimportar sustituye el paquete (no duplica ni mezcla).
        let rep = lib.import(&fake_aws(tmp.path()), None).unwrap();
        assert!(rep.replaced);
        assert_eq!(lib.scan().len(), 5);
        // No quedan carpetas temporales.
        let left: Vec<_> = fs::read_dir(tmp.path().join("Iconos")).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left, ["AWS"]);

        lib.remove_pack("AWS").unwrap();
        assert!(lib.scan().is_empty());
    }

    #[test]
    fn imports_a_zip_and_keeps_pngs_without_svg_twin() {
        let tmp = tempfile::tempdir().unwrap();
        let azure = fake_azure(tmp.path());
        put(&azure, "extra/Teams_256.png", png(256));
        put(&azure, "extra/roto.svg", "<svg"); // se copia, pero no se podrá dibujar
        let zip_path = tmp.path().join("Azure_Public_Service_Icons_V23.zip");
        zip_dir(&azure, &zip_path);

        let mut lib = IconPacks::new(tmp.path().join("Iconos"));
        let rep = lib.import(&zip_path, None).unwrap();
        assert_eq!((rep.pack.as_str(), rep.svg, rep.png), ("Azure", 6, 1));

        let icons = lib.scan();
        let aks = by_name(&icons, "Kubernetes Services");
        assert_eq!(aks.id, "Azure/Azure_Public_Service_Icons/Icons/containers/10023-icon-service-Kubernetes-Services.svg");
        assert_eq!(aks.group, "Containers");
        assert_eq!(by_name(&icons, "Cognitive Services").group, "AI + Machine Learning");

        // El PNG se puede dibujar (sin ampliarlo) pero no tiene versión vectorial.
        let teams = by_name(&icons, "Teams").id.clone();
        assert_eq!(lib.raster(&teams, 64).unwrap().resolution(), [64, 64]);
        assert_eq!(lib.raster(&teams, 1024).unwrap().resolution(), [256, 256]);
        assert!(lib.vector(&teams).is_none());
        // Un SVG corrupto no rompe nada.
        let roto = by_name(&icons, "roto").id.clone();
        assert!(lib.raster(&roto, 64).is_none() && lib.vector(&roto).is_none());
        assert!(lib.raster("Azure/no-existe.svg", 64).is_none());
    }

    #[test]
    fn import_rejects_bad_sources() {
        let tmp = tempfile::tempdir().unwrap();
        let mut lib = IconPacks::new(tmp.path().join("Iconos"));
        let empty = tmp.path().join("vacia");
        fs::create_dir_all(&empty).unwrap();
        assert!(lib.import(&empty, None).is_err());
        put(tmp.path(), "nota.txt", "hola");
        assert!(lib.import(&tmp.path().join("nota.txt"), None).is_err());
        put(tmp.path(), "falso.zip", "esto no es un zip");
        assert!(lib.import(&tmp.path().join("falso.zip"), None).is_err());
        // Un fallo no deja restos ni paquetes a medias.
        assert!(lib.scan().is_empty());
        assert_eq!(fs::read_dir(tmp.path().join("Iconos")).unwrap().count(), 0);
        // La propia carpeta de iconos no se puede importar sobre sí misma.
        assert!(lib.import(&tmp.path().join("Iconos"), Some("x")).is_err());
    }

    #[test]
    fn a_zip_cannot_write_outside_the_pack() {
        let tmp = tempfile::tempdir().unwrap();
        let zip_path = tmp.path().join("malo.zip");
        let mut zw = zip::ZipWriter::new(fs::File::create(&zip_path).unwrap());
        for name in ["../../fuera.svg", "/abs.svg", "ok/bien.svg"] {
            zw.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            zw.write_all(square(16).as_bytes()).unwrap();
        }
        zw.finish().unwrap();
        let mut lib = IconPacks::new(tmp.path().join("a").join("Iconos"));
        lib.import(&zip_path, None).unwrap();
        assert!(!tmp.path().join("fuera.svg").exists() && !tmp.path().join("a").join("fuera.svg").exists());
        assert!(lib.scan().iter().any(|i| i.id == "malo/ok/bien.svg"));
        assert!(lib.scan().iter().all(|i| i.path.starts_with(tmp.path().join("a").join("Iconos").join("malo"))));
    }

    /// Medida de rendimiento con un paquete del tamaño de los oficiales.
    /// No se ejecuta por defecto: `cargo test -p pizarra catalog_speed -- --ignored --nocapture`.
    #[test]
    #[ignore = "medida manual de rendimiento"]
    fn catalog_speed_with_5000_icons() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("grande");
        for i in 0..1250 {
            for n in [16, 32, 48, 64] {
                put(&src, &format!("Arch_Grupo-{}/{n}/Arch_Servicio-Numero-{i}_{n}.svg", i % 25), square(n));
            }
        }
        let mut lib = IconPacks::new(tmp.path().join("Iconos"));
        let t = std::time::Instant::now();
        lib.import(&src, None).unwrap();
        let t_import = t.elapsed();
        let t = std::time::Instant::now();
        assert_eq!(lib.scan().len(), 1250);
        let t_scan = t.elapsed();
        let t = std::time::Instant::now();
        assert!(!lib.search("servicio 77", 50).is_empty());
        println!("importar 5000: {t_import:?} · catálogo: {t_scan:?} · búsqueda: {:?}", t.elapsed());
    }

    #[test]
    fn search_understands_abbreviations() {
        let tmp = tempfile::tempdir().unwrap();
        let mut lib = IconPacks::new(tmp.path().join("Iconos"));
        lib.import(&fake_aws(tmp.path()), None).unwrap();
        lib.import(&fake_azure(tmp.path()), None).unwrap();
        let m365 = tmp.path().join("m365");
        put(&m365, "SharePoint_64.svg", square(64));
        put(&m365, "Exchange_64.svg", square(64));
        lib.import(&m365, Some("Microsoft 365")).unwrap();
        assert_eq!(lib.packs(), ["AWS", "Azure", "Microsoft 365"]);

        let mut first = |q: &str| lib.search(q, 10).first().map(|i| i.name.clone()).unwrap_or_default();
        assert_eq!(first("eks"), "Amazon Elastic Kubernetes Service");
        assert_eq!(first("EKS"), "Amazon Elastic Kubernetes Service");
        assert_eq!(first("s3"), "Amazon Simple Storage Service");
        assert_eq!(first("ecs"), "Amazon Elastic Container Service Task");
        assert_eq!(first("route 53"), "Amazon Route 53");
        assert_eq!(first("dns"), "Amazon Route 53");
        assert_eq!(first("aks"), "Kubernetes Services");
        assert_eq!(first("vnet"), "Virtual Networks");
        assert_eq!(first("entra id"), "Azure Active Directory");
        assert_eq!(first("azure ad"), "Azure Active Directory");
        assert_eq!(first("key vault"), "Key Vaults");
        assert_eq!(first("intranet"), "SharePoint");
        assert_eq!(first("correo"), "Exchange");
        assert_eq!(first("kubern"), "Kubernetes Services", "vale escribir solo el principio");
        assert_eq!(first("no-existe-esto"), "");

        // «kubernetes» encuentra los de los dos proveedores; el grupo también cuenta.
        let k8s: Vec<String> = lib.search("kubernetes", 10).into_iter().map(|i| i.pack).collect();
        assert!(k8s.contains(&"AWS".to_owned()) && k8s.contains(&"Azure".to_owned()));
        let c = lib.search("containers", 10);
        assert_eq!(c.len(), 4, "{c:#?}");
        assert_eq!(lib.search("", 3).len(), 3);
        // Los alias no se cuelan por coincidencias parciales de palabra.
        let eks = lib.search("eks", 10);
        assert!(eks.iter().all(|i| i.name.contains("Kubernetes")), "{eks:#?}");
    }

    #[test]
    fn raster_keeps_aspect_transparency_and_caches_by_bucket() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("prueba");
        // Lienzo 2:1 con un cuadrado rojo opaco a la izquierda; el resto, vacío.
        put(&src, "ancho.svg", r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 200 100"><rect width="100" height="100" fill="#ff0000"/></svg>"##);
        let mut lib = IconPacks::new(tmp.path().join("Iconos"));
        lib.import(&src, None).unwrap();

        assert_eq!((bucket_px(1), bucket_px(64), bucket_px(65), bucket_px(9999)), (24, 64, 96, 1024));
        let img = lib.raster("prueba/ancho.svg", 100).unwrap();
        assert_eq!(img.resolution(), [128, 64], "100 px sube al tramo de 128 y se conserva el 2:1");
        let at = |x: usize, y: usize| img.pixels()[y * img.width() + x];
        assert_eq!(at(20, 32), egui::Color32::from_rgb(255, 0, 0));
        assert_eq!(at(110, 32).a(), 0, "el fondo es transparente");

        // Misma textura mientras el tamaño caiga en el mismo tramo.
        assert!(Arc::ptr_eq(&img, &lib.raster("prueba/ancho.svg", 128).unwrap()));
        assert_eq!(lib.raster("prueba/ancho.svg", 300).unwrap().resolution(), [384, 192]);
    }

    #[test]
    fn raster_cache_evicts_the_least_recently_used() {
        let img = |n: usize| Arc::new(egui::ColorImage::filled([n, 1], egui::Color32::WHITE));
        let key = |s: &str| (s.to_owned(), 64);
        let mut c = RasterCache { max_bytes: Some(4 * 25), ..Default::default() };
        c.put(key("a"), img(10));
        c.put(key("b"), img(10));
        assert!(c.get(&key("a")).is_some()); // «a» pasa a ser el más reciente
        c.put(key("c"), img(10)); // 30 px > 25: sobra uno → se va «b»
        assert!(c.get(&key("b")).is_none());
        assert!(c.get(&key("a")).is_some() && c.get(&key("c")).is_some());
        assert_eq!(c.bytes, 80);
    }

    #[test]
    fn vector_conversion_applies_transforms_and_styles() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("v");
        put(
            &src,
            "formas.svg",
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100" viewBox="0 0 50 50">
                <rect x="5" y="5" width="10" height="20" fill="#ff0000"/>
                <circle cx="25" cy="25" r="5" fill="none" stroke="#0000ff" stroke-width="2" stroke-opacity="0.5"/>
                <g transform="translate(10 20) scale(2)" opacity="0.5">
                    <path d="M0 0 L5 0 L5 5 Z" fill="#00ff00" fill-rule="evenodd"/>
                </g>
            </svg>"##,
        );
        put(
            &src,
            "degradado.svg",
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10">
                <defs><linearGradient id="g"><stop offset="0" stop-color="#000000"/><stop offset="1" stop-color="#ffffff"/></linearGradient></defs>
                <rect width="10" height="10" fill="url(#g)"/>
            </svg>"##,
        );
        let mut lib = IconPacks::new(tmp.path().join("Iconos"));
        lib.import(&src, None).unwrap();

        let v = lib.vector("v/formas.svg").unwrap();
        // El viewBox (50) se dibuja a 100 px: todo sale multiplicado por 2.
        assert_eq!(v.view_box, [0.0, 0.0, 100.0, 100.0]);
        assert!(!v.approximate);
        assert_eq!(v.shapes.len(), 3);

        let rect = &v.shapes[0];
        assert_eq!((rect.fill, rect.stroke, rect.even_odd), (Some([255, 0, 0, 255]), None, false));
        assert_eq!(bounds(&rect.path), [10.0, 10.0, 30.0, 50.0]);
        assert!(matches!(rect.path.last(), Some(PathCmd::Close)));

        let circle = &v.shapes[1];
        assert_eq!(circle.fill, None);
        assert_eq!(circle.stroke, Some(([0, 0, 255, 128], 4.0)), "el grosor también escala");
        assert!(circle.path.iter().any(|c| matches!(c, PathCmd::CubicTo(..))), "el círculo son curvas");
        let b = bounds(&circle.path);
        assert!((b[0] - 40.0).abs() < 0.01 && (b[2] - 60.0).abs() < 0.01, "{b:?}");

        // translate(10,20)·scale(2) dentro del ×2 del viewBox: (5,5) → (40,60).
        let tri = &v.shapes[2];
        assert_eq!((tri.fill, tri.even_odd), (Some([0, 255, 0, 128]), true), "la opacidad del grupo pasa al relleno");
        assert_eq!(
            tri.path,
            [PathCmd::MoveTo([20.0, 40.0]), PathCmd::LineTo([40.0, 40.0]), PathCmd::LineTo([40.0, 60.0]), PathCmd::Close]
        );

        // Degradado negro→blanco: se aproxima por su media (gris) y se avisa.
        let g = lib.vector("v/degradado.svg").unwrap();
        assert!(g.approximate);
        let c = g.shapes[0].fill.unwrap();
        assert!(c[0].abs_diff(128) <= 1 && c[0] == c[1] && c[1] == c[2] && c[3] == 255, "{c:?}");
        // La segunda petición sale de la caché.
        assert!(Arc::ptr_eq(&g, &lib.vector("v/degradado.svg").unwrap()));
    }

    /// Caja que contiene todos los puntos de un trazado (incluidos los de control).
    fn bounds(path: &[PathCmd]) -> [f32; 4] {
        let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        let mut add = |p: &[f32; 2]| b = [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])];
        for c in path {
            match c {
                PathCmd::MoveTo(a) | PathCmd::LineTo(a) => add(a),
                PathCmd::CubicTo(a, b, c) => [a, b, c].into_iter().for_each(&mut add),
                PathCmd::Close => {}
            }
        }
        b
    }

    #[test]
    fn pdf_ops_are_well_formed_and_fit_the_rect() {
        let icon = VectorIcon {
            view_box: [0.0, 0.0, 100.0, 50.0],
            approximate: false,
            shapes: vec![
                VShape {
                    path: vec![PathCmd::MoveTo([0.0, 0.0]), PathCmd::LineTo([100.0, 0.0]), PathCmd::LineTo([100.0, 50.0]), PathCmd::Close],
                    fill: Some([255, 128, 0, 255]),
                    stroke: Some(([0, 0, 0, 90], 2.0)),
                    even_odd: false,
                },
                VShape {
                    path: vec![PathCmd::MoveTo([10.0, 10.0]), PathCmd::CubicTo([20.0, 0.0], [30.0, 0.0], [40.0, 10.0]), PathCmd::Close],
                    fill: Some([0, 0, 255, 128]),
                    stroke: None,
                    even_odd: true,
                },
                // Totalmente transparente: no se escribe.
                VShape { path: vec![PathCmd::MoveTo([0.0, 0.0]), PathCmd::LineTo([1.0, 1.0])], fill: Some([1, 2, 3, 0]), stroke: None, even_odd: false },
            ],
        };
        // Hueco cuadrado de 200 en (1000, 2000): el icono 2:1 queda a escala 2,
        // centrado en vertical (50 px de margen arriba y abajo).
        let (ops, alphas) = pdf_ops(&icon, [1000.0, 2000.0, 200.0, 200.0]);
        assert_eq!(alphas, BTreeSet::from([90, 128, 255]));

        // Cada operador recibe el número de operandos que le toca, y todos son números.
        let arity = |op: &str| match op {
            "m" | "l" => Some(2),
            "c" => Some(6),
            "rg" | "RG" => Some(3),
            "w" | "J" | "j" | "M" => Some(1),
            "h" | "f" | "f*" | "S" | "q" | "Q" => Some(0),
            _ => None,
        };
        let (mut pending, mut seen, mut depth) = (0usize, Vec::new(), 0i32);
        let mut tokens = ops.split_whitespace().peekable();
        while let Some(t) = tokens.next() {
            if t.parse::<f32>().is_ok() {
                pending += 1;
            } else if t.starts_with("/PzGS") {
                assert!(alphas.contains(&t[5..].parse::<u8>().unwrap()));
                assert_eq!(tokens.next(), Some("gs"));
            } else if t == "[]" {
                assert_eq!((tokens.next(), tokens.next()), (Some("0"), Some("d")));
            } else {
                assert_eq!(arity(t), Some(pending), "operador «{t}» con {pending} operandos en:\n{ops}");
                pending = 0;
                depth += match t {
                    "q" => 1,
                    "Q" => -1,
                    _ => 0,
                };
                seen.push(t);
            }
        }
        assert_eq!((pending, depth), (0, 0));
        assert!(ops.starts_with("q ") && ops.ends_with("Q\n"));
        for op in ["m", "l", "c", "h", "rg", "RG", "w", "f", "f*", "S"] {
            assert!(seen.contains(&op), "falta el operador {op}");
        }

        // Coordenadas en unidades del mundo, dentro del rectángulo pedido.
        assert!(ops.contains("/PzGS255 gs 1.000 0.502 0.000 rg\n1000 2050 m\n1200 2050 l\n1200 2150 l\nh\nf\n"), "{ops}");
        assert!(ops.contains("/PzGS90 gs 0.000 0.000 0.000 RG 4 w\n"), "{ops}");
        assert!(ops.contains("1020 2070 m\n1040 2050 1060 2050 1080 2070 c\nh\nf*\n"), "{ops}");

        // Un rectángulo sin área no dibuja nada.
        assert_eq!(pdf_ops(&icon, [0.0, 0.0, 0.0, 10.0]), (String::new(), BTreeSet::new()));
    }

    #[test]
    fn real_svg_goes_all_the_way_to_pdf_operators() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("p");
        put(&src, "Arch_Amazon-EC2_64.svg", svg(64, r##"<rect width="64" height="64" fill="#ed7100"/><path d="M10 10h44v44H10z M20 20v24h24V20z" fill="#fff" fill-rule="evenodd"/>"##));
        let mut lib = IconPacks::new(tmp.path().join("Iconos"));
        lib.import(&src, None).unwrap();
        let id = lib.search("ec2", 1)[0].id.clone();
        let v = lib.vector(&id).unwrap();
        let (ops, alphas) = pdf_ops(&v, [0.0, 0.0, 128.0, 128.0]);
        assert_eq!(alphas, BTreeSet::from([255]));
        assert_eq!(ops.matches("\nf\n").count(), 1);
        assert_eq!(ops.matches("\nf*\n").count(), 1);
        assert!(ops.contains("0.929 0.443 0.000 rg"));
        assert!(ops.contains("20 20 m\n108 20 l"), "{ops}");
    }
}
