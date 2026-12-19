//! Proyectos y carpetas: cada proyecto es un archivo `.pizarra` dentro de
//! `~/Documents/Pizarra/Proyectos` (en Windows, `Documentos\Pizarra\Proyectos`),
//! que puede tener subcarpetas.
//! Borrar es mover a la Papelera del sistema (se puede recuperar).

use crate::model::Layout;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub const EXT: &str = "pizarra";

// La Papelera de reciclaje de Windows usa la API de Windows, que en macOS no
// existe: con `#[cfg(windows)]` el módulo solo se compila allí.
#[cfg(windows)]
mod papelera_win;

pub fn root() -> PathBuf {
    let r = dirs::document_dir().unwrap_or_else(|| PathBuf::from(".")).join("Pizarra").join("Proyectos");
    let _ = std::fs::create_dir_all(&r);
    r
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub modified: SystemTime,
    /// Formato del proyecto (leído del principio del archivo).
    pub layout: Option<Layout>,
    /// Elementos dentro (subcarpetas + proyectos) si es carpeta.
    pub count: usize,
}

/// Contenido de una carpeta: primero carpetas (por nombre), luego proyectos
/// (el más reciente primero).
pub fn list(dir: &Path) -> Vec<Entry> {
    let mut v: Vec<Entry> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            let meta = e.metadata().ok()?;
            let name = path.file_stem()?.to_string_lossy().into_owned();
            if name.starts_with('.') {
                return None;
            }
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            if meta.is_dir() {
                let count = std::fs::read_dir(&path).map(|r| r.flatten().filter(|e| is_visible(&e.path())).count()).unwrap_or(0);
                Some(Entry { name, path, is_dir: true, modified, layout: None, count })
            } else if path.extension().is_some_and(|x| x == EXT) {
                let layout = peek_layout(&path);
                Some(Entry { name, path, is_dir: false, modified, layout, count: 0 })
            } else {
                None
            }
        })
        .collect();
    v.sort_by(|a, b| match (a.is_dir, b.is_dir) {
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        (true, true) => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
        (false, false) => b.modified.cmp(&a.modified),
    });
    v
}

fn is_visible(p: &Path) -> bool {
    let hidden = p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.'));
    !hidden && (p.is_dir() || p.extension().is_some_and(|x| x == EXT))
}

/// Lee solo el formato (va al principio del JSON), sin cargar las imágenes.
fn peek_layout(path: &Path) -> Option<Layout> {
    use std::io::Read;
    let mut buf = vec![0u8; 256];
    let n = std::fs::File::open(path).ok()?.read(&mut buf).ok()?;
    let head = String::from_utf8_lossy(&buf[..n]);
    if head.contains("\"layout\":\"Infinite\"") {
        Some(Layout::Infinite)
    } else if head.contains("\"layout\":{\"A4\"") {
        Some(Layout::A4 { pages: 1, landscape: head.contains("\"landscape\":true") })
    } else if head.contains("\"layout\":{\"Pdf\"") {
        // Proyecto hecho sobre un PDF importado (el número de páginas no hace falta aquí).
        Some(Layout::Pdf { pages: 1 })
    } else {
        None
    }
}

/// Todas las carpetas bajo la raíz (para "Mover a…"), con la raíz primero.
pub fn all_folders() -> Vec<PathBuf> {
    fn walk(d: &Path, out: &mut Vec<PathBuf>) {
        out.push(d.to_path_buf());
        let mut subs: Vec<PathBuf> = std::fs::read_dir(d)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir() && is_visible(p))
            .collect();
        subs.sort();
        for s in subs {
            walk(&s, out);
        }
    }
    let mut out = Vec::new();
    walk(&root(), &mut out);
    out
}

/// Nombre de carpeta relativo a la raíz ("Proyectos/Clase/Tema 1").
pub fn display(dir: &Path) -> String {
    let r = root();
    match dir.strip_prefix(&r) {
        Ok(rel) if rel.as_os_str().is_empty() => "Proyectos".into(),
        // Por componentes y no como texto: Windows separa con `\` y aquí se
        // quiere enseñar siempre `/`.
        Ok(rel) => format!("Proyectos/{}", rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/")),
        Err(_) => dir.to_string_lossy().into_owned(),
    }
}

/// Quita caracteres que no valen en un nombre de archivo.
pub fn sanitize(name: &str) -> String {
    sanitize_for(name, cfg!(windows))
}

/// Como [`sanitize`], diciendo a mano si las reglas son las de Windows (así
/// se prueban desde cualquier sistema). Windows es más estricto que macOS:
/// tampoco admite `< > " | ? *`, ni nombres acabados en punto o espacio, ni
/// los nombres reservados de sus dispositivos antiguos (CON, NUL, COM1…).
fn sanitize_for(name: &str, windows: bool) -> String {
    let bad = |c: char| matches!(c, '/' | ':' | '\\') || (windows && (matches!(c, '<' | '>' | '"' | '|' | '?' | '*') || c.is_control()));
    let s: String = name.chars().map(|c| if bad(c) { '-' } else { c }).collect();
    let mut s = s.trim().trim_start_matches('.').to_owned();
    if windows {
        s = s.trim_end_matches(['.', ' ']).to_owned();
        let base = s.split('.').next().unwrap_or("").to_ascii_uppercase();
        let numbered = base.len() == 4 && (base.starts_with("COM") || base.starts_with("LPT")) && base.ends_with(|c: char| c.is_ascii_digit());
        if matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL") || numbered {
            s.push('-');
        }
    }
    if s.is_empty() { "Sin título".into() } else { s }
}

/// Ruta libre en `dir` para `name` (añade " 2", " 3"… si ya existe).
pub fn unique(dir: &Path, name: &str, ext: Option<&str>) -> PathBuf {
    let name = sanitize(name);
    let make = |n: &str| match ext {
        Some(e) => dir.join(format!("{n}.{e}")),
        None => dir.join(n),
    };
    let mut p = make(&name);
    let mut i = 2;
    while p.exists() {
        p = make(&format!("{name} {i}"));
        i += 1;
    }
    p
}

pub fn create_folder(dir: &Path, name: &str) -> Result<PathBuf, String> {
    let p = unique(dir, name, None);
    std::fs::create_dir_all(&p).map_err(|e| e.to_string())?;
    Ok(p)
}

pub fn rename(path: &Path, new_name: &str) -> Result<PathBuf, String> {
    let dir = path.parent().ok_or("ruta no válida")?;
    let ext = if path.is_dir() { None } else { Some(EXT) };
    let current = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    if sanitize(new_name) == current {
        return Ok(path.to_path_buf());
    }
    let to = unique(dir, new_name, ext);
    std::fs::rename(path, &to).map_err(|e| e.to_string())?;
    Ok(to)
}

pub fn duplicate(path: &Path) -> Result<PathBuf, String> {
    let dir = path.parent().ok_or("ruta no válida")?;
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let to = unique(dir, &format!("{stem} copia"), Some(EXT));
    std::fs::copy(path, &to).map_err(|e| e.to_string())?;
    Ok(to)
}

pub fn move_to(path: &Path, dir: &Path) -> Result<PathBuf, String> {
    if path.is_dir() && dir.starts_with(path) {
        return Err("no se puede mover una carpeta dentro de sí misma".into());
    }
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = if path.is_dir() { None } else { Some(EXT) };
    let to = unique(dir, &stem, ext);
    std::fs::rename(path, &to).map_err(|e| e.to_string())?;
    Ok(to)
}

/// Mueve a la Papelera de reciclaje de Windows, de donde se puede recuperar.
/// Devuelve la ruta que tenía (Windows no dice dónde lo guarda por dentro).
///
/// Hay dos funciones `trash` con el mismo nombre y la misma firma; los
/// `#[cfg]` hacen que en cada sistema solo exista una, y el resto de la app
/// llama a `projects::trash` sin saber cuál le ha tocado.
#[cfg(windows)]
pub fn trash(path: &Path) -> Result<PathBuf, String> {
    papelera_win::send(path)?;
    Ok(path.to_path_buf())
}

/// Mueve a la Papelera de macOS (~/.Trash), de donde se puede recuperar.
/// Devuelve dónde ha quedado.
#[cfg(not(windows))]
pub fn trash(path: &Path) -> Result<PathBuf, String> {
    let bin = dirs::home_dir().ok_or("sin carpeta personal")?.join(".Trash");
    std::fs::create_dir_all(&bin).map_err(|e| e.to_string())?;
    let name = path.file_name().ok_or("ruta no válida")?.to_string_lossy().into_owned();
    let mut to = bin.join(&name);
    let mut i = 2;
    while to.exists() {
        let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        to = match path.extension() {
            Some(e) if !path.is_dir() => bin.join(format!("{stem} {i}.{}", e.to_string_lossy())),
            _ => bin.join(format!("{stem} {i}")),
        };
        i += 1;
    }
    std::fs::rename(path, &to).map_err(|e| e.to_string())?;
    Ok(to)
}

/// "hace 5 min", "hace 3 h", "hace 2 días"…
pub fn ago(t: SystemTime) -> String {
    let s = SystemTime::now().duration_since(t).map(|d| d.as_secs()).unwrap_or(0);
    match s {
        0..=59 => "ahora mismo".into(),
        60..=3599 => format!("hace {} min", s / 60),
        3600..=86_399 => format!("hace {} h", s / 3600),
        86_400..=172_799 => "ayer".into(),
        _ => format!("hace {} días", s / 86_400),
    }
}

fn last_file() -> Option<PathBuf> {
    dirs::document_dir().map(|d| d.join("Pizarra").join("ultimo-proyecto.txt"))
}

/// Proyecto abierto la última vez (para reabrirlo al arrancar).
pub fn last_project() -> Option<PathBuf> {
    let p = PathBuf::from(std::fs::read_to_string(last_file()?).ok()?.trim());
    p.exists().then_some(p)
}

pub fn set_last_project(p: Option<&Path>) {
    if let Some(f) = last_file() {
        match p {
            Some(p) => {
                let _ = std::fs::write(f, p.to_string_lossy().as_bytes());
            }
            None => {
                let _ = std::fs::remove_file(f);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unique_and_sanitize() {
        let dir = std::env::temp_dir().join(format!("pizarra-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = unique(&dir, "Clase: tema/1", Some(EXT));
        assert_eq!(a.file_name().unwrap(), "Clase- tema-1.pizarra");
        std::fs::write(&a, "{\"layout\":{\"A4\":{\"pages\":2,\"landscape\":true}},\"items\":[]}").unwrap();
        let b = unique(&dir, "Clase: tema/1", Some(EXT));
        assert_eq!(b.file_name().unwrap(), "Clase- tema-1 2.pizarra");
        let l = list(&dir);
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].layout, Some(Layout::A4 { pages: 1, landscape: true }));
        let r = rename(&a, "Nuevo nombre").unwrap();
        assert!(r.ends_with("Nuevo nombre.pizarra") && r.exists() && !a.exists());
        let sub = create_folder(&dir, "Sub").unwrap();
        let m = move_to(&r, &sub).unwrap();
        assert!(m.starts_with(&sub) && m.exists());
        assert!(move_to(&sub, &sub).is_err());
        // Un proyecto sobre PDF se reconoce por el principio del archivo.
        let doc = crate::model::Doc { layout: Layout::Pdf { pages: 7 }, ..Default::default() };
        std::fs::write(dir.join("Apuntes.pizarra"), serde_json::to_vec(&doc).unwrap()).unwrap();
        let pdf = list(&dir).into_iter().find(|e| e.name == "Apuntes").unwrap();
        assert_eq!(pdf.layout, Some(Layout::Pdf { pages: 1 }));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn windows_names_are_stricter() {
        // En macOS solo molestan `/`, `:` y `\`.
        assert_eq!(sanitize_for("¿Qué es un *zero-day*?", false), "¿Qué es un *zero-day*?");
        assert_eq!(sanitize_for("¿Qué es un *zero-day*?", true), "¿Qué es un -zero-day--");
        assert_eq!(sanitize_for("a<b>c|d\"e", true), "a-b-c-d-e");
        // Windows no admite nombres acabados en punto o espacio…
        assert_eq!(sanitize_for("Tema 1. ", true), "Tema 1");
        assert_eq!(sanitize_for("Tema 1.", false), "Tema 1.");
        // …ni los de sus dispositivos antiguos.
        assert_eq!(sanitize_for("CON", true), "CON-");
        assert_eq!(sanitize_for("com1", true), "com1-");
        assert_eq!(sanitize_for("Consola", true), "Consola");
        assert_eq!(sanitize_for("...", true), "Sin título");
    }

    #[test]
    fn display_always_uses_forward_slashes() {
        let sub = root().join("Clase").join("Tema 1");
        assert_eq!(display(&sub), "Proyectos/Clase/Tema 1");
        assert_eq!(display(&root()), "Proyectos");
    }
}
