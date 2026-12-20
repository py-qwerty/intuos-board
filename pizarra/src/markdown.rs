//! Markdown: se lee una vez (`parse`) y se pinta de dos maneras: en el chat
//! (`app/chat_ui.rs`, con egui) y en la pizarra como un SVG (`to_svg`).
//!
//! En la pizarra la nota es un SVG para que valga todo lo que ya vale con
//! los dibujos SVG: moverla, cambiarle el tamaño, borrarla con la goma,
//! verla nítida a cualquier zoom y exportarla al PDF como vectores.
//!
//! El SVG lo maqueta este módulo (cada trozo de texto con su x medida con la
//! misma letra que usa el SVG), porque los SVG de la pizarra no admiten
//! `tspan` ni estilos: la negrita es el texto con un trazo fino de su mismo
//! color y la cursiva, el texto inclinado.

use ab_glyph::{Font, FontRef};
use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use std::fmt::Write as _;

/// Un trozo de texto con el mismo estilo.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Span {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub strike: bool,
    pub link: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Marker {
    Bullet,
    Number(u64),
    Task(bool),
    /// Segundo párrafo de un elemento: sin viñeta, con la misma sangría.
    None,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Heading(u8),
    Paragraph,
    /// Elemento de lista: nivel (0 = primero) y viñeta.
    Item(usize, Marker),
    Code(String),
    Rule,
    /// Filas de celdas; la primera es la cabecera.
    Table(Vec<Vec<Vec<Span>>>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub kind: Kind,
    pub spans: Vec<Span>,
    /// Dentro de una cita (`>`).
    pub quote: bool,
}

/// Lee el Markdown (con tablas, tachado y listas de tareas).
pub fn parse(md: &str) -> Vec<Block> {
    let opts = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut out: Vec<Block> = Vec::new();
    let mut cur: Option<Block> = None;
    // Estilo en curso (contadores: se pueden anidar).
    let (mut bold, mut italic, mut strike, mut link) = (0, 0, 0, 0);
    let mut quote = 0;
    // Listas abiertas: el siguiente número (None = viñetas).
    let mut lists: Vec<Option<u64>> = Vec::new();
    // ¿El elemento de lista abierto ya tiene su primer párrafo?
    let mut item_started = false;
    let mut code: Option<String> = None;
    let mut table: Option<Vec<Vec<Vec<Span>>>> = None;
    let mut cell: Option<Vec<Span>> = None;

    let flush = |cur: &mut Option<Block>, out: &mut Vec<Block>| {
        if let Some(b) = cur.take() {
            if !b.spans.iter().all(|s| s.text.trim().is_empty()) || matches!(b.kind, Kind::Item(_, Marker::Task(_))) {
                out.push(b);
            }
        }
    };

    for ev in Parser::new_ext(md, opts) {
        let span = |text: String| Span { text, bold: bold > 0, italic: italic > 0, code: false, strike: strike > 0, link: link > 0 };
        match ev {
            Event::Start(Tag::Heading { level, .. }) => {
                flush(&mut cur, &mut out);
                let n = match level {
                    HeadingLevel::H1 => 1,
                    HeadingLevel::H2 => 2,
                    HeadingLevel::H3 => 3,
                    _ => 4,
                };
                cur = Some(Block { kind: Kind::Heading(n), spans: vec![], quote: quote > 0 });
            }
            Event::Start(Tag::Paragraph) => {
                if !lists.is_empty() && item_started && cur.is_some() {
                    // El primer párrafo de un elemento va en su línea.
                    item_started = false;
                    continue;
                }
                flush(&mut cur, &mut out);
                let kind = if lists.is_empty() { Kind::Paragraph } else { Kind::Item(lists.len() - 1, Marker::None) };
                cur = Some(Block { kind, spans: vec![], quote: quote > 0 });
            }
            Event::Start(Tag::List(start)) => {
                flush(&mut cur, &mut out);
                lists.push(start);
            }
            Event::End(TagEnd::List(_)) => {
                flush(&mut cur, &mut out);
                lists.pop();
            }
            Event::Start(Tag::Item) => {
                flush(&mut cur, &mut out);
                let depth = lists.len().saturating_sub(1);
                let marker = match lists.last_mut() {
                    Some(Some(n)) => {
                        *n += 1;
                        Marker::Number(*n - 1)
                    }
                    _ => Marker::Bullet,
                };
                cur = Some(Block { kind: Kind::Item(depth, marker), spans: vec![], quote: quote > 0 });
                item_started = true;
            }
            Event::TaskListMarker(done) => {
                if let Some(Block { kind: Kind::Item(_, m), .. }) = &mut cur {
                    *m = Marker::Task(done);
                }
            }
            Event::Start(Tag::BlockQuote(_)) => {
                flush(&mut cur, &mut out);
                quote += 1;
            }
            Event::End(TagEnd::BlockQuote(_)) => {
                flush(&mut cur, &mut out);
                quote -= 1;
            }
            Event::Start(Tag::CodeBlock(_)) => {
                flush(&mut cur, &mut out);
                code = Some(String::new());
            }
            Event::End(TagEnd::CodeBlock) => {
                let text = code.take().unwrap_or_default();
                out.push(Block { kind: Kind::Code(text.trim_end_matches('\n').to_owned()), spans: vec![], quote: quote > 0 });
            }
            Event::Start(Tag::Table(_)) => {
                flush(&mut cur, &mut out);
                table = Some(Vec::new());
            }
            Event::End(TagEnd::Table) => {
                if let Some(rows) = table.take().filter(|r| !r.is_empty()) {
                    out.push(Block { kind: Kind::Table(rows), spans: vec![], quote: quote > 0 });
                }
            }
            Event::Start(Tag::TableHead | Tag::TableRow) => {
                if let Some(t) = &mut table {
                    t.push(Vec::new());
                }
            }
            Event::Start(Tag::TableCell) => cell = Some(Vec::new()),
            Event::End(TagEnd::TableCell) => {
                if let (Some(t), Some(c)) = (&mut table, cell.take()) {
                    if let Some(row) = t.last_mut() {
                        row.push(c);
                    }
                }
            }
            Event::Start(Tag::Strong) => bold += 1,
            Event::End(TagEnd::Strong) => bold -= 1,
            Event::Start(Tag::Emphasis) => italic += 1,
            Event::End(TagEnd::Emphasis) => italic -= 1,
            Event::Start(Tag::Strikethrough) => strike += 1,
            Event::End(TagEnd::Strikethrough) => strike -= 1,
            Event::Start(Tag::Link { .. }) => link += 1,
            Event::End(TagEnd::Link) => link -= 1,
            Event::End(TagEnd::Heading(_) | TagEnd::Paragraph | TagEnd::Item) => flush(&mut cur, &mut out),
            Event::Rule => {
                flush(&mut cur, &mut out);
                out.push(Block { kind: Kind::Rule, spans: vec![], quote: quote > 0 });
            }
            Event::Text(t) | Event::Html(t) | Event::InlineHtml(t) | Event::InlineMath(t) | Event::DisplayMath(t) => {
                if let Some(c) = &mut code {
                    c.push_str(&t);
                    continue;
                }
                let s = span(t.into_string());
                if let Some(c) = &mut cell {
                    c.push(s);
                } else {
                    cur.get_or_insert_with(|| Block { kind: Kind::Paragraph, spans: vec![], quote: quote > 0 }).spans.push(s);
                }
            }
            Event::Code(t) => {
                let s = Span { code: true, ..span(t.into_string()) };
                if let Some(c) = &mut cell {
                    c.push(s);
                } else {
                    cur.get_or_insert_with(|| Block { kind: Kind::Paragraph, spans: vec![], quote: quote > 0 }).spans.push(s);
                }
            }
            Event::SoftBreak | Event::HardBreak => {
                let text = if matches!(ev, Event::HardBreak) { "\n" } else { " " };
                if let Some(c) = &mut cell {
                    c.push(span(" ".into()));
                } else if let Some(b) = &mut cur {
                    b.spans.push(span(text.into()));
                }
            }
            _ => {}
        }
    }
    flush(&mut cur, &mut out);
    out
}

/// El texto sin formato de unos trozos.
#[cfg(test)]
pub fn plain(spans: &[Span]) -> String {
    spans.iter().map(|s| s.text.as_str()).collect()
}

// ====================================================================== SVG

/// Tamaño de la letra normal en la nota (unidades del SVG).
const BASE: f32 = 18.0;
/// Ancho máximo del texto antes de partir las líneas.
const MAX_W: f32 = 560.0;
const PAD: f32 = 6.0;

fn fonts() -> (FontRef<'static>, FontRef<'static>) {
    (
        FontRef::try_from_slice(crate::svg::face(0).expect("letra de la app")).expect("letra de la app"),
        FontRef::try_from_slice(crate::svg::face(1).expect("letra de ancho fijo")).expect("letra de ancho fijo"),
    )
}

/// Ancho de `text` con la letra elegida (el mismo cálculo que hará el SVG).
fn width(text: &str, size: f32, mono: bool) -> f32 {
    let (sans, code) = fonts();
    let f = if mono { &code } else { &sans };
    let k = size / f.units_per_em().unwrap_or(1000.0);
    let mut w = 0.0;
    let mut prev = None;
    for c in text.chars() {
        let id = f.glyph_id(c);
        if let Some(p) = prev {
            w += f.kern_unscaled(p, id);
        }
        w += f.h_advance_unscaled(id);
        prev = Some(id);
    }
    w * k
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Un trozo ya colocado en una línea.
struct Piece {
    x: f32,
    w: f32,
    text: String,
    style: Span,
}

/// Escribe el SVG del texto de un trozo colocado.
fn emit(svg: &mut String, p: &Piece, y: f32, size: f32, color: &str, opacity: f32, force_bold: bool) {
    let mono = p.style.code;
    let size = if mono { size * 0.88 } else { size };
    let text = if mono { p.text.replace(' ', "\u{a0}") } else { p.text.clone() };
    if mono {
        let _ = write!(
            svg,
            r#"<rect x="{:.1}" y="{:.1}" width="{:.1}" height="{:.1}" rx="3" fill="{color}" opacity="0.1"/>"#,
            p.x - 2.5,
            y - size * 0.95,
            p.w + 5.0,
            size * 1.3
        );
    }
    let mut attrs = format!(r#" font-size="{size:.1}" fill="{color}""#);
    if mono {
        attrs.push_str(r#" font-family="monospace""#);
    }
    if p.style.bold || force_bold {
        let _ = write!(attrs, r#" stroke="{color}" stroke-width="{:.2}" stroke-linejoin="round""#, size * 0.04);
    }
    if opacity < 1.0 {
        let _ = write!(attrs, r#" opacity="{opacity:.2}""#);
    }
    if p.style.italic {
        let _ = write!(svg, r#"<text x="0" y="0" transform="translate({:.1} {y:.1}) skewX(-12)"{attrs}>{}</text>"#, p.x, esc(&text));
    } else {
        let _ = write!(svg, r#"<text x="{:.1}" y="{y:.1}"{attrs}>{}</text>"#, p.x, esc(&text));
    }
    let line = |svg: &mut String, dy: f32| {
        let _ = write!(
            svg,
            r#"<line x1="{:.1}" y1="{:.1}" x2="{:.1}" y2="{:.1}" stroke="{color}" stroke-width="{:.2}"/>"#,
            p.x,
            y + dy,
            p.x + p.w,
            y + dy,
            (size * 0.06).max(1.0)
        );
    };
    if p.style.link {
        line(svg, size * 0.15);
    }
    if p.style.strike {
        line(svg, -size * 0.3);
    }
}

/// Parte los trozos en líneas de como mucho `max` de ancho.
fn wrap(spans: &[Span], size: f32, max: f32) -> Vec<Vec<Piece>> {
    let mut lines: Vec<Vec<Piece>> = vec![Vec::new()];
    let mut x = 0.0f32;
    for s in spans {
        // Palabras con su espacio delante, y los saltos de línea aparte.
        let mut words: Vec<String> = Vec::new();
        for (i, part) in s.text.split('\n').enumerate() {
            if i > 0 {
                words.push("\n".into());
            }
            let mut w = String::new();
            for c in part.chars() {
                if c.is_whitespace() && !w.trim().is_empty() {
                    words.push(std::mem::take(&mut w));
                }
                w.push(if c.is_whitespace() { ' ' } else { c });
            }
            if !w.is_empty() {
                words.push(w);
            }
        }
        let fsize = if s.code { size * 0.88 } else { size };
        for word in words {
            if word == "\n" {
                lines.push(Vec::new());
                x = 0.0;
                continue;
            }
            let line_empty = lines.last().is_none_or(Vec::is_empty);
            let mut word = if line_empty { word.trim_start().to_owned() } else { word };
            let mut w = width(&word, fsize, s.code);
            if !line_empty && x + w > max {
                lines.push(Vec::new());
                x = 0.0;
                word = word.trim_start().to_owned();
                w = width(&word, fsize, s.code);
            }
            if word.is_empty() {
                continue;
            }
            let line = lines.last_mut().expect("siempre hay una línea");
            // Mismo estilo que el anterior: se junta (menos elementos en el SVG).
            match line.last_mut() {
                Some(p) if p.style == Span { text: String::new(), ..s.clone() } => {
                    p.text.push_str(&word);
                    p.w += w;
                }
                _ => {
                    // Un trozo no empieza con espacio: el SVG se lo comería.
                    let lead = word.len() - word.trim_start().len();
                    let skip = width(&word[..lead], fsize, s.code);
                    line.push(Piece { x: x + skip, w: w - skip, text: word[lead..].to_owned(), style: Span { text: String::new(), ..s.clone() } });
                }
            }
            x += w;
        }
    }
    for line in &mut lines {
        for p in line.iter_mut() {
            let t = p.text.trim_end().to_owned();
            if t.len() != p.text.len() {
                p.w = width(&t, if p.style.code { size * 0.88 } else { size }, p.style.code).min(p.w);
                p.text = t;
            }
        }
        line.retain(|p| !p.text.is_empty());
    }
    lines
}

fn right(line: &[Piece]) -> f32 {
    line.iter().map(|p| p.x + p.w).fold(0.0, f32::max)
}

/// Dibuja el Markdown como SVG con la tinta `color` (#RRGGBB). Devuelve
/// el documento SVG listo para la pizarra.
pub fn to_svg(md: &str, color: &str) -> Result<String, String> {
    let blocks = parse(md);
    if blocks.is_empty() {
        return Err("La nota está vacía.".into());
    }
    let mut body = String::new();
    let mut y = PAD;
    let mut used_w = 0.0f32;
    let mut prev: Option<&Kind> = None;
    let mut quote_from: Option<f32> = None;
    for b in &blocks {
        let gap = match (&b.kind, prev) {
            (_, None) => 0.0,
            (Kind::Heading(1 | 2), _) => BASE * 1.0,
            (Kind::Heading(_), _) => BASE * 0.8,
            (Kind::Item(..), Some(Kind::Item(..))) => BASE * 0.15,
            _ => BASE * 0.6,
        };
        y += gap;
        // Barra de la cita: se pinta al salir de ella.
        match (b.quote, quote_from) {
            (true, None) => quote_from = Some(y),
            (false, Some(top)) => {
                let _ = write!(body, r#"<line x1="{PAD:.1}" y1="{top:.1}" x2="{PAD:.1}" y2="{:.1}" stroke="{color}" stroke-width="3" opacity="0.35" stroke-linecap="round"/>"#, y - gap);
                quote_from = None;
            }
            _ => {}
        }
        let left = PAD + if b.quote { BASE * 1.0 } else { 0.0 };
        let opacity = if b.quote { 0.8 } else { 1.0 };
        match &b.kind {
            Kind::Heading(level) => {
                let size = BASE * [1.75, 1.4, 1.2, 1.05][(*level as usize).clamp(1, 4) - 1];
                let lines = wrap(&b.spans, size, MAX_W - (left - PAD));
                for line in &lines {
                    y += size * 1.05;
                    for p in line {
                        emit(&mut body, &Piece { x: p.x + left, ..clone_piece(p) }, y, size, color, opacity, true);
                    }
                    used_w = used_w.max(left + right(line));
                    y += size * 0.25;
                }
                if *level <= 2 {
                    y += BASE * 0.3;
                    let _ = write!(body, r#"<line x1="{left:.1}" y1="{y:.1}" x2="{:.1}" y2="{y:.1}" stroke="{color}" stroke-width="1" opacity="0.3"/>"#, PAD + MAX_W);
                    used_w = MAX_W;
                }
            }
            Kind::Paragraph | Kind::Item(..) => {
                let (indent, marker) = match b.kind {
                    Kind::Item(depth, m) => (BASE * 1.5 * (depth as f32 + 1.0), Some(m)),
                    _ => (0.0, None),
                };
                let x0 = left + indent;
                let lines = wrap(&b.spans, BASE, MAX_W - indent - (left - PAD));
                let lines = if lines.iter().all(Vec::is_empty) { vec![Vec::new()] } else { lines };
                for (i, line) in lines.iter().enumerate() {
                    y += BASE * 1.1;
                    if i == 0 {
                        let mx = x0 - BASE * 0.55;
                        match marker {
                            Some(Marker::Bullet) => {
                                let _ = write!(body, r#"<circle cx="{:.1}" cy="{:.1}" r="{:.1}" fill="{color}"/>"#, mx - BASE * 0.2, y - BASE * 0.32, BASE * 0.14);
                            }
                            Some(Marker::Number(n)) => {
                                let _ = write!(body, r#"<text x="{mx:.1}" y="{y:.1}" font-size="{BASE:.1}" fill="{color}" text-anchor="end">{n}.</text>"#);
                            }
                            Some(Marker::Task(done)) => {
                                let s = BASE * 0.7;
                                let (bx, by) = (mx - s, y - s * 0.95);
                                let _ = write!(body, r#"<rect x="{bx:.1}" y="{by:.1}" width="{s:.1}" height="{s:.1}" rx="2.5" fill="none" stroke="{color}" stroke-width="1.4"/>"#);
                                if done {
                                    let _ = write!(
                                        body,
                                        r#"<polyline points="{:.1},{:.1} {:.1},{:.1} {:.1},{:.1}" fill="none" stroke="{color}" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#,
                                        bx + s * 0.2,
                                        by + s * 0.52,
                                        bx + s * 0.42,
                                        by + s * 0.75,
                                        bx + s * 0.82,
                                        by + s * 0.25
                                    );
                                }
                            }
                            _ => {}
                        }
                    }
                    for p in line {
                        emit(&mut body, &Piece { x: p.x + x0, ..clone_piece(p) }, y, BASE, color, opacity, false);
                    }
                    used_w = used_w.max(x0 + right(line));
                    y += BASE * 0.35;
                }
            }
            Kind::Code(text) => {
                let size = BASE * 0.85;
                let cw = width("M", size, true);
                let cols = ((MAX_W - BASE) / cw).floor().max(10.0) as usize;
                let mut rows: Vec<String> = Vec::new();
                for l in text.lines() {
                    let chars: Vec<char> = l.chars().collect();
                    if chars.is_empty() {
                        rows.push(String::new());
                    }
                    for chunk in chars.chunks(cols) {
                        rows.push(chunk.iter().collect());
                    }
                }
                let h = rows.len() as f32 * size * 1.35 + BASE * 0.9;
                let w = rows.iter().map(|r| width(r, size, true)).fold(0.0, f32::max) + BASE;
                let w = w.max(MAX_W.min(260.0));
                let _ = write!(body, r#"<rect x="{left:.1}" y="{y:.1}" width="{w:.1}" height="{h:.1}" rx="6" fill="{color}" opacity="0.08"/>"#);
                let mut ty = y + BASE * 0.45;
                for r in &rows {
                    ty += size * 1.35;
                    if !r.trim().is_empty() {
                        let _ = write!(
                            body,
                            r#"<text x="{:.1}" y="{:.1}" font-size="{size:.1}" font-family="monospace" fill="{color}">{}</text>"#,
                            left + BASE * 0.5,
                            ty - size * 0.3,
                            esc(&r.replace(' ', "\u{a0}"))
                        );
                    }
                }
                used_w = used_w.max(left + w);
                y += h;
            }
            Kind::Rule => {
                y += BASE * 0.4;
                let _ = write!(body, r#"<line x1="{left:.1}" y1="{y:.1}" x2="{:.1}" y2="{y:.1}" stroke="{color}" stroke-width="1.2" opacity="0.35"/>"#, PAD + MAX_W);
                used_w = MAX_W;
                y += BASE * 0.4;
            }
            Kind::Table(rows) => {
                let ncols = rows.iter().map(Vec::len).max().unwrap_or(0);
                let cell_pad = BASE * 0.5;
                // Ancho natural de cada columna; si no caben, se reparten el ancho.
                let natural: Vec<f32> = (0..ncols)
                    .map(|c| {
                        rows.iter().filter_map(|r| r.get(c)).map(|cell| wrap(cell, BASE, f32::INFINITY).iter().map(|l| right(l)).fold(0.0, f32::max)).fold(BASE, f32::max)
                    })
                    .collect();
                let total: f32 = natural.iter().sum::<f32>() + cell_pad * 2.0 * ncols as f32;
                let avail = MAX_W - (left - PAD);
                let widths: Vec<f32> = if total <= avail {
                    natural.clone()
                } else {
                    let share = (avail - cell_pad * 2.0 * ncols as f32).max(ncols as f32 * BASE * 3.0) / natural.iter().sum::<f32>();
                    natural.iter().map(|w| (w * share).max(BASE * 3.0)).collect()
                };
                let table_w: f32 = widths.iter().sum::<f32>() + cell_pad * 2.0 * ncols as f32;
                let top = y;
                let mut row_tops = vec![y];
                for (ri, row) in rows.iter().enumerate() {
                    let wrapped: Vec<Vec<Vec<Piece>>> = (0..ncols).map(|c| row.get(c).map(|cell| wrap(cell, BASE, widths[c])).unwrap_or_default()).collect();
                    let nlines = wrapped.iter().map(Vec::len).max().unwrap_or(1).max(1);
                    let mut cx = left;
                    for (c, lines) in wrapped.iter().enumerate() {
                        let mut ly = y + cell_pad * 0.6;
                        for line in lines {
                            ly += BASE * 1.1;
                            for p in line {
                                emit(&mut body, &Piece { x: p.x + cx + cell_pad, ..clone_piece(p) }, ly, BASE, color, opacity, ri == 0);
                            }
                            ly += BASE * 0.3;
                        }
                        cx += widths[c] + cell_pad * 2.0;
                    }
                    y += nlines as f32 * BASE * 1.4 + cell_pad * 1.2;
                    row_tops.push(y);
                }
                for (i, ry) in row_tops.iter().enumerate() {
                    let (sw, op) = if i == 1 { (1.6, 0.5) } else { (1.0, 0.3) };
                    let _ = write!(body, r#"<line x1="{left:.1}" y1="{ry:.1}" x2="{:.1}" y2="{ry:.1}" stroke="{color}" stroke-width="{sw}" opacity="{op}"/>"#, left + table_w);
                }
                let mut cx = left;
                for c in 0..=ncols {
                    let _ = write!(body, r#"<line x1="{cx:.1}" y1="{top:.1}" x2="{cx:.1}" y2="{y:.1}" stroke="{color}" stroke-width="1" opacity="0.3"/>"#);
                    if c < ncols {
                        cx += widths[c] + cell_pad * 2.0;
                    }
                }
                used_w = used_w.max(left + table_w);
            }
        }
        prev = Some(&b.kind);
    }
    if let Some(top) = quote_from {
        let _ = write!(body, r#"<line x1="{PAD:.1}" y1="{top:.1}" x2="{PAD:.1}" y2="{y:.1}" stroke="{color}" stroke-width="3" opacity="0.35" stroke-linecap="round"/>"#);
    }
    let w = (used_w + PAD * 2.0).ceil().max(64.0);
    let h = (y + BASE * 0.5 + PAD).ceil().max(64.0);
    let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}">{body}</svg>"#);
    crate::svg::parse(svg.as_bytes()).map_err(|e| format!("La nota no se puede dibujar: {e}"))?;
    Ok(svg)
}

fn clone_piece(p: &Piece) -> Piece {
    Piece { x: p.x, w: p.w, text: p.text.clone(), style: p.style.clone() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lee_bloques_y_estilos() {
        let md = "# Título\n\nTexto con **negrita**, *cursiva* y `código`.\n\n- uno\n- dos\n  - dentro\n\n1. primero\n2. segundo\n\n- [x] hecho\n- [ ] pendiente\n\n> cita\n\n---\n\n```\nfn main() {}\n```\n\n| A | B |\n|---|---|\n| 1 | 2 |\n";
        let b = parse(md);
        assert_eq!(b[0].kind, Kind::Heading(1));
        assert_eq!(plain(&b[0].spans), "Título");
        assert!(b[1].spans.iter().any(|s| s.bold && s.text == "negrita"));
        assert!(b[1].spans.iter().any(|s| s.italic && s.text == "cursiva"));
        assert!(b[1].spans.iter().any(|s| s.code && s.text == "código"));
        assert_eq!(b[2].kind, Kind::Item(0, Marker::Bullet));
        assert_eq!(b[4].kind, Kind::Item(1, Marker::Bullet));
        assert_eq!(plain(&b[4].spans), "dentro");
        assert_eq!(b[5].kind, Kind::Item(0, Marker::Number(1)));
        assert_eq!(b[6].kind, Kind::Item(0, Marker::Number(2)));
        assert_eq!(b[7].kind, Kind::Item(0, Marker::Task(true)));
        assert_eq!(b[8].kind, Kind::Item(0, Marker::Task(false)));
        assert!(b[9].quote);
        assert_eq!(b[10].kind, Kind::Rule);
        assert_eq!(b[11].kind, Kind::Code("fn main() {}".into()));
        let Kind::Table(rows) = &b[12].kind else { panic!("{:?}", b[12]) };
        assert_eq!(rows.len(), 2);
        assert_eq!(plain(&rows[1][1]), "2");
    }

    #[test]
    fn la_nota_es_un_svg_valido_que_crece_con_el_texto() {
        let corta = to_svg("Hola", "#202020").unwrap();
        let tree = crate::svg::parse(corta.as_bytes()).unwrap();
        assert!(tree.size().width() < 120.0, "una palabra no ocupa todo el ancho");
        let larga = "palabra ".repeat(200);
        let tree = crate::svg::parse(to_svg(&larga, "#202020").unwrap().as_bytes()).unwrap();
        assert!(tree.size().width() <= MAX_W + 2.0 * PAD + 1.0);
        assert!(tree.size().height() > BASE * 10.0, "se parte en muchas líneas");
        assert!(to_svg("   ", "#000000").is_err());
    }

    #[test]
    fn todo_el_markdown_se_dibuja_dentro_del_lienzo() {
        let md = "# Plan\n\n## Fases\n\n1. **Diseño** con *bocetos*\n2. ~~Hacerlo todo~~ Implementar\n\n- [x] hecho\n- [ ] pendiente con [enlace](https://x.y)\n\n> Una cita larga que ocupa más de una línea en la pizarra porque tiene muchas palabras seguidas.\n\n```rust\nlet x = 1;   // espacios\n```\n\n| Componente | Coste | Notas |\n|---|---|---|\n| API | 10 € | rápida |\n| Base de datos | 25 € | con réplica en otra zona |\n\nFin 🎉";
        let svg = to_svg(md, "#1f6feb").unwrap();
        let tree = crate::svg::parse(svg.as_bytes()).unwrap();
        let r = tree.root().abs_bounding_box().unwrap();
        assert!(r.left() >= -1.0 && r.top() >= -1.0 && r.right() <= tree.size().width() + 1.0 && r.bottom() <= tree.size().height() + 1.0, "{r:?} {:?}", tree.size());
        // Los espacios del código se conservan (espacios duros).
        assert!(svg.contains("1;\u{a0}\u{a0}\u{a0}//"));
        let img = crate::svg::raster(&tree, 512).unwrap();
        assert!(img.pixels().iter().filter(|c| c.a() > 0).count() > 2000);
    }

    #[test]
    fn mide_igual_que_el_svg() {
        // Un texto largo medido aquí y por usvg deben coincidir casi del todo.
        let t = "Medir bien evita que la negrita pise lo siguiente";
        let w = width(t, BASE, false);
        let svg = format!(r##"<svg xmlns="http://www.w3.org/2000/svg" width="900" height="60"><text x="0" y="30" font-size="{BASE}" fill="#000000">{t}</text></svg>"##);
        let tree = crate::svg::parse(svg.as_bytes()).unwrap();
        let r = tree.root().abs_bounding_box().unwrap();
        assert!((r.width() - w).abs() < w * 0.03, "medido {w}, usvg {}", r.width());
    }

    /// Deja una nota de ejemplo en `target/ejemplo-ia/nota.png` para verla:
    /// `cargo test -p pizarra nota_de_ejemplo -- --ignored`.
    #[test]
    #[ignore]
    fn nota_de_ejemplo() {
        let md = "# Plan del proyecto\n\nResumen con **negrita**, *cursiva*, `código` y un [enlace](https://x.y).\n\n## Fases\n\n1. **Diseño** con bocetos\n2. ~~Hacerlo todo~~ Implementar\n   - backend\n   - frontend\n\n- [x] hecho\n- [ ] pendiente\n\n> Una cita larga que ocupa más de una línea en la pizarra porque tiene muchas palabras seguidas.\n\n```rust\nfn main() {\n    println!(\"hola\");   // espacios\n}\n```\n\n| Componente | Coste | Notas |\n|---|---|---|\n| API | 10 € | rápida |\n| Base de datos | 25 € | con réplica en otra zona y copias diarias |\n\n---\n\nFin.";
        let svg = to_svg(md, "#1d1d1f").unwrap();
        let tree = crate::svg::parse(svg.as_bytes()).unwrap();
        let img = crate::svg::raster(&tree, 1400).unwrap();
        let [w, h] = img.resolution();
        let mut rgba = Vec::new();
        for c in img.pixels() {
            // Sobre papel blanco.
            let a = c.a() as f32 / 255.0;
            let [r, g, b, _] = c.to_srgba_unmultiplied();
            let mix = |v: u8| (v as f32 * a + 255.0 * (1.0 - a)) as u8;
            rgba.extend_from_slice(&[mix(r), mix(g), mix(b), 255]);
        }
        let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/ejemplo-ia");
        std::fs::create_dir_all(&out).unwrap();
        image::RgbaImage::from_raw(w as u32, h as u32, rgba).unwrap().save(out.join("nota.png")).unwrap();
        std::fs::write(out.join("nota.svg"), svg).unwrap();
    }
}
