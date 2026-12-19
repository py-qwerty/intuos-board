//! **Esquema**: el lenguaje con el que la IA describe un diagrama, y su
//! compilador a elementos de la pizarra.
//!
//! Se inspira en el diagrama de flujo de Mermaid, pero es más pequeño y
//! cada elemento dice qué trazos a mano sustituye (`@ s3 s5-s7`): así las
//! medidas no las inventa la IA, salen de lo que se dibujó.
//!
//! ```text
//! # comentario
//! web = icono("Servidor", "Servidor web de la tienda") @ s0-s3
//! bd  = cilindro("Clientes y pedidos") @ s4 s5
//! dmz = zona("DMZ") @ s6
//! web -> bd : "consulta los pedidos" @ s7
//! web -.-> n12 : "copia nocturna"            # n12 = figura que ya existía
//! texto("La tienda guarda…") @ s8-s12
//! triangulo() @ s13
//! tinta s14 s15                              # se quedan como están
//! ```
//!
//! El compilador (`compile`) hace todo el trabajo de comprobar: sintaxis,
//! nombres, iconos, trazos repetidos o inventados, relaciones entre figuras
//! que existen, y que cada texto quepa donde va sin salirse ni pisar nada.
//! Devuelve los elementos listos para añadir, los errores (con línea y una
//! pista para arreglarlos) y un informe legible de lo que se va a crear.
//! La IA lo usa como herramienta y corrige hasta que no quedan errores.
//!
//! Documentación completa: `docs/esquema.md`.

use crate::edges::{Cap, Edge, End, Route};
use crate::icons::{self, IconKind};
use crate::model::{Item, Stroke, TextBox};
use crate::nodes::{Node, NodeKind, wrap_text};
use crate::shapes::{self, Mods, ShapeKind};
use eframe::egui::{Pos2, Rect, pos2, vec2};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;

// ===================================================================== contexto

/// Lo que el compilador necesita saber del dibujo. Se prepara una vez
/// (`cleanup::prepare`) y se puede compilar contra él tantas veces como
/// haga falta, también desde otro hilo.
#[derive(Clone)]
pub struct Context {
    /// Trazos a mano, en el orden de su número (`s0`, `s1`…).
    pub strokes: Vec<Stroke>,
    /// De mundo a imagen: `px = (mundo - origin) * scale`. Los informes y la
    /// IA hablan en píxeles de la imagen.
    pub origin: Pos2,
    pub scale: f32,
    /// Límite que nada puede rebasar (la zona elegida, recortada a la página).
    pub bounds: Rect,
    /// Figuras que ya existían (se nombran `n<id>`).
    pub existing: Vec<Node>,
    /// Otras cosas de la zona que no se tocan (textos, imágenes, figuras…):
    /// un texto nuevo no puede pisarlas.
    pub obstacles: Vec<Rect>,
    /// Primer identificador libre del documento.
    pub next_id: u64,
    /// Color por defecto (el de la barra) para lo que no sale de un trazo.
    pub color: [u8; 4],
    /// Cuánto mide un píxel de pantalla en el mundo (formas generadas).
    pub px: f32,
}

/// Copia del contexto para el registro (`contexto.json`): con ella se puede
/// volver a compilar un programa sin llamar a la IA.
#[derive(Serialize, Deserialize)]
pub struct SavedContext {
    pub strokes: Vec<Stroke>,
    pub origin: [f32; 2],
    pub scale: f32,
    pub bounds: [f32; 4],
    pub existing: Vec<Node>,
    pub obstacles: Vec<[f32; 4]>,
    pub next_id: u64,
    pub color: [u8; 4],
    pub px: f32,
}

fn rect4(r: Rect) -> [f32; 4] {
    [r.min.x, r.min.y, r.max.x, r.max.y]
}
fn from4(r: [f32; 4]) -> Rect {
    Rect::from_min_max(pos2(r[0], r[1]), pos2(r[2], r[3]))
}

impl From<&Context> for SavedContext {
    fn from(c: &Context) -> Self {
        SavedContext {
            strokes: c.strokes.clone(),
            origin: [c.origin.x, c.origin.y],
            scale: c.scale,
            bounds: rect4(c.bounds),
            existing: c.existing.clone(),
            obstacles: c.obstacles.iter().map(|r| rect4(*r)).collect(),
            next_id: c.next_id,
            color: c.color,
            px: c.px,
        }
    }
}

impl From<SavedContext> for Context {
    fn from(c: SavedContext) -> Self {
        Context {
            strokes: c.strokes,
            origin: pos2(c.origin[0], c.origin[1]),
            scale: c.scale,
            bounds: from4(c.bounds),
            existing: c.existing,
            obstacles: c.obstacles.into_iter().map(from4).collect(),
            next_id: c.next_id,
            color: c.color,
            px: c.px,
        }
    }
}

impl Context {
    fn img(&self, p: Pos2) -> Pos2 {
        ((p - self.origin) * self.scale).to_pos2()
    }
    fn img_rect(&self, r: Rect) -> String {
        let (a, b) = (self.img(r.min), self.img(r.max));
        format!("[{:.0},{:.0} {:.0}×{:.0}]", a.x, a.y, b.x - a.x, b.y - a.y)
    }
}

// ===================================================================== diagnósticos

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Diag {
    /// Línea (desde 1; 0 = todo el programa).
    pub line: usize,
    pub severity: Severity,
    pub msg: String,
}

// ===================================================================== léxico

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Ident(String),
    Str(String),
    Arrow(Arrow),
    Sym(char),
}

/// Las flechas del lenguaje.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Arrow {
    pub start: bool,
    pub end: bool,
    pub dashed: bool,
}

/// Flechas por orden de longitud (gana la más larga).
const ARROWS: [(&str, Arrow); 9] = [
    ("<-.->", Arrow { start: true, end: true, dashed: true }),
    ("<-.-", Arrow { start: true, end: false, dashed: true }),
    ("-.->", Arrow { start: false, end: true, dashed: true }),
    ("<->", Arrow { start: true, end: true, dashed: false }),
    ("-.-", Arrow { start: false, end: false, dashed: true }),
    ("->", Arrow { start: false, end: true, dashed: false }),
    ("<-", Arrow { start: true, end: false, dashed: false }),
    ("--", Arrow { start: false, end: false, dashed: false }),
    ("→", Arrow { start: false, end: true, dashed: false }),
];

/// Parte una línea en piezas. Los comentarios (`#`) se ignoran.
fn lex(line: &str) -> Result<Vec<Tok>, String> {
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    let mut out = Vec::new();
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c == '#' {
            break;
        }
        if c == '"' || c == '“' || c == '”' {
            let mut s = String::new();
            i += 1;
            loop {
                let Some(&c) = chars.get(i) else { return Err("falta cerrar las comillas \"".into()) };
                i += 1;
                match c {
                    '"' | '”' | '“' => break,
                    '\\' => {
                        match chars.get(i) {
                            Some('n') => s.push('\n'),
                            Some(&o) => s.push(o),
                            None => return Err("«\\» al final de la línea".into()),
                        }
                        i += 1;
                    }
                    c => s.push(c),
                }
            }
            out.push(Tok::Str(s));
            continue;
        }
        let rest: String = chars[i..].iter().collect();
        if let Some((txt, a)) = ARROWS.iter().find(|(t, _)| rest.starts_with(t)) {
            out.push(Tok::Arrow(*a));
            i += txt.chars().count();
            continue;
        }
        if c.is_alphanumeric() || c == '_' {
            let mut s = String::new();
            while let Some(&c) = chars.get(i).filter(|c| c.is_alphanumeric() || **c == '_') {
                s.push(c);
                i += 1;
            }
            out.push(Tok::Ident(s));
            continue;
        }
        if "=(),@:-;[]?".contains(c) {
            out.push(Tok::Sym(c));
            i += 1;
            continue;
        }
        return Err(format!("carácter inesperado «{c}»"));
    }
    Ok(out)
}

// ===================================================================== sintaxis

#[derive(Clone, Debug, PartialEq)]
enum Stmt {
    /// `id = forma("…", …) @ trazos`
    Node { id: String, shape: String, args: Vec<String>, strokes: Vec<usize> },
    /// `texto("…") @ trazos`
    Text { content: String, strokes: Vec<usize> },
    /// `triangulo() @ trazos`
    Shape { kind: String, strokes: Vec<usize> },
    /// `a -> b : "…" @ trazos codo`
    Edge { from: String, to: String, arrow: Arrow, label: String, inferred: bool, strokes: Vec<usize>, route: Option<String> },
    /// `tinta trazos`
    Ink { strokes: Vec<usize> },
}

struct P {
    toks: Vec<Tok>,
    i: usize,
}

impl P {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.i)
    }
    fn next(&mut self) -> Option<Tok> {
        let t = self.toks.get(self.i).cloned();
        self.i += 1;
        t
    }
    fn eat(&mut self, c: char) -> bool {
        if self.peek() == Some(&Tok::Sym(c)) {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn expect(&mut self, c: char, what: &str) -> Result<(), String> {
        if self.eat(c) { Ok(()) } else { Err(format!("se esperaba «{c}» {what}{}", self.found())) }
    }
    fn found(&self) -> String {
        match self.peek() {
            None => ", pero la línea se acaba".into(),
            Some(Tok::Ident(s)) => format!(", pero hay «{s}»"),
            Some(Tok::Str(s)) => format!(", pero hay el texto \"{s}\""),
            Some(Tok::Arrow(_)) => ", pero hay una flecha".into(),
            Some(Tok::Sym(c)) => format!(", pero hay «{c}»"),
        }
    }
    fn ident(&mut self, what: &str) -> Result<String, String> {
        match self.peek() {
            Some(Tok::Ident(s)) => {
                let s = s.clone();
                self.i += 1;
                Ok(s)
            }
            _ => Err(format!("se esperaba {what}{}", self.found())),
        }
    }
    /// `s3`, `s3-s7`, separados por espacios o comas.
    fn strokes(&mut self) -> Result<Vec<usize>, String> {
        let mut out = Vec::new();
        while let Some(Tok::Ident(s)) = self.peek() {
            let Some(a) = stroke_num(s) else { break };
            self.i += 1;
            if self.eat('-') {
                let b = match self.next() {
                    Some(Tok::Ident(s)) => stroke_num(&s).ok_or_else(|| format!("rango de trazos mal escrito: «s{a}-{s}» (se escribe s{a}-s9)"))?,
                    _ => return Err(format!("rango de trazos sin final: «s{a}-» (se escribe s{a}-s9)")),
                };
                if b < a {
                    return Err(format!("rango de trazos al revés: s{a}-s{b}"));
                }
                if b - a > 500 {
                    return Err(format!("rango de trazos enorme: s{a}-s{b}"));
                }
                out.extend(a..=b);
            } else {
                out.push(a);
            }
            self.eat(',');
        }
        if out.is_empty() {
            return Err(format!("se esperaban trazos (s3, s4-s9…){}", self.found()));
        }
        Ok(out)
    }
    fn args(&mut self) -> Result<Vec<String>, String> {
        self.expect('(', "tras el nombre de la forma")?;
        let mut out = Vec::new();
        if self.eat(')') {
            return Ok(out);
        }
        loop {
            match self.next() {
                Some(Tok::Str(s)) => out.push(s),
                _ => {
                    self.i -= 1;
                    return Err(format!("los argumentos van entre comillas: (\"…\"){}", self.found()));
                }
            }
            if self.eat(')') {
                return Ok(out);
            }
            self.expect(',', "entre argumentos")?;
        }
    }
    fn at_strokes(&mut self) -> Result<Vec<usize>, String> {
        if self.eat('@') { self.strokes() } else { Ok(Vec::new()) }
    }
    fn end(&self) -> Result<(), String> {
        match self.peek() {
            None => Ok(()),
            Some(_) => Err(format!("sobra algo al final de la línea{}", self.found())),
        }
    }
}

fn stroke_num(s: &str) -> Option<usize> {
    s.strip_prefix('s').filter(|d| !d.is_empty() && d.chars().all(|c| c.is_ascii_digit())).and_then(|d| d.parse().ok())
}

fn existing_ref(s: &str) -> Option<u64> {
    s.strip_prefix('n').filter(|d| !d.is_empty() && d.chars().all(|c| c.is_ascii_digit())).and_then(|d| d.parse().ok())
}

fn parse_stmt(toks: Vec<Tok>) -> Result<Stmt, String> {
    let mut p = P { toks, i: 0 };
    let first = p.ident("un nombre, «texto(…)», una forma o una relación (a -> b)")?;
    let st = match p.peek() {
        Some(Tok::Sym('=')) => {
            p.i += 1;
            let shape = p.ident("una forma tras «=» (caja, cilindro, icono…)")?;
            let args = p.args()?;
            let strokes = p.at_strokes()?;
            Stmt::Node { id: first, shape, args, strokes }
        }
        Some(Tok::Arrow(a)) => {
            let arrow = *a;
            p.i += 1;
            let to = p.ident("el nombre de la figura de destino tras la flecha")?;
            let mut label = String::new();
            let mut inferred = false;
            if p.eat(':') {
                inferred = p.eat('?');
                match p.next() {
                    Some(Tok::Str(s)) => label = s,
                    _ => {
                        p.i -= 1;
                        return Err(format!("tras «:» va la etiqueta entre comillas{}", p.found()));
                    }
                }
            }
            let strokes = p.at_strokes()?;
            let route = match p.peek() {
                Some(Tok::Ident(s)) => {
                    let s = s.clone();
                    p.i += 1;
                    Some(s)
                }
                _ => None,
            };
            Stmt::Edge { from: first, to, arrow, label, inferred, strokes, route }
        }
        Some(Tok::Sym('(')) => {
            let args = p.args()?;
            let strokes = p.at_strokes()?;
            if norm(&first) == "texto" {
                if args.len() != 1 {
                    return Err("texto(…) lleva un solo argumento: el contenido".into());
                }
                Stmt::Text { content: args.into_iter().next().unwrap_or_default(), strokes }
            } else {
                if !args.is_empty() {
                    return Err(format!("{first}() no lleva argumentos"));
                }
                Stmt::Shape { kind: first, strokes }
            }
        }
        _ if norm(&first) == "tinta" => Stmt::Ink { strokes: p.strokes()? },
        _ => return Err(format!("tras «{first}» se esperaba «=», una flecha (->) o «(»{}", p.found())),
    };
    p.end()?;
    Ok(st)
}

/// Programa leído: sentencias con su línea, y errores de sintaxis.
fn parse(src: &str) -> (Vec<(usize, Stmt)>, Vec<Diag>) {
    let mut out = Vec::new();
    let mut diags = Vec::new();
    for (n, raw) in src.lines().enumerate() {
        for part in split_statements(raw) {
            let toks = match lex(&part) {
                Ok(t) => t,
                Err(e) => {
                    diags.push(Diag { line: n + 1, severity: Severity::Error, msg: e });
                    continue;
                }
            };
            if toks.is_empty() {
                continue;
            }
            match parse_stmt(toks) {
                Ok(s) => out.push((n + 1, s)),
                Err(e) => diags.push(Diag { line: n + 1, severity: Severity::Error, msg: e }),
            }
        }
    }
    (out, diags)
}

/// Separa por `;` fuera de las comillas.
fn split_statements(line: &str) -> Vec<String> {
    let mut parts = vec![String::new()];
    let mut quoted = false;
    let mut escaped = false;
    for c in line.chars() {
        if quoted {
            parts.last_mut().unwrap().push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' || c == '”' {
                quoted = false;
            }
        } else if c == '#' {
            break;
        } else if c == ';' {
            parts.push(String::new());
        } else {
            if c == '"' || c == '“' {
                quoted = true;
            }
            parts.last_mut().unwrap().push(c);
        }
    }
    parts
}

// ===================================================================== vocabulario

/// Sin mayúsculas ni tildes.
pub fn norm(s: &str) -> String {
    s.trim()
        .to_lowercase()
        .chars()
        .map(|c| match c {
            'á' | 'à' => 'a',
            'é' | 'è' => 'e',
            'í' => 'i',
            'ó' => 'o',
            'ú' | 'ü' => 'u',
            c => c,
        })
        .collect()
}

/// Formas de figura (con sinónimos). `None` = icono (se elige aparte).
fn node_kind(shape: &str) -> Option<Option<NodeKind>> {
    Some(Some(match norm(shape).as_str() {
        "caja" | "rect" | "rectangulo" | "cuadrado" | "box" => NodeKind::Rect,
        "redondeada" | "caja_redondeada" | "round_rect" => NodeKind::RoundRect,
        "elipse" | "circulo" | "ovalo" | "ellipse" | "circle" => NodeKind::Ellipse,
        "rombo" | "decision" | "diamond" => NodeKind::Diamond,
        "cilindro" | "cylinder" => NodeKind::Cylinder,
        "documento" | "document" => NodeKind::Document,
        "nota" | "postit" | "note" => NodeKind::Note,
        "nube" | "cloud" => NodeKind::Cloud,
        "zona" | "grupo" | "zone" | "group" => NodeKind::Zone,
        "icono" | "icon" => return Some(None),
        _ => return None,
    }))
}

const NODE_SHAPES: &str = "caja, redondeada, elipse, rombo, cilindro, documento, nota, nube, zona, icono";
const FREE_SHAPES: &str = "triangulo, hexagono, estrella";

fn free_shape(s: &str) -> Option<ShapeKind> {
    Some(match norm(s).as_str() {
        "triangulo" | "triangle" => ShapeKind::Triangle,
        "hexagono" | "hexagon" => ShapeKind::Hexagon,
        "estrella" | "star" => ShapeKind::Star,
        _ => return None,
    })
}

/// Icono de la biblioteca por nombre o palabra clave («BD», «database»…).
pub fn find_icon(name: &str) -> Option<IconKind> {
    let want = norm(name);
    if want.is_empty() {
        return None;
    }
    let cat = icons::catalog();
    cat.iter().find(|i| norm(i.name) == want).or_else(|| cat.iter().find(|i| i.keywords.iter().any(|k| norm(k) == want))).map(|i| i.kind)
}

/// Los iconos más parecidos a `name` (para sugerir en un error).
fn similar_icons(name: &str) -> Vec<&'static str> {
    let want = norm(name);
    let mut scored: Vec<(usize, &'static str)> = icons::catalog()
        .iter()
        .map(|i| {
            let best = std::iter::once(i.name).chain(i.keywords.iter().copied()).map(|k| levenshtein(&norm(k), &want)).min().unwrap_or(usize::MAX);
            (best, i.name)
        })
        .collect();
    scored.sort();
    scored.into_iter().take(4).map(|(_, n)| n).collect()
}

fn similar<'a>(name: &str, options: impl Iterator<Item = &'a String>) -> Option<&'a String> {
    options.map(|o| (levenshtein(o, name), o)).filter(|(d, _)| *d <= 2).min().map(|(_, o)| o)
}

fn levenshtein(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + usize::from(a[i - 1] != b[j - 1]));
        }
        prev = cur;
    }
    prev[b.len()]
}

// ===================================================================== medidas

/// Ancho de un carácter (la misma estimación que usa el resto de la app).
pub const CHAR_W: f32 = 0.55;
/// Alto de línea de un texto suelto.
pub const LINE_H: f32 = 1.3;
/// Alto de línea de la etiqueta de una figura.
const NODE_LINE_H: f32 = 1.25;
/// Etiqueta de una relación: una línea corta.
pub const EDGE_LABEL_MAX: usize = 40;
/// Separación que se deja entre un texto y lo que tenga debajo.
const GAP: f32 = 8.0;

fn measure(size: f32) -> impl Fn(&str) -> f32 {
    move |s: &str| s.chars().count() as f32 * size * CHAR_W
}

fn stroke_box(s: &Stroke) -> Rect {
    Rect::from_points(&s.points.iter().map(|p| pos2(p.x, p.y)).collect::<Vec<_>>())
}

fn avg_width(s: &Stroke) -> f32 {
    if s.points.is_empty() { 2.0 } else { s.points.iter().map(|p| p.w).sum::<f32>() / s.points.len() as f32 }
}

fn opaque(c: [u8; 4]) -> [u8; 4] {
    [c[0], c[1], c[2], 255]
}

// ===================================================================== compilar

/// Resultado de compilar.
pub struct Output {
    /// Elementos nuevos, listos para añadir al documento.
    pub items: Vec<Item>,
    /// Trazos (`s<n>`) que se sustituyen.
    pub consumed: BTreeSet<usize>,
    /// Siguiente identificador libre tras crear los elementos.
    pub next_id: u64,
    pub diags: Vec<Diag>,
    /// Qué se va a crear, en palabras (para la IA y para depurar).
    pub report: String,
    pub counts: Counts,
}

#[derive(Default, Debug, PartialEq, Clone, Copy)]
pub struct Counts {
    pub nodes: usize,
    pub edges: usize,
    pub texts: usize,
    pub shapes: usize,
}

impl Output {
    pub fn errors(&self) -> usize {
        self.diags.iter().filter(|d| d.severity == Severity::Error).count()
    }

    /// Lo que se le devuelve a la IA tras cada compilación.
    pub fn feedback(&self) -> String {
        let e = self.errors();
        let w = self.diags.len() - e;
        let mut s = if e == 0 && w == 0 {
            "✅ Compila sin errores (0 avisos).\n".to_owned()
        } else if e == 0 {
            format!("✅ Compila sin errores ({w} aviso{}). Si el informe es lo que querías, termina respondiendo LISTO.\n", if w == 1 { "" } else { "s" })
        } else {
            format!(
                "❌ {e} error{} y {w} aviso{}: corrígelos y vuelve a compilar el programa ENTERO.\n",
                if e == 1 { "" } else { "es" },
                if w == 1 { "" } else { "s" }
            )
        };
        for d in &self.diags {
            let tag = if d.severity == Severity::Error { "error" } else { "aviso" };
            if d.line == 0 {
                let _ = writeln!(s, "- {tag}: {}", d.msg);
            } else {
                let _ = writeln!(s, "- línea {}, {tag}: {}", d.line, d.msg);
            }
        }
        s.push_str("\nInforme (coordenadas en píxeles de la imagen):\n");
        s.push_str(&self.report);
        s
    }
}

/// Una figura ya colocada (nueva o existente), para los informes.
struct Placed {
    name: String,
}

pub fn compile(src: &str, ctx: &Context) -> Output {
    let (stmts, mut diags) = parse(src);
    macro_rules! err {
        ($l:expr, $m:expr) => {
            diags.push(Diag { line: $l, severity: Severity::Error, msg: $m })
        };
    }
    let mut out_items: Vec<Item> = Vec::new();
    let mut next_id = ctx.next_id;
    let mut counts = Counts::default();
    let mut report = String::new();
    let n_strokes = ctx.strokes.len();

    if stmts.is_empty() && diags.is_empty() {
        err!(0, "el programa está vacío: describe al menos un elemento".into());
    }

    // --- Trazos: que existan y que nadie los use dos veces.
    let mut owner: HashMap<usize, usize> = HashMap::new();
    let mut consumed: BTreeSet<usize> = BTreeSet::new();
    let mut ink: BTreeSet<usize> = BTreeSet::new();
    for (line, st) in &stmts {
        let ks = match st {
            Stmt::Node { strokes, .. } | Stmt::Text { strokes, .. } | Stmt::Shape { strokes, .. } | Stmt::Edge { strokes, .. } | Stmt::Ink { strokes } => {
                strokes
            }
        };
        for &k in ks {
            if k >= n_strokes {
                err!(*line, format!("el trazo s{k} no existe (hay s0…s{})", n_strokes.saturating_sub(1)));
                continue;
            }
            if let Some(&prev) = owner.get(&k) {
                if prev != *line {
                    err!(*line, format!("el trazo s{k} ya lo usa la línea {prev}: cada trazo pertenece a un solo elemento"));
                }
                continue;
            }
            owner.insert(k, *line);
            if matches!(st, Stmt::Ink { .. }) {
                ink.insert(k);
            } else {
                consumed.insert(k);
            }
        }
    }
    let valid = |ks: &[usize]| -> Vec<usize> { ks.iter().copied().filter(|&k| k < n_strokes).collect() };
    let union = |ks: &[usize]| -> Option<Rect> {
        let mut b = Rect::NOTHING;
        for &k in ks {
            b = b.union(stroke_box(&ctx.strokes[k]));
        }
        b.is_finite().then_some(b)
    };
    let color_of = |ks: &[usize]| ks.first().map_or(ctx.color, |&k| opaque(ctx.strokes[k].color));

    // --- Nombres.
    let mut ids: HashMap<String, (usize, u64)> = HashMap::new(); // nombre → (línea, id del nodo)
    let mut placed: HashMap<u64, Placed> = HashMap::new();
    for n in &ctx.existing {
        let name = if n.text.trim().is_empty() { format!("n{}", n.id) } else { format!("n{} «{}»", n.id, n.text.trim()) };
        placed.insert(n.id, Placed { name });
    }
    // Lo que ya ocupa sitio (para que los textos no lo pisen).
    let mut taken: Vec<(String, Rect)> = ctx.existing.iter().map(|n| (format!("n{}", n.id), n.bounds())).collect();
    taken.extend(ctx.obstacles.iter().map(|r| ("otro elemento de la pizarra".to_owned(), *r)));

    // --- Figuras.
    let mut node_lines: Vec<String> = Vec::new();
    for (line, st) in &stmts {
        let Stmt::Node { id, shape, args, strokes } = st else { continue };
        let line = *line;
        if stroke_num(id).is_some() || existing_ref(id).is_some() {
            err!(line, format!("«{id}» no vale como nombre: s<número> son trazos y n<número> figuras que ya existían"));
            continue;
        }
        if let Some((prev, _)) = ids.get(id) {
            err!(line, format!("el nombre «{id}» ya se usó en la línea {prev}"));
            continue;
        }
        let Some(kind) = node_kind(shape) else {
            let hint = if free_shape(shape).is_some() {
                format!(" («{shape}» es una forma suelta: se escribe {shape}() @ trazos, sin nombre)")
            } else {
                String::new()
            };
            err!(line, format!("forma desconocida «{shape}». Formas de figura: {NODE_SHAPES}{hint}"));
            continue;
        };
        let (kind, label) = match kind {
            Some(k) => {
                if args.len() > 1 {
                    err!(line, format!("{shape}(…) lleva un solo argumento: la etiqueta"));
                    continue;
                }
                (k, args.first().cloned().unwrap_or_default())
            }
            None => {
                if args.len() != 2 {
                    err!(line, "icono lleva dos argumentos: icono(\"Nombre del icono\", \"etiqueta descriptiva\")".into());
                    continue;
                }
                match find_icon(&args[0]) {
                    Some(k) => (NodeKind::Icon(k), args[1].clone()),
                    None => {
                        err!(line, format!("no hay ningún icono «{}» en la biblioteca. Parecidos: {}", args[0], similar_icons(&args[0]).join(", ")));
                        continue;
                    }
                }
            }
        };
        let ks = valid(strokes);
        let Some(u) = union(&ks) else {
            err!(line, format!("«{id}» necesita los trazos que sustituye: … @ s3 s4"));
            continue;
        };
        // ¿Se dibujó el contorno? (un trazo que ocupa casi toda la caja)
        let shape = outline_of(&ks, u, ctx);
        let outline_color = shape.color.unwrap_or_else(|| color_of(&ks));
        // Tamaño de la letra escrita a mano (lo que no es contorno).
        let hand = letter_size(&shape.label, ctx);
        let rect = match (kind, shape.rect) {
            (NodeKind::Icon(_), Some(r)) => {
                // Se dibujó un contorno: el icono, cuadrado, cabe dentro de él
                // (si se dibujó una caja alargada no se sale por arriba).
                let side = r.width().min(r.height()).clamp(40.0, 260.0);
                Rect::from_center_size(r.center(), vec2(side, side))
            }
            (NodeKind::Icon(_), None) => {
                // Solo se escribió su nombre («BD», «Internet»): crece con el
                // tamaño de la letra, no con lo larga que sea la palabra.
                let side = hand.map_or(72.0, |h| h * 1.4).clamp(56.0, 180.0);
                Rect::from_center_size(u.center(), vec2(side, side))
            }
            (NodeKind::Zone, None) => {
                err!(line, format!("la zona «{id}» necesita el trazo de su borde; si solo se escribió el nombre, usa caja(…) o texto(…)"));
                continue;
            }
            (_, Some(r)) => r,
            (_, None) => {
                // Solo se escribió el nombre: caja alrededor, con aire.
                let pad = hand.map_or(14.0, |h| h * 0.5).clamp(10.0, 24.0);
                let r = u.expand2(vec2(pad * 1.3, pad));
                Rect::from_center_size(r.center(), r.size().max(vec2(110.0, 56.0)))
            }
        };
        if label.trim().is_empty() && !matches!(kind, NodeKind::Zone) {
            diags.push(Diag { line, severity: Severity::Warning, msg: format!("«{id}» no tiene etiqueta: ponle un texto descriptivo") });
        }
        let node_id = next_id + 1;
        next_id += 1;
        let mut node = Node::new(node_id, kind, rect.center(), outline_color);
        node.set_rect(rect);
        node.text = label.trim().to_owned();
        // La etiqueta, del tamaño de lo escrito (luego se reduce si no cabe).
        if let NodeKind::Icon(_) = kind {
            node.text_size = (13.0 * rect.width() / 72.0).clamp(12.0, 30.0);
        } else if let Some(h) = hand {
            // Una etiqueta no pasa de 32: si se escribió enorme, la figura
            // ya lo dice.
            node.text_size = h.clamp(12.0, 32.0);
        }
        // La etiqueta tiene que caber: se prueba a reducir la letra.
        if !node.text.is_empty() {
            match fit_node_label(&mut node) {
                Ok(()) => {}
                Err(budget) => {
                    err!(
                        line,
                        format!(
                            "la etiqueta de «{id}» no cabe en la figura ({} caracteres); acórtala a unos {budget} o usa texto(…) aparte para la descripción larga",
                            node.text.chars().count()
                        )
                    );
                    continue;
                }
            }
        }
        if !ctx.bounds.contains_rect(rect) {
            diags.push(Diag { line, severity: Severity::Warning, msg: format!("«{id}» se sale de la zona elegida") });
        }
        let kind_name = match kind {
            NodeKind::Icon(k) => format!("icono {}", icons::catalog().iter().find(|i| i.kind == k).map_or("?", |i| i.name)),
            k => format!("{k:?}").to_lowercase(),
        };
        node_lines.push(format!("  {id}: {kind_name} «{}» en {} (letra {:.0})", node.text, ctx.img_rect(rect), node.text_size));
        ids.insert(id.clone(), (line, node_id));
        placed.insert(node_id, Placed { name: format!("{id} «{}»", node.text) });
        taken.push((id.clone(), node.bounds()));
        out_items.push(Item::Node(node));
        counts.nodes += 1;
    }

    // Figuras que se pisan (las zonas contienen a otras: esas no cuentan).
    let name_of: HashMap<u64, &String> = ids.iter().map(|(name, (_, id))| (*id, name)).collect();
    let new_nodes: Vec<(&String, &Node)> =
        out_items.iter().filter_map(|it| if let Item::Node(n) = it { name_of.get(&n.id).map(|name| (*name, n)) } else { None }).collect();
    for (i, (an, a)) in new_nodes.iter().enumerate() {
        for (bn, b) in &new_nodes[i + 1..] {
            if a.is_zone() || b.is_zone() {
                continue;
            }
            let inter = a.rect().intersect(b.rect());
            if inter.is_positive() && inter.area() > 0.15 * a.rect().area().min(b.rect().area()) {
                let (x, y) = if an < bn { (an, bn) } else { (bn, an) };
                diags.push(Diag { line: 0, severity: Severity::Warning, msg: format!("«{x}» y «{y}» se pisan: ¿son el mismo elemento o sobran trazos?") });
            }
        }
    }

    // --- Formas sueltas.
    for (line, st) in &stmts {
        let Stmt::Shape { kind, strokes } = st else { continue };
        let Some(sk) = free_shape(kind) else {
            let hint = if node_kind(kind).is_some() { format!(" («{kind}» es una figura: nombre = {kind}(\"etiqueta\") @ trazos)") } else { String::new() };
            err!(*line, format!("forma suelta desconocida «{kind}()». Formas sueltas: {FREE_SHAPES}{hint}"));
            continue;
        };
        let ks = valid(strokes);
        let Some(u) = union(&ks) else {
            err!(*line, format!("{kind}() necesita los trazos que sustituye: {kind}() @ s3"));
            continue;
        };
        let width = ks.iter().map(|&k| avg_width(&ctx.strokes[k])).sum::<f32>() / ks.len() as f32;
        let pts = shapes::shape_outline(sk, u.min, u.max, Mods::default(), width, ctx.px).dense(shapes::SPACING_PX * ctx.px);
        out_items.push(Item::Stroke(shapes::stroke_from(&pts, width, color_of(&ks), false)));
        taken.push((format!("{kind}()"), u));
        counts.shapes += 1;
    }

    // --- Textos: se colocan donde se escribieron, de arriba abajo, y no
    // pueden salirse de la zona ni pisar nada.
    let mut text_lines: Vec<String> = Vec::new();
    let mut texts: Vec<(usize, &String, Vec<usize>)> =
        stmts.iter().filter_map(|(line, st)| if let Stmt::Text { content, strokes } = st { Some((*line, content, valid(strokes))) } else { None }).collect();
    texts.sort_by(|a, b| {
        let ya = union(&a.2).map_or(0.0, |r| r.min.y);
        let yb = union(&b.2).map_or(0.0, |r| r.min.y);
        ya.total_cmp(&yb)
    });
    for (line, content, ks) in texts {
        let content = content.trim();
        if content.is_empty() {
            err!(line, "texto(\"\") vacío: escribe el contenido o usa «tinta» para dejar esos trazos".into());
            continue;
        }
        let Some(u) = union(&ks) else {
            err!(line, "texto(…) necesita los trazos que sustituye: texto(\"…\") @ s3-s8".into());
            continue;
        };
        match place_text(content, u, &ks, ctx, &taken) {
            Ok(t) => {
                let r = Rect::from_min_size(
                    pos2(t.pos[0], t.pos[1]),
                    vec2(
                        t.text.lines().map(|l| l.chars().count()).max().unwrap_or(0) as f32 * t.size * CHAR_W,
                        t.text.lines().count() as f32 * t.size * LINE_H,
                    ),
                );
                text_lines.push(format!(
                    "  texto línea {line}: {} líneas, {} caracteres, letra {:.0}, en {} — cabe",
                    t.text.lines().count(),
                    content.chars().count(),
                    t.size,
                    ctx.img_rect(r)
                ));
                taken.push((format!("el texto de la línea {line}"), r));
                out_items.push(Item::Text(TextBox { color: color_of(&ks), ..t }));
                counts.texts += 1;
            }
            Err(e) => err!(line, e),
        }
    }

    // --- Relaciones.
    let mut edge_lines: Vec<String> = Vec::new();
    // (línea, de, a) de cada relación creada, en orden.
    let mut edge_meta: Vec<(usize, String, String, bool)> = Vec::new();
    let mut seen_pairs: HashMap<(u64, u64), usize> = HashMap::new();
    for (line, st) in &stmts {
        let Stmt::Edge { from, to, arrow, label, inferred, strokes, route } = st else { continue };
        let line = *line;
        let resolve = |name: &str| -> Result<u64, String> {
            if let Some((_, id)) = ids.get(name) {
                return Ok(*id);
            }
            if let Some(id) = existing_ref(name) {
                return if ctx.existing.iter().any(|n| n.id == id) { Ok(id) } else { Err(format!("no hay ninguna figura n{id} en la zona")) };
            }
            let hint = similar(name, ids.keys()).map(|s| format!(" ¿Querías decir «{s}»?")).unwrap_or_default();
            Err(format!(
                "la relación usa «{name}», que no está definido.{hint} Define la figura antes (nombre = forma(…) @ trazos) o usa n<número> para una que ya existía"
            ))
        };
        let (a, b) = match (resolve(from), resolve(to)) {
            (Ok(a), Ok(b)) => (a, b),
            (Err(e), _) | (_, Err(e)) => {
                err!(line, e);
                continue;
            }
        };
        if a == b {
            err!(line, format!("«{from}» se relaciona consigo mismo: una relación une dos figuras distintas"));
            continue;
        }
        let label = label.trim().replace('\n', " ");
        if label.chars().count() > EDGE_LABEL_MAX {
            err!(
                line,
                format!(
                    "la etiqueta de la relación tiene {} caracteres y el máximo es {EDGE_LABEL_MAX} (una línea corta); resume o pon la explicación en un texto(…)",
                    label.chars().count()
                )
            );
            continue;
        }
        let route = match route.as_deref().map(norm).as_deref() {
            None | Some("recta") | Some("straight") => Route::Straight,
            Some("codo") | Some("orthogonal") => Route::Orthogonal,
            Some("curva") | Some("curved") => Route::Curved,
            Some(r) => {
                err!(line, format!("estilo de línea desconocido «{r}»: usa recta, codo o curva"));
                continue;
            }
        };
        let key = (a.min(b), a.max(b));
        if let Some(prev) = seen_pairs.insert(key, line) {
            diags.push(Diag { line, severity: Severity::Warning, msg: format!("ya hay otra relación entre {from} y {to} (línea {prev})") });
        }
        let ks = valid(strokes);
        next_id += 1;
        let mut e = Edge::new(next_id, End::Node { node: a, side: None }, End::Node { node: b, side: None }, color_of(&ks));
        e.route = route;
        e.start_cap = if arrow.start { Cap::Arrow } else { Cap::None };
        e.end_cap = if arrow.end { Cap::Arrow } else { Cap::None };
        e.dashed = arrow.dashed;
        e.label = label.clone();
        let sym = match (arrow.start, arrow.end) {
            (true, true) => "↔",
            (false, true) => "→",
            (true, false) => "←",
            (false, false) => "—",
        };
        let name = |id: u64| placed.get(&id).map_or_else(|| format!("#{id}"), |p| p.name.clone());
        edge_lines.push(format!(
            "  {from} {sym} {to}: «{label}»{}{} (une {} con {})",
            if arrow.dashed { ", discontinua" } else { "" },
            if ks.is_empty() { ", deducida (sin trazos)" } else { "" },
            name(a),
            name(b)
        ));
        out_items.push(Item::Edge(e));
        edge_meta.push((line, from.clone(), to.clone(), *inferred));
        counts.edges += 1;
    }

    // --- Etiquetas de las relaciones: tienen que caber en su línea sin
    // pisar figuras ni textos.
    {
        let mut world: Vec<Item> = out_items.clone();
        world.extend(ctx.existing.iter().cloned().map(Item::Node));
        let blockers: Vec<(String, Rect)> = world
            .iter()
            .flat_map(|it| match it {
                // La figura y, aparte, su etiqueta (la de un icono va debajo).
                Item::Node(n) if !n.is_zone() => {
                    let name = placed.get(&n.id).map_or_else(|| format!("n{}", n.id), |p| p.name.clone());
                    let mut v = vec![(name.clone(), n.rect())];
                    if !n.text.is_empty() {
                        v.push((format!("la etiqueta de {name}"), n.text_area().rect));
                    }
                    v
                }
                Item::Text(t) => vec![(format!("el texto «{}…»", t.text.chars().take(20).collect::<String>()), t.world_rect())],
                _ => Vec::new(),
            })
            .chain(ctx.obstacles.iter().map(|r| ("un texto que ya había".to_owned(), *r)))
            .collect();
        // Se prueba en el centro y, si pisa algo, deslizándola por la línea.
        let edge_ids: Vec<u64> = world.iter().filter_map(|it| if let Item::Edge(e) = it { Some(e.id) } else { None }).collect();
        let mut labels: Vec<Rect> = Vec::new();
        for (i, (eid, (line, from, to, inferred))) in edge_ids.iter().zip(&edge_meta).enumerate() {
            let Some(e) = world.iter().find_map(|it| if let Item::Edge(e) = it { (e.id == *eid).then(|| e.clone()) } else { None }) else { continue };
            let Some(r) = crate::edges::route(&e, &world) else { continue };
            let len: f32 = r.pts.windows(2).map(|w| (w[1] - w[0]).length()).sum();
            if e.label.is_empty() {
                if len > 120.0 {
                    diags.push(Diag {
                        line: *line,
                        severity: Severity::Warning,
                        msg: format!("la relación {from} → {to} no tiene etiqueta: añade una descripción breve"),
                    });
                }
                continue;
            }
            let per_char = e.label_size * 0.55;
            let fits = ((len - 24.0) / per_char).floor().max(0.0) as usize;
            let mut first_hit: Option<String> = None;
            let mut found: Option<(f32, Rect)> = None;
            for t in [0.5, 0.4, 0.6, 0.3, 0.7, 0.22, 0.78] {
                let mut probe = e.clone();
                probe.label_t = t;
                let Some(lr) = crate::edges::label_rect(&probe, &r) else { break };
                // Que no se salga de la línea por los extremos.
                let along = len * t.min(1.0 - t);
                let hit = blockers
                    .iter()
                    .find(|(_, b)| b.shrink(1.0).intersects(lr))
                    .map(|(n, _)| n.clone())
                    .or_else(|| labels.iter().any(|l| l.intersects(lr)).then(|| "la etiqueta de otra relación".to_owned()));
                if lr.width() / 2.0 + 8.0 > along && hit.is_none() {
                    first_hit.get_or_insert_with(|| format!("no cabe en la línea ({:.0} px de largo)", len * ctx.scale));
                    continue;
                }
                match hit {
                    Some(h) => {
                        first_hit.get_or_insert(format!("pisa a {h}"));
                    }
                    None => {
                        found = Some((t, lr));
                        break;
                    }
                }
            }
            match found {
                Some((t, lr)) => {
                    labels.push(lr);
                    for it in out_items.iter_mut().chain(world.iter_mut()) {
                        if let Item::Edge(x) = it {
                            if x.id == *eid {
                                x.label_t = t;
                            }
                        }
                    }
                }
                None if *inferred => {
                    // Solo se puede omitir texto generado, nunca el transcrito.
                    for it in &mut out_items {
                        if let Item::Edge(x) = it {
                            if x.id == *eid {
                                x.label.clear();
                            }
                        }
                    }
                    edge_lines[i] = edge_lines[i].replacen(&format!("«{}»", e.label), "(etiqueta deducida omitida por espacio)", 1);
                }
                None => {
                    let why = first_hit.unwrap_or_default();
                    let fix = if fits >= 4 {
                        format!("acórtala a {fits} caracteres como mucho")
                    } else {
                        "la línea es muy corta: déjala vacía (\"\")".to_owned()
                    };
                    err!(*line, format!("la etiqueta «{}» de {from} → {to} {why}: {fix}, o pon la explicación en un texto(…)", e.label));
                }
            }
        }
    }

    // --- Informe.
    let _ = writeln!(report, "Figuras ({}):", counts.nodes);
    for l in &node_lines {
        let _ = writeln!(report, "{l}");
    }
    let _ = writeln!(report, "Relaciones ({}):", counts.edges);
    for l in &edge_lines {
        let _ = writeln!(report, "{l}");
    }
    let _ = writeln!(report, "Textos ({}):", counts.texts);
    for l in &text_lines {
        let _ = writeln!(report, "{l}");
    }
    if counts.shapes > 0 {
        let _ = writeln!(report, "Formas sueltas: {}", counts.shapes);
    }
    // Lo que ninguna sentencia menciona se queda como tinta: se avisa para
    // que la IA confirme que es a propósito (con «tinta …»).
    let unused: Vec<String> = (0..n_strokes).filter(|k| !owner.contains_key(k)).map(|k| format!("s{k}")).collect();
    if !unused.is_empty() {
        let _ = writeln!(report, "Trazos sin usar (se quedan como tinta): {}", unused.join(" "));
        diags.push(Diag {
            line: 0,
            severity: Severity::Warning,
            msg: format!(
                "{} trazo{} sin usar ({}): conviértelos o márcalos con «tinta …» si deben quedarse",
                unused.len(),
                if unused.len() == 1 { "" } else { "s" },
                unused.join(" ")
            ),
        });
    }
    if !ink.is_empty() {
        let _ = writeln!(report, "Trazos que se dejan como tinta: {}", ink.iter().map(|k| format!("s{k}")).collect::<Vec<_>>().join(" "));
    }

    // Con errores no se aplica nada.
    let ok = !diags.iter().any(|d| d.severity == Severity::Error);
    diags.sort_by_key(|d| (d.line, d.severity == Severity::Warning));
    Output {
        items: if ok { out_items } else { Vec::new() },
        consumed: if ok { consumed } else { BTreeSet::new() },
        next_id,
        diags,
        report,
        counts: if ok { counts } else { Counts::default() },
    }
}

/// Contorno de una figura: su caja, su color y qué trazos son lo escrito.
struct Shape {
    rect: Option<Rect>,
    color: Option<[u8; 4]>,
    label: Vec<usize>,
}

/// Largo del recorrido de un trazo.
fn path_len(s: &Stroke) -> f32 {
    s.points.windows(2).map(|w| (pos2(w[0].x, w[0].y) - pos2(w[1].x, w[1].y)).length()).sum()
}

fn is_closed(s: &Stroke) -> bool {
    let b = stroke_box(s);
    match (s.points.first(), s.points.last()) {
        (Some(a), Some(z)) => (pos2(a.x, a.y) - pos2(z.x, z.y)).length() < 0.3 * b.width().max(b.height()),
        _ => false,
    }
}

/// ¿Se dibujó el contorno de la figura, o solo se escribió su nombre?
///
/// - Un trazo cerrado (caja, círculo, rombo de un solo trazo) es el contorno
///   si tiene algo escrito dentro, si ocupa casi todo lo citado o si es
///   mucho más alto que lo escrito. Así una «D» o una «O» escritas no se
///   confunden con una figura.
/// - Si no, unas rayas largas y casi rectas (no escritura: su recorrido es
///   poco más que su largo) que juntas cruzan la figura de lado a lado y de
///   arriba abajo: cajas de cuatro rayas, cilindros por partes…
///
/// La caja es la del contorno, no la de todo lo citado: lo que se escribió
/// debajo o al lado no la agranda. Lo demás es la etiqueta.
fn outline_of(ks: &[usize], u: Rect, ctx: &Context) -> Shape {
    let none = Shape { rect: None, color: None, label: ks.to_vec() };
    if u.width() < 30.0 || u.height() < 20.0 {
        return none;
    }
    let boxes: Vec<(usize, Rect)> = ks.iter().map(|&k| (k, stroke_box(&ctx.strokes[k]))).collect();
    // 1. Un trazo cerrado (el más grande que valga).
    let closed = boxes
        .iter()
        .filter(|(k, b)| {
            let holds = boxes.iter().any(|(j, o)| j != k && b.contains(o.center()));
            let covers = b.width() >= 0.7 * u.width() && b.height() >= 0.7 * u.height();
            // Mucho más alto que lo escrito: es una figura, no una letra.
            let mut others: Vec<f32> = boxes.iter().filter(|(j, _)| j != k).map(|(_, o)| o.height()).collect();
            others.sort_by(f32::total_cmp);
            let towers = others.get(others.len() / 2).is_none_or(|h| b.height() >= 1.8 * h);
            is_closed(&ctx.strokes[*k]) && b.width() >= 30.0 && b.height() >= 20.0 && (holds || covers || towers)
        })
        .max_by(|a, b| a.1.area().total_cmp(&b.1.area()));
    let by_closed = closed.map(|&(k, r)| {
        let label = ks.iter().copied().filter(|&j| j != k).collect();
        Shape { rect: Some(r), color: Some(opaque(ctx.strokes[k].color)), label }
    });
    // 2. Rayas largas y casi rectas. 3. Trazos mucho más grandes que lo
    // escrito (un contorno a mano alzada que no llega a cerrarse, o hecho
    // en dos trazos). Si hay varios candidatos (la tapa de un cilindro y el
    // cilindro entero), gana el contorno más grande.
    [by_closed, lines_outline(ks, &boxes, u, ctx), big_outline(ks, &boxes, ctx)]
        .into_iter()
        .flatten()
        .max_by(|a, b| a.rect.unwrap().area().total_cmp(&b.rect.unwrap().area()))
        .unwrap_or(none)
}

/// Contorno hecho de los trazos que miden más del doble que lo típico de
/// lo citado (las letras), si es mayor que lo escrito o lo rodea.
fn big_outline(ks: &[usize], boxes: &[(usize, Rect)], ctx: &Context) -> Option<Shape> {
    let mut sizes: Vec<f32> = boxes.iter().map(|(_, b)| b.width().max(b.height())).collect();
    sizes.sort_by(f32::total_cmp);
    let typical = *sizes.get(sizes.len() / 2)?;
    let (big, small): (Vec<&(usize, Rect)>, Vec<&(usize, Rect)>) = boxes.iter().partition(|(_, b)| b.width().max(b.height()) >= 2.0 * typical);
    if big.is_empty() || small.is_empty() {
        return None;
    }
    let r = big.iter().fold(Rect::NOTHING, |acc, (_, b)| acc.union(*b));
    let rest = small.iter().fold(Rect::NOTHING, |acc, (_, b)| acc.union(*b));
    if r.width() < 30.0 || r.height() < 20.0 || !(r.area() >= 2.0 * rest.area() || r.contains(rest.center())) {
        return None;
    }
    let label = ks.iter().copied().filter(|j| !big.iter().any(|(k, _)| k == j)).collect();
    Some(Shape { rect: Some(r), color: Some(opaque(ctx.strokes[big[0].0].color)), label })
}

/// Contorno hecho de rayas largas (caja de cuatro rayas, cilindro por partes…).
fn lines_outline(ks: &[usize], boxes: &[(usize, Rect)], u: Rect, ctx: &Context) -> Option<Shape> {
    let long_side = u.width().max(u.height());
    let lines: Vec<(usize, Rect)> = boxes
        .iter()
        .copied()
        .filter(|(k, b)| {
            let len = b.width().max(b.height());
            let pl = path_len(&ctx.strokes[*k]);
            // Una raya o un arco; o una elipse cerrada (la tapa de un cilindro).
            len >= 0.4 * long_side && (pl <= 1.8 * len || is_closed(&ctx.strokes[*k]) && pl <= 3.5 * len)
        })
        .collect();
    if lines.len() < 2 {
        return None;
    }
    let r = lines.iter().fold(Rect::NOTHING, |acc, (_, b)| acc.union(*b));
    let wide = lines.iter().any(|(_, b)| b.width() >= 0.6 * r.width());
    let tall = lines.iter().any(|(_, b)| b.height() >= 0.6 * r.height());
    if !wide || !tall || r.width() < 30.0 || r.height() < 20.0 {
        return None;
    }
    let label = ks.iter().copied().filter(|j| !lines.iter().any(|(k, _)| k == j)).collect();
    Some(Shape { rect: Some(r), color: Some(opaque(ctx.strokes[lines[0].0].color)), label })
}

/// Tamaño de letra que corresponde a lo escrito con estos trazos, o `None`
/// si no hay. Se mide por renglones (no por trazos sueltos, que en una letra
/// pueden ser un punto, una tilde o el hueco de una «a»): los trazos que se
/// solapan en vertical forman un renglón, y la letra es el alto típico de los
/// renglones (de lo más alto de una «l» a lo más bajo de una «p», casi un
/// cuerpo de letra) por 1,1.
fn letter_size(ks: &[usize], ctx: &Context) -> Option<f32> {
    let mut boxes: Vec<Rect> = ks.iter().map(|&k| stroke_box(&ctx.strokes[k])).filter(|b| b.height() > 1.0 || b.width() > 1.0).collect();
    if boxes.is_empty() {
        return None;
    }
    boxes.sort_by(|a, b| a.center().y.total_cmp(&b.center().y));
    let mut lines: Vec<(f32, f32)> = Vec::new(); // (arriba, abajo) de cada renglón
    for b in boxes {
        match lines.last_mut() {
            // El centro del trazo cae dentro del renglón actual: es de él.
            Some((top, bottom)) if b.center().y <= *bottom => {
                *top = top.min(b.min.y);
                *bottom = bottom.max(b.max.y);
            }
            _ => lines.push((b.min.y, b.max.y)),
        }
    }
    let mut hs: Vec<f32> = lines.iter().map(|(t, b)| b - t).collect();
    hs.sort_by(f32::total_cmp);
    hs.get(hs.len() / 2).map(|h| h * 1.1)
}

/// Ajusta el tamaño de letra para que la etiqueta quepa en la figura. Si no
/// cabe ni con la letra mínima, devuelve cuántos caracteres caben.
fn fit_node_label(node: &mut Node) -> Result<(), usize> {
    let start = node.text_size.max(11.0);
    let mut size = start;
    while size >= 11.0 {
        node.text_size = size;
        let area = node.text_area().rect;
        let lines = wrap_text(&node.text, area.width(), measure(size));
        let fits = if node.kind.is_icon_like() {
            // Bajo el icono: hasta 3 renglones.
            lines.len() <= 3 && lines.iter().all(|l| measure(size)(l) <= area.width() + 0.5)
        } else if node.is_zone() {
            lines.len() == 1 && measure(size)(&lines[0]) <= area.width() + 0.5
        } else {
            lines.len() as f32 * size * NODE_LINE_H <= area.height() + 0.5 && lines.iter().all(|l| measure(size)(l) <= area.width() + 0.5)
        };
        if fits {
            return Ok(());
        }
        size -= 1.0;
    }
    node.text_size = 11.0;
    let area = node.text_area().rect;
    let per_line = (area.width() / (11.0 * CHAR_W)).floor().max(1.0);
    let rows = if node.kind.is_icon_like() {
        3.0
    } else if node.is_zone() {
        1.0
    } else {
        (area.height() / (11.0 * NODE_LINE_H)).floor().max(1.0)
    };
    node.text_size = start;
    Err((per_line * rows * 0.85) as usize)
}

/// Coloca un texto donde se escribieron los trazos `ks` (caja `u`): mismo
/// tamaño de letra que la escritura, ancho de al menos ~24 caracteres, y
/// crece hacia abajo hasta lo primero que encuentre. Error si no cabe.
fn place_text(content: &str, u: Rect, ks: &[usize], ctx: &Context, taken: &[(String, Rect)]) -> Result<TextBox, String> {
    // Letra: la altura típica de lo escrito (sin el tope de antes: si se
    // escribió grande, el texto sale grande).
    let size = letter_size(ks, ctx).map_or(18.0, |h| h.clamp(12.0, 120.0));
    let top = u.min.y;
    let left = u.min.x;
    let line_h = size * LINE_H;
    // Ancho: lo escrito, como mínimo ~24 caracteres, sin salirse de la zona
    // ni meterse en lo que haya a la derecha en el primer renglón.
    let mut right = (left + u.width().max(24.0 * size * CHAR_W)).min(ctx.bounds.max.x - 4.0);
    let mut right_what = "el borde de la zona".to_owned();
    if left + u.width().max(24.0 * size * CHAR_W) <= ctx.bounds.max.x - 4.0 {
        right_what.clear();
    }
    for (what, r) in taken {
        let band = Rect::from_min_max(pos2(left, top), pos2(right, top + line_h));
        if r.intersects(band) && r.min.x > left + 1.0 && !r.contains(pos2(left + 1.0, top + 1.0)) {
            right = r.min.x - GAP;
            right_what = what.clone();
        }
    }
    let width = right - left;
    let min_w = 8.0 * size * CHAR_W;
    if width < min_w {
        return Err(format!(
            "no hay sitio para el texto: a la derecha está {} y deja solo {:.0} px de ancho",
            if right_what.is_empty() { "el borde de la zona".into() } else { right_what },
            width * ctx.scale
        ));
    }
    // Hasta dónde puede bajar.
    let mut bottom = ctx.bounds.max.y - 4.0;
    let mut bottom_what = "el borde inferior de la zona elegida".to_owned();
    for (what, r) in taken {
        let overlaps_x = r.max.x > left && r.min.x < right;
        if overlaps_x && r.min.y > top + 1.0 && r.min.y - GAP < bottom {
            bottom = r.min.y - GAP;
            bottom_what = what.clone();
        }
        // Algo que ya ocupa el sitio donde empieza el texto.
        if overlaps_x && r.min.y <= top + 1.0 && r.max.y > top + 1.0 && !r.contains_rect(u) {
            return Err(format!("el texto empezaría encima de {what}: usa otros trazos o deja estos como tinta"));
        }
    }
    let lines = wrap_text(content, width, measure(size));
    let height = lines.len() as f32 * line_h;
    let avail = bottom - top;
    if height > avail + 0.5 {
        let rows = (avail / line_h).floor().max(0.0) as usize;
        let per_line = (width / (size * CHAR_W)).floor() as usize;
        return Err(format!(
            "el texto no cabe: ocupa {} líneas ({:.0} px de alto) y solo hay sitio para {rows} antes de {bottom_what}; acórtalo a unos {} caracteres (ahora tiene {})",
            lines.len(),
            height * ctx.scale,
            rows * per_line * 9 / 10,
            content.chars().count()
        ));
    }
    Ok(TextBox { pos: [left, top], text: lines.join("\n"), size, color: ctx.color })
}

// ===================================================================== tests

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::StrokePoint;

    fn stroke(pts: &[(f32, f32)]) -> Stroke {
        Stroke {
            points: pts.iter().map(|&(x, y)| StrokePoint { x, y, w: 3.0 }).collect(),
            color: [10, 132, 255, 255],
            highlighter: false,
            cache: Default::default(),
            parent: None,
        }
    }
    fn boxed(x: f32, y: f32, w: f32, h: f32) -> Stroke {
        stroke(&[(x, y), (x + w, y), (x + w, y + h), (x, y + h), (x, y)])
    }
    /// Una «palabra» escrita a mano de `w` de ancho y 24 de alto.
    fn word(x: f32, y: f32, w: f32) -> Stroke {
        stroke(&[(x, y + 24.0), (x + w * 0.3, y), (x + w * 0.6, y + 24.0), (x + w, y)])
    }

    /// El dibujo de prueba (mundo = imagen, escala 1):
    /// s0 caja grande · s1 «Web» dentro · s2 «BD» escrito solo · s3 flecha de
    /// la caja a «BD» · s4-s6 «Aquí una descripción breve» · s7 garabato.
    fn ctx() -> Context {
        Context {
            strokes: vec![
                boxed(0.0, 0.0, 200.0, 100.0),
                word(70.0, 40.0, 60.0),
                word(400.0, 40.0, 40.0),
                stroke(&[(205.0, 50.0), (390.0, 50.0)]),
                word(0.0, 300.0, 60.0),
                word(70.0, 300.0, 40.0),
                word(120.0, 300.0, 120.0),
                stroke(&[(700.0, 700.0), (720.0, 690.0)]),
            ],
            origin: pos2(0.0, 0.0),
            scale: 1.0,
            bounds: Rect::from_min_max(pos2(-20.0, -20.0), pos2(800.0, 800.0)),
            existing: Vec::new(),
            obstacles: Vec::new(),
            next_id: 100,
            color: [0, 0, 0, 255],
            px: 1.0,
        }
    }

    const BUENO: &str = r#"
# el diagrama
web = caja("Servidor web") @ s0 s1
bd = icono("BD", "Base de datos de clientes") @ s2
web -> bd : "consulta los pedidos" @ s3
texto("Una tienda en línea: la web atiende a los clientes y guarda sus pedidos en la base de datos.") @ s4-s6
tinta s7
"#;

    fn nodes(out: &Output) -> Vec<&Node> {
        out.items.iter().filter_map(|i| if let Item::Node(n) = i { Some(n) } else { None }).collect()
    }
    fn edges(out: &Output) -> Vec<&Edge> {
        out.items.iter().filter_map(|i| if let Item::Edge(e) = i { Some(e) } else { None }).collect()
    }
    fn errors(out: &Output) -> Vec<String> {
        out.diags.iter().filter(|d| d.severity == Severity::Error).map(|d| format!("{}: {}", d.line, d.msg)).collect()
    }

    #[test]
    fn solo_omite_etiquetas_deducidas_que_no_caben() {
        let largo = BUENO.replace("consulta los pedidos", "WWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWW");
        assert!(compile(&largo, &ctx()).errors() > 0);
        let out = compile(&largo.replace("bd :", "bd :?"), &ctx());
        assert_eq!(out.errors(), 0, "{}", out.feedback());
        assert!(edges(&out)[0].label.is_empty());
        assert!(out.report.contains("omitida"));
        let corto = compile(&BUENO.replace("bd :", "bd :?"), &ctx());
        assert_eq!(edges(&corto)[0].label, "consulta los pedidos");
    }

    #[test]
    fn programa_bueno_compila_y_crea_todo() {
        let out = compile(BUENO, &ctx());
        assert_eq!(errors(&out), Vec::<String>::new(), "{}", out.feedback());
        assert_eq!(out.counts, Counts { nodes: 2, edges: 1, texts: 1, shapes: 0 });
        assert!(out.diags.is_empty(), "sin avisos: {:?}", out.diags);
        // Se sustituyen todos los trazos menos el garabato, que se queda.
        assert_eq!(out.consumed, (0..7).collect());
        assert!(out.feedback().starts_with("✅"));
    }

    #[test]
    fn bd_escrito_a_mano_se_convierte_en_el_icono_de_la_biblioteca() {
        let out = compile(BUENO, &ctx());
        let bd = nodes(&out).into_iter().find(|n| n.text == "Base de datos de clientes").unwrap();
        assert_eq!(bd.kind, NodeKind::Icon(IconKind::Database));
        // Solo se escribió el nombre: icono que crece con lo escrito (como
        // mínimo 56), centrado donde se escribió.
        assert_eq!((bd.rect[2], bd.rect[3]), (56.0, 56.0));
        assert!((bd.rect().center() - pos2(420.0, 52.0)).length() < 1.0);
        // «DataBase», «database», «bd», «Base de datos»: todos valen.
        for name in ["DataBase", "database", "BD", "base de datos", "Base De Datos"] {
            assert_eq!(find_icon(name), Some(IconKind::Database), "{name}");
        }
    }

    #[test]
    fn la_caja_sale_del_contorno_dibujado() {
        let out = compile(BUENO, &ctx());
        let web = nodes(&out).into_iter().find(|n| n.text == "Servidor web").unwrap();
        assert_eq!(web.kind, NodeKind::Rect);
        assert_eq!(web.rect, [0.0, 0.0, 200.0, 100.0]);
        assert_eq!(web.stroke, [10, 132, 255, 255], "color de la tinta");
    }

    #[test]
    fn la_relacion_une_las_figuras_correctas() {
        let out = compile(BUENO, &ctx());
        let ns = nodes(&out);
        let web = ns.iter().find(|n| n.text == "Servidor web").unwrap().id;
        let bd = ns.iter().find(|n| n.kind == NodeKind::Icon(IconKind::Database)).unwrap().id;
        let e = edges(&out)[0];
        assert_eq!(e.from, End::Node { node: web, side: None });
        assert_eq!(e.to, End::Node { node: bd, side: None });
        assert_eq!((e.start_cap, e.end_cap, e.dashed), (Cap::None, Cap::Arrow, false));
        assert_eq!(e.label, "consulta los pedidos");
        // Y el informe lo dice con los nombres, para que la IA lo compruebe.
        assert!(out.report.contains("web → bd: «consulta los pedidos» (une web «Servidor web» con bd «Base de datos de clientes»)"), "{}", out.report);
    }

    #[test]
    fn la_descripcion_se_escribe_donde_se_pidio_y_cabe() {
        let out = compile(BUENO, &ctx());
        let t = out.items.iter().find_map(|i| if let Item::Text(t) = i { Some(t) } else { None }).unwrap();
        assert_eq!(t.pos, [0.0, 300.0], "empieza donde estaba «Aquí una descripción…»");
        // Partido en renglones que no pasan del ancho disponible ni de la zona.
        let max_w = t.text.lines().map(|l| l.chars().count() as f32 * t.size * CHAR_W).fold(0.0, f32::max);
        assert!(t.pos[0] + max_w <= 800.0);
        assert!(t.text.lines().count() >= 2, "texto largo partido en renglones: {:?}", t.text);
        assert_eq!(t.text.replace('\n', " "), "Una tienda en línea: la web atiende a los clientes y guarda sus pedidos en la base de datos.");
        assert!(out.report.contains("— cabe"));
    }

    #[test]
    fn un_texto_que_no_cabe_da_error_con_cuantos_caracteres_caben() {
        let mut c = ctx();
        // Debajo de la descripción hay algo a 60 px: caben ~2 renglones.
        c.obstacles.push(Rect::from_min_size(pos2(0.0, 360.0), vec2(500.0, 40.0)));
        let largo = "palabra ".repeat(80);
        let src = format!("texto(\"{largo}\") @ s4-s6\ntinta s0-s3 s7");
        let out = compile(&src, &c);
        let e = errors(&out);
        assert_eq!(e.len(), 1, "{e:?}");
        assert!(e[0].contains("no cabe") && e[0].contains("acórtalo a unos") && e[0].contains("otro elemento de la pizarra"), "{}", e[0]);
        // Con errores no se aplica nada.
        assert!(out.items.is_empty() && out.consumed.is_empty());
        assert!(out.feedback().starts_with("❌"));
    }

    #[test]
    fn un_texto_no_se_sale_de_la_zona() {
        let mut c = ctx();
        c.bounds = Rect::from_min_max(pos2(-20.0, -20.0), pos2(800.0, 340.0));
        let out = compile(&format!("texto(\"{}\") @ s4-s6", "mucho texto ".repeat(30)), &c);
        assert!(errors(&out).iter().any(|e| e.contains("borde inferior de la zona")), "{:?}", errors(&out));
    }

    #[test]
    fn errores_de_sintaxis_con_linea() {
        let out = compile("web = caja(\"Web\" @ s0\nbd = cilindro(\"BD\") @ s2\nweb -> : \"x\"", &ctx());
        let e = errors(&out);
        assert!(e.iter().any(|m| m.starts_with("1:") && m.contains("«,»")), "{e:?}");
        assert!(e.iter().any(|m| m.starts_with("3:") && m.contains("destino")), "{e:?}");
        let out = compile("texto(\"sin cerrar) @ s4", &ctx());
        assert!(errors(&out)[0].contains("comillas"));
    }

    #[test]
    fn nombres_e_iconos_desconocidos_sugieren_alternativas() {
        let out = compile("web = caja(\"Web\") @ s0 s1\nbd = icono(\"Databse\", \"Clientes\") @ s2\nwb -> bd : \"x\"", &ctx());
        let e = errors(&out);
        assert!(e.iter().any(|m| m.contains("«Databse»") && m.contains("Base de datos")), "{e:?}");
        let out = compile("web = caja(\"Web\") @ s0 s1\nbd = cilindro(\"BD\") @ s2\nwb -> bd : \"x\"", &ctx());
        assert!(errors(&out).iter().any(|m| m.contains("«wb»") && m.contains("¿Querías decir «web»?")), "{:?}", errors(&out));
        let out = compile("x = trapecio(\"?\") @ s0", &ctx());
        assert!(errors(&out)[0].contains("Formas de figura"));
        let out = compile("x = triangulo(\"?\") @ s0", &ctx());
        assert!(errors(&out)[0].contains("forma suelta"), "{:?}", errors(&out));
    }

    #[test]
    fn trazos_repetidos_inventados_y_sin_usar() {
        let out = compile("a = caja(\"A\") @ s0 s1\nb = caja(\"B\") @ s1 s2\nc = caja(\"C\") @ s99", &ctx());
        let e = errors(&out);
        assert!(e.iter().any(|m| m.starts_with("2:") && m.contains("s1 ya lo usa la línea 1")), "{e:?}");
        assert!(e.iter().any(|m| m.starts_with("3:") && m.contains("s99 no existe")), "{e:?}");
        // Sin errores pero con trazos olvidados: aviso (no bloquea).
        let out = compile("a = caja(\"A\") @ s0 s1", &ctx());
        assert_eq!(out.errors(), 0);
        assert!(out.diags.iter().any(|d| d.msg.contains("sin usar") && d.msg.contains("s2")));
    }

    #[test]
    fn relaciones_mal_formadas() {
        let base = "a = caja(\"A\") @ s0 s1\nb = cilindro(\"B\") @ s2\n";
        let e = errors(&compile(&format!("{base}a -> a : \"x\""), &ctx()));
        assert!(e[0].contains("consigo mismo"));
        let e = errors(&compile(&format!("{base}a -> b : \"{}\"", "x".repeat(41)), &ctx()));
        assert!(e[0].contains("máximo es 40"));
        let e = errors(&compile(&format!("{base}a -> n55 : \"x\""), &ctx()));
        assert!(e[0].contains("n55"));
        let e = errors(&compile(&format!("{base}a -> b : \"x\" zigzag"), &ctx()));
        assert!(e[0].contains("recta, codo o curva"));
        // Relación deducida sin trazos y sin etiqueta: vale, con aviso.
        let out = compile(&format!("{base}a <-.-> b"), &ctx());
        assert_eq!(out.errors(), 0);
        let e = edges(&out)[0];
        assert_eq!((e.start_cap, e.end_cap, e.dashed), (Cap::Arrow, Cap::Arrow, true));
        assert!(out.diags.iter().any(|d| d.msg.contains("no tiene etiqueta")));
        assert!(out.report.contains("deducida"));
    }

    #[test]
    fn relacion_con_una_figura_que_ya_existia() {
        let mut c = ctx();
        let mut n = Node::new(7, NodeKind::Rect, pos2(600.0, 50.0), [0, 0, 0, 255]);
        n.text = "Pagos".into();
        c.existing.push(n);
        let out = compile("a = caja(\"Tienda\") @ s0 s1\na -> n7 : \"cobra\"", &c);
        assert_eq!(out.errors(), 0, "{}", out.feedback());
        assert_eq!(edges(&out)[0].to.node_id(), Some(7));
        assert!(out.report.contains("n7 «Pagos»"));
    }

    #[test]
    fn la_etiqueta_se_ajusta_o_da_error() {
        // Larga pero razonable: se reduce la letra hasta que cabe.
        let out = compile("a = caja(\"Servidor de aplicaciones principal\") @ s0 s1", &ctx());
        assert_eq!(out.errors(), 0, "{}", out.feedback());
        let a = nodes(&out)[0];
        let area = a.text_area().rect;
        let lines = wrap_text(&a.text, area.width(), measure(a.text_size));
        assert!(lines.len() as f32 * a.text_size * NODE_LINE_H <= area.height() + 0.5, "no se sale de la caja");
        // Una redacción entera dentro de una caja: error con el presupuesto.
        let out = compile(&format!("a = caja(\"{}\") @ s0 s1", "texto largo ".repeat(40)), &ctx());
        assert!(errors(&out)[0].contains("no cabe en la figura") && errors(&out)[0].contains("acórtala a unos"));
    }

    #[test]
    fn varias_sentencias_por_linea_comentarios_y_rangos() {
        let out = compile("a = caja(\"A; con punto y coma\") @ s0, s1 ; b = nube(\"B\") @ s2 # nota\ntinta s3-s7", &ctx());
        assert_eq!(out.errors(), 0, "{}", out.feedback());
        assert_eq!(out.counts.nodes, 2);
        assert!(nodes(&out).iter().any(|n| n.text == "A; con punto y coma"));
    }

    #[test]
    fn zona_sin_borde_y_nombres_reservados() {
        let e = errors(&compile("z = zona(\"DMZ\") @ s2", &ctx()));
        assert!(e[0].contains("borde"));
        let e = errors(&compile("s3 = caja(\"x\") @ s0", &ctx()));
        assert!(e[0].contains("no vale como nombre"));
        let e = errors(&compile("a = caja(\"x\") @ s0\na = caja(\"y\") @ s2", &ctx()));
        assert!(e[0].contains("ya se usó en la línea 1"));
    }

    #[test]
    fn identificadores_nuevos_no_chocan() {
        let out = compile(BUENO, &ctx());
        let mut ids: Vec<u64> = out
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Node(n) => Some(n.id),
                Item::Edge(e) => Some(e.id),
                _ => None,
            })
            .collect();
        let n = ids.len();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), n);
        assert!(ids.iter().all(|&i| i > 100 && i <= out.next_id));
    }

    #[test]
    fn caja_de_cuatro_rayas_y_cilindro_dibujado_por_partes() {
        let mut c = ctx();
        let k = c.strokes.len();
        // Caja hecha con cuatro rayas sueltas en (500,300)-(700,400).
        c.strokes.push(stroke(&[(500.0, 300.0), (700.0, 300.0)]));
        c.strokes.push(stroke(&[(700.0, 300.0), (700.0, 400.0)]));
        c.strokes.push(stroke(&[(700.0, 400.0), (500.0, 400.0)]));
        c.strokes.push(stroke(&[(500.0, 400.0), (500.0, 300.0)]));
        // Cilindro: elipse de arriba (cerrada), dos laterales y el arco de abajo.
        c.strokes.push(stroke(&[(500.0, 520.0), (560.0, 505.0), (620.0, 520.0), (560.0, 535.0), (500.0, 520.0)]));
        c.strokes.push(stroke(&[(500.0, 520.0), (500.0, 640.0)]));
        c.strokes.push(stroke(&[(620.0, 520.0), (620.0, 640.0)]));
        c.strokes.push(stroke(&[(500.0, 640.0), (560.0, 655.0), (620.0, 640.0)]));
        let src = format!("a = caja(\"Cola\") @ s{}-s{}\nb = cilindro(\"Datos\") @ s{}-s{}\ntinta s0-s7", k, k + 3, k + 4, k + 7);
        let out = compile(&src, &c);
        assert_eq!(out.errors(), 0, "{}", out.feedback());
        let ns = nodes(&out);
        let a = ns.iter().find(|n| n.text == "Cola").unwrap();
        let b = ns.iter().find(|n| n.text == "Datos").unwrap();
        assert_eq!(a.rect, [500.0, 300.0, 200.0, 100.0], "la caja ocupa lo dibujado");
        assert_eq!(b.rect, [500.0, 505.0, 120.0, 150.0], "el cilindro ocupa lo dibujado");
    }

    /// Un diagrama completo: comprueba las garantías del compilador de una vez.
    #[test]
    fn invariantes_de_un_diagrama_completo() {
        let mut c = ctx();
        let k = c.strokes.len();
        c.strokes.push(boxed(0.0, 500.0, 160.0, 80.0)); // s8: caja «Usuarios»
        c.strokes.push(word(400.0, 520.0, 50.0)); //       s9: «API»
        c.strokes.push(word(600.0, 300.0, 200.0)); //      s10: «descripción larga del sistema»
        let src = format!(
            "web = caja(\"Servidor web\") @ s0 s1\n\
             bd = icono(\"DataBase\", \"Clientes\") @ s2\n\
             usr = icono(\"usuario\", \"Clientes de la tienda\") @ s{k}\n\
             api = redondeada(\"API de pagos\") @ s{}\n\
             web -> bd : \"guarda pedidos\" @ s3\n\
             usr -> web : \"compra\"\n\
             web <-.-> api : \"cobra\" codo\n\
             texto(\"La web recibe los pedidos de los clientes.\") @ s4-s6\n\
             texto(\"{}\") @ s{}\n\
             tinta s7",
            k + 1,
            "La tienda tiene una web que atiende a los clientes. Cada pedido se guarda en la base de datos. Los cobros pasan por la API de pagos. ",
            k + 2
        );
        let out = compile(&src, &c);
        assert_eq!(out.errors(), 0, "{}", out.feedback());
        let ns = nodes(&out);
        let es = edges(&out);
        let texts: Vec<&TextBox> = out.items.iter().filter_map(|i| if let Item::Text(t) = i { Some(t) } else { None }).collect();
        assert_eq!((ns.len(), es.len(), texts.len()), (4, 3, 2));

        // 1. Las relaciones unen figuras que existen, y las que se pidieron.
        let id = |label: &str| ns.iter().find(|n| n.text == label).unwrap().id;
        let pairs: Vec<(u64, u64)> = es.iter().map(|e| (e.from.node_id().unwrap(), e.to.node_id().unwrap())).collect();
        assert_eq!(
            pairs,
            vec![(id("Servidor web"), id("Clientes")), (id("Clientes de la tienda"), id("Servidor web")), (id("Servidor web"), id("API de pagos"))]
        );
        for e in &es {
            assert!(e.label.chars().count() <= EDGE_LABEL_MAX);
        }
        // 2. Iconos de la biblioteca por nombre o palabra clave.
        assert!(ns.iter().any(|n| n.kind == NodeKind::Icon(IconKind::Database)));
        assert!(ns.iter().any(|n| n.text == "Clientes de la tienda" && matches!(n.kind, NodeKind::Icon(_))));
        // 3. Las etiquetas caben en su figura.
        for n in &ns {
            let area = n.text_area().rect;
            for l in wrap_text(&n.text, area.width(), measure(n.text_size)) {
                assert!(measure(n.text_size)(&l) <= area.width() + 0.5, "«{l}» se sale de {}", n.text);
            }
        }
        // 4. Los textos no se salen de la zona ni pisan figuras u otros textos.
        let rect_of = |t: &TextBox| t.world_rect();
        for (i, t) in texts.iter().enumerate() {
            let r = rect_of(t);
            assert!(c.bounds.contains_rect(r), "texto fuera de la zona: {r:?}");
            for n in &ns {
                assert!(!r.intersects(n.bounds()), "el texto {:?} pisa «{}»", t.text, n.text);
            }
            for u in &texts[i + 1..] {
                assert!(!r.intersects(rect_of(u)), "dos textos se pisan");
            }
            for l in t.text.lines() {
                assert!(t.pos[0] + measure(t.size)(l) <= c.bounds.max.x, "renglón demasiado largo: {l}");
            }
        }
        // 5. La descripción larga se parte en renglones y conserva el texto.
        let larga = texts.iter().find(|t| t.text.starts_with("La tienda")).unwrap();
        assert!(larga.text.lines().count() >= 3, "{:?}", larga.text);
        // 6. Ningún trazo se usa dos veces y los sustituidos son los citados.
        assert_eq!(out.consumed, (0..7).chain(k..k + 3).collect());
    }

    #[test]
    fn los_tamanos_siguen_a_lo_dibujado() {
        let mut c = ctx();
        let k = c.strokes.len();
        // «BD» escrito grande (100 de alto) y un texto escrito grande.
        c.strokes.push(stroke(&[(400.0, 400.0), (430.0, 300.0), (460.0, 400.0), (500.0, 300.0)]));
        c.strokes.push(stroke(&[(0.0, 600.0), (60.0, 540.0), (120.0, 600.0), (180.0, 540.0)]));
        // Caja con la etiqueta escrita DEBAJO: la caja no crece hasta ella.
        c.strokes.push(boxed(500.0, 500.0, 120.0, 60.0));
        c.strokes.push(word(500.0, 600.0, 120.0));
        let src = format!("bd = icono(\"BD\", \"Datos\") @ s{k}\ntexto(\"Grande\") @ s{}\nx = caja(\"Cola\") @ s{} s{}\ntinta s0-s7", k + 1, k + 2, k + 3);
        let out = compile(&src, &c);
        assert_eq!(out.errors(), 0, "{}", out.feedback());
        let ns = nodes(&out);
        let bd = ns.iter().find(|n| n.text == "Datos").unwrap();
        assert!(bd.rect[2] >= 150.0, "icono grande si se escribió grande: {:?}", bd.rect);
        assert!(bd.text_size > 13.0);
        let t = out.items.iter().find_map(|i| if let Item::Text(t) = i { Some(t) } else { None }).unwrap();
        assert!(t.size > 50.0, "texto grande si se escribió grande: {}", t.size);
        let x = ns.iter().find(|n| n.text == "Cola").unwrap();
        assert_eq!(x.rect, [500.0, 500.0, 120.0, 60.0]);
        // Cilindro por partes con «Logs» escrito dentro: el contorno es todo
        // el cilindro, no solo la tapa (que es el único trazo cerrado).
        let mut c3 = ctx();
        let z = c3.strokes.len();
        let lid: Vec<(f32, f32)> = (0..=24)
            .map(|i| {
                let a = i as f32 / 24.0 * std::f32::consts::TAU;
                (700.0 + a.cos() * 60.0, 260.0 + a.sin() * 14.0)
            })
            .collect();
        c3.strokes.push(stroke(&lid));
        c3.strokes.push(stroke(&[(640.0, 260.0), (641.0, 380.0)]));
        c3.strokes.push(stroke(&[(760.0, 260.0), (759.0, 380.0)]));
        c3.strokes.push(stroke(&[(640.0, 380.0), (700.0, 394.0), (760.0, 380.0)]));
        for x in [670.0, 685.0, 700.0, 715.0] {
            c3.strokes.push(stroke(&[(x, 305.0), (x + 5.0, 325.0), (x + 10.0, 305.0)]));
        }
        let out = compile(&format!("l = icono(\"Logs\", \"Logs\") @ s{z}-s{}\ntinta s0-s7", z + 7), &c3);
        let l = nodes(&out)[0];
        assert!(l.rect[2] >= 110.0, "el icono ocupa el cilindro: {:?}", l.rect);
        // Una «D» escrita (cerrada) no es el contorno de nada.
        let mut c2 = ctx();
        let d = c2.strokes.len();
        c2.strokes.push(stroke(&[(600.0, 50.0), (600.0, 90.0), (620.0, 85.0), (630.0, 70.0), (620.0, 55.0), (601.0, 51.0)]));
        c2.strokes.push(stroke(&[(560.0, 50.0), (560.0, 90.0), (580.0, 70.0), (560.0, 70.0)]));
        let out = compile(&format!("b = icono(\"BD\", \"Datos\") @ s{} s{d}\ntinta s0-s7", d + 1), &c2);
        let b = nodes(&out)[0];
        assert!((b.rect().center() - pos2(595.0, 70.0)).length() < 2.0, "centrado en lo escrito, no en la D: {:?}", b.rect);
    }

    /// El caso de la captura: «DMZ» escrito encima de un contorno abierto (dos
    /// trazos), «FW» dentro de un círculo sin cerrar, una flecha hacia
    /// «Internet» escrito a mano, y el programa que escribió Haiku.
    #[test]
    fn dmz_firewall_internet_no_se_pisan() {
        let tbox = |x0: f32, y0: f32, w: f32, h: f32| stroke(&[(x0, y0 + h), (x0 + w * 0.5, y0), (x0 + w, y0 + h)]);
        let strokes = vec![
            stroke(&[(105.0, 195.0), (115.0, 240.0), (125.0, 291.0)]), // s0 lado izquierdo
            stroke(&[(96.0, 197.0), (150.0, 175.0), (200.0, 167.0), (230.0, 200.0), (240.0, 290.0), (180.0, 296.0), (128.0, 275.0)]), // s1 resto del contorno
            tbox(142.0, 113.0, 3.0, 30.0),                             // s2-s6 «DMZ»
            tbox(132.0, 96.0, 38.0, 54.0),
            tbox(179.0, 111.0, 27.0, 32.0),
            tbox(210.0, 102.0, 29.0, 43.0),
            tbox(223.0, 125.0, 21.0, 4.0),
            stroke(&[(303.0, 226.0), (450.0, 200.0), (617.0, 178.0)]), // s7 flecha
            stroke(&[(585.0, 156.0), (606.0, 178.0)]),                 // s8 punta
            tbox(686.0, 140.0, 18.0, 45.0),                            // s9-s17 «Internet»
            tbox(669.0, 130.0, 51.0, 6.0),
            tbox(674.0, 178.0, 43.0, 4.0),
            tbox(729.0, 164.0, 33.0, 9.0),
            tbox(771.0, 104.0, 26.0, 74.0),
            tbox(812.0, 159.0, 11.0, 24.0),
            tbox(838.0, 159.0, 18.0, 22.0),
            tbox(861.0, 170.0, 25.0, 13.0),
            tbox(892.0, 103.0, 48.0, 75.0),
            tbox(366.0, 150.0, 16.0, 62.0),                                                            // s18 «F»
            stroke(&[(351.0, 139.0), (420.0, 127.0), (499.0, 160.0), (480.0, 228.0), (400.0, 212.0)]), // s19 círculo abierto
            tbox(396.0, 161.0, 11.0, 37.0),                                                            // s20-s22 «W»
            tbox(392.0, 162.0, 36.0, 3.0),
            tbox(402.0, 174.0, 17.0, 1.0),
            tbox(435.0, 162.0, 33.0, 28.0), // s23
        ];
        let c = Context { strokes, bounds: Rect::from_min_max(pos2(0.0, 0.0), pos2(1060.0, 380.0)), ..ctx() };
        let src = "dmz = zona(\"DMZ\") @ s0 s1 s2-s6\n\
                   fw = icono(\"Firewall\", \"Firewall perimetral\") @ s18-s22\n\
                   inet = icono(\"Internet\", \"Internet\") @ s9-s17\n\
                   dmz -> fw : \"tráfico entrante\"\n\
                   fw -> inet : \"tráfico hacia Internet\" @ s7 s8\n\
                   tinta s23";
        let out = compile(src, &c);
        assert_eq!(out.errors(), 0, "{}", out.feedback());
        let ns = nodes(&out);
        let get = |t: &str| ns.iter().find(|n| n.text == t).unwrap().rect();
        let (dmz, fw, inet) = (get("DMZ"), get("Firewall perimetral"), get("Internet"));
        // La zona es el contorno dibujado, no se infla con lo escrito.
        assert!(dmz.width() < 160.0 && dmz.height() < 140.0, "zona {dmz:?}");
        assert!(dmz.contains(pos2(170.0, 230.0)));
        // Ni el firewall ni Internet son gigantes, y no se pisan.
        assert!(fw.width() <= 130.0, "firewall {fw:?}");
        assert!(inet.width() <= 140.0, "internet {inet:?}");
        assert!(!dmz.intersects(fw) && !fw.intersects(inet), "{dmz:?} {fw:?} {inet:?}");
        // Las etiquetas de las relaciones no pisan ninguna figura.
        let mut world: Vec<Item> = out.items.clone();
        world.retain(|i| !matches!(i, Item::Stroke(_)));
        for e in edges(&out) {
            let r = crate::edges::route(e, &world).unwrap();
            if let Some(lr) = crate::edges::label_rect(e, &r) {
                for n in &ns {
                    if !n.is_zone() {
                        assert!(!n.rect().intersects(lr), "«{}» pisa a «{}»", e.label, n.text);
                    }
                }
            }
        }
    }

    #[test]
    fn programa_vacio() {
        assert!(errors(&compile("# nada\n", &ctx()))[0].contains("vacío"));
    }
}
