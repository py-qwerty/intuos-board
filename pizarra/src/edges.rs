//! Conectores entre figuras (como las flechas de draw.io): líneas que se
//! enganchan a las figuras de `nodes.rs` y las siguen cuando se mueven.
//!
//! Aquí solo hay datos y matemáticas (sin interfaz, con tests):
//!
//! - `Edge`: el conector tal como se guarda. Cada extremo (`End`) o bien va
//!   enganchado a una figura (por su `id`, no por su índice) o bien es un
//!   punto suelto del papel.
//! - `resolve`: dónde cae cada extremo AHORA (se calcula cada vez a partir de
//!   las figuras: por eso el conector las sigue sin guardar nada).
//! - `route`: el camino entre los dos extremos. Tres estilos: recto, en codo
//!   (ortogonal, el de draw.io) y curvo (Bézier).
//! - `edge_paths`: el dibujo final (línea + puntas) como lista de polilíneas.
//!   La pantalla (`app/edges_ui.rs`) y el PDF (`pdf.rs`) pintan esa misma
//!   lista, igual que con las figuras.
//! - Selección (`hit`), etiqueta (`label_rect`) y limpieza al borrar figuras
//!   (`detach_dead_ends`).

use crate::model::Item;
use crate::nodes::{self, Node, NodeKind, PathDraw, Side};
use eframe::egui::{pos2, vec2, Pos2, Rect, Vec2};
use serde::{Deserialize, Serialize};

/// Largo mínimo del tramo que sale recto de la figura antes de girar.
pub const STUB: f32 = 16.0;
/// Radio de las esquinas redondeadas del camino en codo.
pub const CORNER_RADIUS: f32 = 8.0;
/// Lo que "cuesta" un giro al buscar el camino en codo, en unidades de
/// distancia: un rodeo de hasta 200 px compensa si ahorra una esquina.
const BEND_COST: f32 = 200.0;

/// Un extremo del conector.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub enum End {
    /// Enganchado a la figura `node`. `side` es el lado elegido a mano;
    /// `None` = automático (el lado que mira hacia el otro extremo).
    /// `Some(Side::Center)` = "flotante": apunta al centro de la figura y se
    /// corta en su contorno.
    Node {
        node: u64,
        #[serde(default)]
        side: Option<Side>,
    },
    /// Suelto: un punto del papel (mundo).
    Free { p: [f32; 2] },
}

impl End {
    pub fn free(p: Pos2) -> End {
        End::Free { p: [p.x, p.y] }
    }

    /// Identificador de la figura a la que va enganchado (si lo está).
    pub fn node_id(self) -> Option<u64> {
        match self {
            End::Node { node, .. } => Some(node),
            End::Free { .. } => None,
        }
    }

    pub fn is_free(self) -> bool {
        matches!(self, End::Free { .. })
    }
}

/// Estilo del camino.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Route {
    /// Línea recta de un anclaje al otro.
    Straight,
    /// En codo: solo tramos horizontales y verticales (el de draw.io).
    #[default]
    Orthogonal,
    /// Curva suave (Bézier cúbica) que sale perpendicular a cada lado.
    Curved,
}

impl Route {
    pub const ALL: [Route; 3] = [Route::Straight, Route::Orthogonal, Route::Curved];

    pub fn label(self) -> &'static str {
        match self {
            Route::Straight => "Recta",
            Route::Orthogonal => "Codo",
            Route::Curved => "Curva",
        }
    }
}

/// Remate de un extremo.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Cap {
    #[default]
    None,
    /// Punta de flecha abierta (una V).
    Arrow,
    /// Punta de flecha maciza (un triángulo).
    FilledArrow,
    Circle,
    Diamond,
}

impl Cap {
    pub const ALL: [Cap; 5] = [Cap::None, Cap::Arrow, Cap::FilledArrow, Cap::Circle, Cap::Diamond];

    pub fn label(self) -> &'static str {
        match self {
            Cap::None => "Sin punta",
            Cap::Arrow => "Flecha",
            Cap::FilledArrow => "Flecha maciza",
            Cap::Circle => "Círculo",
            Cap::Diamond => "Rombo",
        }
    }
}

/// Un conector.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Edge {
    /// Identificador estable (de `Doc::new_id`).
    pub id: u64,
    pub from: End,
    pub to: End,
    #[serde(default)]
    pub route: Route,
    /// Solo en codo: cuánto se ha desplazado a mano el tramo central respecto
    /// a donde lo pondría el cálculo automático (mundo). Al ser un
    /// desplazamiento y no una posición fija, sigue valiendo si las figuras
    /// se mueven.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bend: Option<f32>,
    #[serde(default = "default_stroke")]
    pub stroke: [u8; 4],
    #[serde(default = "default_line_width")]
    pub line_width: f32,
    #[serde(default)]
    pub dashed: bool,
    #[serde(default)]
    pub start_cap: Cap,
    #[serde(default = "default_end_cap")]
    pub end_cap: Cap,
    /// Etiqueta sobre la línea ("HTTPS 443", "VPN IPsec"…). Una sola línea.
    #[serde(default)]
    pub label: String,
    /// Dónde va la etiqueta a lo largo del camino: 0 = inicio, 1 = final.
    #[serde(default = "default_label_t")]
    pub label_t: f32,
    #[serde(default = "default_label_size")]
    pub label_size: f32,
    /// Dónde cayeron los dos extremos la última vez que se calcularon (no se
    /// guarda en el archivo). Sirve para una sola cosa: si se borra la figura
    /// de un extremo, este se queda suelto justo donde estaba
    /// (`detach_dead_ends`). Lo refresca `sync_ends` una vez por frame.
    #[serde(skip)]
    pub last: Option<[[f32; 2]; 2]>,
}

fn default_stroke() -> [u8; 4] {
    [28, 28, 30, 255]
}
fn default_line_width() -> f32 {
    2.0
}
fn default_end_cap() -> Cap {
    Cap::Arrow
}
fn default_label_t() -> f32 {
    0.5
}
fn default_label_size() -> f32 {
    13.0
}

impl Edge {
    /// Conector nuevo con el estilo por defecto: en codo y con flecha al final.
    pub fn new(id: u64, from: End, to: End, color: [u8; 4]) -> Self {
        Edge {
            id,
            from,
            to,
            route: Route::default(),
            bend: None,
            stroke: color,
            line_width: default_line_width(),
            dashed: false,
            start_cap: Cap::None,
            end_cap: default_end_cap(),
            label: String::new(),
            label_t: default_label_t(),
            label_size: default_label_size(),
            last: None,
        }
    }

    /// Color de la etiqueta: el de la línea, pero siempre opaco.
    pub fn text_color(&self) -> [u8; 4] {
        [self.stroke[0], self.stroke[1], self.stroke[2], 255]
    }

    /// La etiqueta tal como se pinta: en una sola línea.
    pub fn label_line(&self) -> String {
        self.label.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// Le da la vuelta: el inicio pasa a ser el final (con sus puntas).
    pub fn swap_direction(&mut self) {
        std::mem::swap(&mut self.from, &mut self.to);
        std::mem::swap(&mut self.start_cap, &mut self.end_cap);
        self.label_t = 1.0 - self.label_t;
        // El tramo central es el mismo recorrido al revés: su desplazamiento
        // no cambia (está medido en el eje del papel, no en el del camino).
        if let Some(l) = &mut self.last {
            l.swap(0, 1);
        }
    }

    /// Desplaza los extremos sueltos (los enganchados siguen a su figura).
    pub fn translate_free(&mut self, d: Vec2) {
        for end in [&mut self.from, &mut self.to] {
            if let End::Free { p } = end {
                p[0] += d.x;
                p[1] += d.y;
            }
        }
    }
}

// ---------------------------------------------------------------- anclajes

/// Hacia dónde "sale" un conector enganchado a ese lado (vector unitario; la
/// Y crece hacia abajo, como en pantalla).
pub fn side_dir(s: Side) -> Vec2 {
    match s {
        Side::Top => vec2(0.0, -1.0),
        Side::Right => vec2(1.0, 0.0),
        Side::Bottom => vec2(0.0, 1.0),
        Side::Left => vec2(-1.0, 0.0),
        Side::Center => Vec2::ZERO,
    }
}

/// Caja que el camino en codo no debe pisar: la de la figura y, en los
/// iconos, también su nombre de debajo.
pub fn obstacle(n: &Node) -> Rect {
    match n.label_bounds() {
        Some(l) => n.rect().union(l),
        None => n.rect(),
    }
}

/// Contorno de la figura como polígono (para cortar las líneas en su borde).
fn outline(n: &Node) -> Vec<Pos2> {
    let r = n.rect();
    match n.kind {
        // Cajas (y los iconos y las notas, que se tratan como su caja).
        NodeKind::Rect | NodeKind::Zone | NodeKind::Icon(_) | NodeKind::PackIcon | NodeKind::Note => vec![r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom()],
        // El resto: la primera polilínea de su dibujo es la silueta.
        _ => nodes::node_paths(n).into_iter().next().map(|p| p.pts).unwrap_or_default(),
    }
}

/// Primer punto en el que el segmento `from → to` corta al polígono `poly`
/// (el más cercano a `from`).
fn first_hit(poly: &[Pos2], from: Pos2, to: Pos2) -> Option<Pos2> {
    let cross = |a: Vec2, b: Vec2| a.x * b.y - a.y * b.x;
    let r = to - from;
    let mut best: Option<f32> = None;
    for k in 0..poly.len() {
        let (q, s) = (poly[k], poly[(k + 1) % poly.len()] - poly[k]);
        let den = cross(r, s);
        if den.abs() < 1e-9 {
            continue; // paralelos
        }
        // Posición del corte a lo largo de cada segmento (0–1 = dentro).
        let t = cross(q - from, s) / den;
        let u = cross(q - from, r) / den;
        if (0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u) && best.is_none_or(|b| t < b) {
            best = Some(t);
        }
    }
    best.map(|t| from + r * t)
}

/// Punto exacto donde se engancha un conector en el lado `side` de la figura.
///
/// Parte del anclaje de `nodes.rs` (el centro de ese lado de la caja) y lo
/// corrige donde la figura no llega hasta su caja: la nube (sus "bultos"
/// quedan por dentro), el borde ondulado del documento, y los iconos por
/// abajo (el conector sale por debajo del nombre, no lo atraviesa).
pub fn anchor_pos(n: &Node, side: Side) -> Pos2 {
    let base = n.anchor(side);
    match (n.kind, side) {
        (_, Side::Center) => base,
        (k, Side::Bottom) if k.is_icon_like() => n.label_bounds().map_or(base, |l| pos2(base.x, l.max.y + 2.0)),
        (NodeKind::Cloud, _) | (NodeKind::Document, Side::Bottom) => {
            // Desde un pelín fuera de la caja hacia el centro: el primer
            // corte con la silueta es el punto del borde.
            let outside = base + side_dir(side) * 1.0;
            first_hit(&outline(n), outside, n.rect().center()).unwrap_or(base)
        }
        _ => base,
    }
}

/// Los cinco puntos de anclaje que se enseñan al acercar un conector.
pub fn anchor_dots(n: &Node) -> [(Side, Pos2); 5] {
    n.anchor_points().map(|(s, _)| (s, anchor_pos(n, s)))
}

/// El lado de la caja `me` que mira hacia la caja `other`.
///
/// Si las cajas están separadas en horizontal se usa izquierda/derecha; si lo
/// están en vertical, arriba/abajo; si en las dos (en diagonal), el eje en el
/// que estén más lejos. Si se pisan, manda la dirección entre sus centros.
pub fn facing_side(me: Rect, other: Rect) -> Side {
    // Hueco entre las dos cajas en cada eje (negativo si se solapan).
    let gap = |a0: f32, a1: f32, b0: f32, b1: f32| if b0 >= a1 { b0 - a1 } else if b1 <= a0 { a0 - b1 } else { -1.0 };
    let gx = gap(me.min.x, me.max.x, other.min.x, other.max.x);
    let gy = gap(me.min.y, me.max.y, other.min.y, other.max.y);
    let d = other.center() - me.center();
    let horizontal = match (gx >= 0.0, gy >= 0.0) {
        (true, true) => gx >= gy,
        (true, false) => true,
        (false, true) => false,
        (false, false) => d.x.abs() >= d.y.abs(),
    };
    match (horizontal, d.x >= 0.0, d.y >= 0.0) {
        (true, true, _) => Side::Right,
        (true, false, _) => Side::Left,
        (false, _, true) => Side::Bottom,
        (false, _, false) => Side::Top,
    }
}

/// Un extremo ya resuelto: dónde cae ahora mismo.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tip {
    /// El punto (mundo).
    pub p: Pos2,
    /// Hacia dónde sale el conector desde ahí (unitario). Cero si el extremo
    /// está suelto: puede salir hacia cualquier lado.
    pub dir: Vec2,
    /// Caja de la figura a la que va enganchado (lo que el camino debe rodear).
    pub rect: Option<Rect>,
}

impl Tip {
    pub fn free(p: Pos2) -> Tip {
        Tip { p, dir: Vec2::ZERO, rect: None }
    }

    /// Caja del extremo para medir huecos: la de su figura o el propio punto.
    fn area(&self) -> Rect {
        self.rect.unwrap_or(Rect::from_min_max(self.p, self.p))
    }
}

/// Calcula dónde caen los dos extremos del conector. `None` si alguno apunta
/// a una figura que ya no existe.
pub fn resolve(e: &Edge, items: &[Item]) -> Option<(Tip, Tip)> {
    // La figura de cada extremo (si va enganchado).
    let node_of = |end: End| -> Option<Option<&Node>> {
        match end {
            End::Node { node, .. } => nodes::find_node(items, node).map(Some),
            End::Free { .. } => Some(None),
        }
    };
    let (na, nb) = (node_of(e.from)?, node_of(e.to)?);
    let area = |end: End, n: Option<&Node>| match (end, n) {
        (_, Some(n)) => obstacle(n),
        (End::Free { p }, _) => Rect::from_min_max(pos2(p[0], p[1]), pos2(p[0], p[1])),
        _ => Rect::NOTHING,
    };
    let (ba, bb) = (area(e.from, na), area(e.to, nb));
    let tip = |end: End, n: Option<&Node>, mine: Rect, other: Rect| match (end, n) {
        (End::Node { side, .. }, Some(n)) => {
            // Lado elegido a mano, o el que mira hacia el otro extremo.
            let s = match side {
                Some(s) if s != Side::Center => s,
                _ => facing_side(mine, other),
            };
            Tip { p: anchor_pos(n, s), dir: side_dir(s), rect: Some(mine) }
        }
        (End::Free { p }, _) => Tip::free(pos2(p[0], p[1])),
        _ => Tip::free(mine.center()),
    };
    let (mut a, mut b) = (tip(e.from, na, ba, bb), tip(e.to, nb, bb, ba));

    // Extremo "flotante" (enganchado al centro) en una línea recta: la línea
    // apunta al centro de la figura y se corta en su contorno.
    if e.route == Route::Straight {
        let floating = |end: End, n: Option<&'_ Node>| match (end, n) {
            (End::Node { side: Some(Side::Center), .. }, Some(n)) => Some(n.rect().center()),
            _ => None,
        };
        let (ca, cb) = (floating(e.from, na), floating(e.to, nb));
        let cut = |n: Option<&Node>, center: Pos2, target: Pos2| {
            let p = n.and_then(|n| first_hit(&outline(n), target, center)).unwrap_or(center);
            (p, (target - center).normalized())
        };
        if let Some(c) = ca {
            (a.p, a.dir) = cut(na, c, cb.unwrap_or(b.p));
        }
        if let Some(c) = cb {
            (b.p, b.dir) = cut(nb, c, ca.unwrap_or(a.p));
        }
    }
    Some((a, b))
}

// ---------------------------------------------------------------- caminos

/// El camino de un conector ya calculado.
#[derive(Clone, Debug)]
pub struct Routed {
    /// La línea que se pinta (con las esquinas ya redondeadas o la curva ya
    /// troceada), del inicio al final.
    pub pts: Vec<Pos2>,
    /// Los vértices "de verdad": los dos extremos y, en codo, las esquinas.
    pub corners: Vec<Pos2>,
    /// Solo en codo: centro del tramo central (el que se puede desplazar a
    /// mano) y si ese tramo es vertical.
    pub mid: Option<(Pos2, bool)>,
}

/// Camino del conector `e` entre las figuras de `items`.
pub fn route(e: &Edge, items: &[Item]) -> Option<Routed> {
    let (a, b) = resolve(e, items)?;
    Some(route_tips(e.route, e.bend, &a, &b))
}

/// Camino entre dos extremos ya resueltos.
pub fn route_tips(route: Route, bend: Option<f32>, a: &Tip, b: &Tip) -> Routed {
    match route {
        Route::Straight => Routed { pts: vec![a.p, b.p], corners: vec![a.p, b.p], mid: None },
        Route::Curved => Routed { pts: curved(a, b), corners: vec![a.p, b.p], mid: None },
        Route::Orthogonal => {
            let mut corners = orthogonal(a, b);
            let mid = apply_bend(&mut corners, bend.unwrap_or(0.0));
            Routed { pts: round_corners(&corners, CORNER_RADIUS), corners, mid }
        }
    }
}

/// Curva de Bézier cúbica troceada en segmentos. Los puntos de control se
/// alejan de cada extremo en la dirección de su lado, así que la curva sale
/// y llega perpendicular a las figuras.
fn curved(a: &Tip, b: &Tip) -> Vec<Pos2> {
    // Cuanto más lejos están los extremos, más "tira" cada lado.
    let k = ((b.p - a.p).length() * 0.4).max(24.0);
    let (c1, c2) = (a.p + a.dir * k, b.p + b.dir * k);
    const STEPS: usize = 32;
    (0..=STEPS)
        .map(|i| {
            let t = i as f32 / STEPS as f32;
            let u = 1.0 - t;
            let w = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
            pos2(
                w[0] * a.p.x + w[1] * c1.x + w[2] * c2.x + w[3] * b.p.x,
                w[0] * a.p.y + w[1] * c1.y + w[2] * c2.y + w[3] * b.p.y,
            )
        })
        .collect()
}

/// Dónde acaba el tramo recto que sale de un extremo enganchado: fuera de su
/// caja y `STUB` más allá. Si la otra figura está justo enfrente y muy cerca,
/// el tramo se acorta a la mitad del hueco (para no pasarse de largo).
fn stub_point(t: &Tip, other: &Tip) -> Pos2 {
    let Some(r) = t.rect else { return t.p };
    if t.dir == Vec2::ZERO {
        return t.p;
    }
    let o = other.area();
    // (lo que falta para salir de la caja propia, hueco hasta la otra)
    let (exit, gap) = if t.dir.x > 0.5 {
        (r.max.x - t.p.x, o.min.x - r.max.x)
    } else if t.dir.x < -0.5 {
        (t.p.x - r.min.x, r.min.x - o.max.x)
    } else if t.dir.y > 0.5 {
        (r.max.y - t.p.y, o.min.y - r.max.y)
    } else {
        (t.p.y - r.min.y, r.min.y - o.max.y)
    };
    let stub = if gap > 0.0 { STUB.min(gap / 2.0) } else { STUB };
    t.p + t.dir * (exit.max(0.0) + stub)
}

/// ¿El tramo horizontal o vertical `p → q` atraviesa el interior de `r`?
fn seg_hits_rect(p: Pos2, q: Pos2, r: Rect) -> bool {
    let (x0, x1) = (p.x.min(q.x), p.x.max(q.x));
    let (y0, y1) = (p.y.min(q.y), p.y.max(q.y));
    x1 > r.min.x && x0 < r.max.x && y1 > r.min.y && y0 < r.max.y
}

/// Camino en codo entre dos extremos: la lista de vértices, empezando en
/// `a.p` y acabando en `b.p`, con todos los tramos horizontales o verticales.
///
/// Sale de cada figura perpendicular a su lado (un tramo recto de al menos
/// `STUB`), no atraviesa ninguna de las dos figuras y usa las menos esquinas
/// posibles.
pub fn orthogonal(a: &Tip, b: &Tip) -> Vec<Pos2> {
    let (p1, q1) = (stub_point(a, b), stub_point(b, a));
    // Las cajas, un pelín encogidas: rozar el borde no es atravesar.
    let obstacles: Vec<Rect> = [a.rect, b.rect].into_iter().flatten().map(|r| r.shrink(0.5)).collect();
    let middle = search(a, b, p1, q1, &obstacles)
        // Figuras montadas una sobre otra: no hay camino limpio; se permite pisarlas.
        .or_else(|| search(a, b, p1, q1, &[]))
        .unwrap_or_else(|| vec![p1, pos2(q1.x, p1.y), q1]);
    let mut pts = vec![a.p];
    pts.extend(middle);
    pts.push(b.p);
    simplify(pts)
}

/// Busca el mejor camino en codo de `p1` a `q1` (los finales de los tramos
/// rectos de salida).
///
/// Cómo funciona: se trazan unas pocas líneas "interesantes" horizontales y
/// verticales (las que pasan por los dos puntos, las que rodean cada figura a
/// distancia `STUB` y la que pasa por el medio del hueco entre ambas). Sus
/// cruces forman una rejilla pequeña, y sobre ella se busca el camino más
/// barato con el algoritmo de Dijkstra, donde cada giro cuesta `BEND_COST`.
/// El "estado" no es solo el cruce sino también hacia dónde se iba al llegar:
/// así se sabe cuándo hay giro y se prohíbe dar media vuelta.
fn search(a: &Tip, b: &Tip, p1: Pos2, q1: Pos2, obstacles: &[Rect]) -> Option<Vec<Pos2>> {
    use std::cmp::Reverse;
    use std::collections::BinaryHeap;

    let (ba, bb) = (a.area(), b.area());
    // Línea por el medio del hueco entre las dos cajas (si lo hay).
    let between = |a0: f32, a1: f32, b0: f32, b1: f32, fallback: f32| {
        if b0 > a1 {
            (a1 + b0) / 2.0
        } else if a0 > b1 {
            (b1 + a0) / 2.0
        } else {
            fallback
        }
    };
    let midx = between(ba.min.x, ba.max.x, bb.min.x, bb.max.x, (p1.x + q1.x) / 2.0);
    let midy = between(ba.min.y, ba.max.y, bb.min.y, bb.max.y, (p1.y + q1.y) / 2.0);
    let (mut xs, mut ys) = (vec![p1.x, q1.x, midx], vec![p1.y, q1.y, midy]);
    for r in [a.rect, b.rect].into_iter().flatten() {
        xs.extend([r.min.x - STUB, r.max.x + STUB]);
        ys.extend([r.min.y - STUB, r.max.y + STUB]);
    }
    for v in [&mut xs, &mut ys] {
        v.sort_by(f32::total_cmp);
        v.dedup_by(|p, q| (*p - *q).abs() < 0.01);
    }
    let (nx, ny) = (xs.len(), ys.len());
    let find = |v: &[f32], t: f32| v.iter().enumerate().min_by(|p, q| (p.1 - t).abs().total_cmp(&(q.1 - t).abs())).map_or(0, |(i, _)| i);
    let (sx, sy, gx, gy) = (find(&xs, p1.x), find(&ys, p1.y), find(&xs, q1.x), find(&ys, q1.y));

    // Las cuatro direcciones: derecha, abajo, izquierda, arriba. La contraria
    // de la `d` es la `(d + 2) % 4`.
    const DIRS: [(i32, i32); 4] = [(1, 0), (0, 1), (-1, 0), (0, -1)];
    let dir_idx = |d: Vec2| -> Option<usize> {
        if d.x > 0.5 {
            Some(0)
        } else if d.y > 0.5 {
            Some(1)
        } else if d.x < -0.5 {
            Some(2)
        } else if d.y < -0.5 {
            Some(3)
        } else {
            None
        }
    };
    let state = |ix: usize, iy: usize, d: usize| (ix * ny + iy) * 4 + d;
    // Costes en enteros (1/64 de píxel) para poder ordenarlos en el montón.
    let cost = |v: f32| (v * 64.0).round() as u64;
    let mut dist = vec![u64::MAX; nx * ny * 4];
    let mut prev = vec![usize::MAX; nx * ny * 4];
    let mut heap = BinaryHeap::new();
    // Se empieza "yendo" en la dirección del lado de salida. Un extremo
    // suelto puede empezar hacia donde quiera.
    let starts: Vec<usize> = dir_idx(a.dir).map_or(vec![0, 1, 2, 3], |d| vec![d]);
    for d in starts {
        let s = state(sx, sy, d);
        dist[s] = 0;
        heap.push(Reverse((0u64, s)));
    }
    while let Some(Reverse((c, s))) = heap.pop() {
        if c > dist[s] {
            continue; // ya se llegó aquí por un camino mejor
        }
        let (d, cell) = (s % 4, s / 4);
        let (ix, iy) = (cell / ny, cell % ny);
        let here = pos2(xs[ix], ys[iy]);
        for (nd, (dx, dy)) in DIRS.iter().enumerate() {
            if nd == (d + 2) % 4 {
                continue; // media vuelta: no
            }
            let (jx, jy) = (ix as i32 + dx, iy as i32 + dy);
            if jx < 0 || jy < 0 || jx >= nx as i32 || jy >= ny as i32 {
                continue;
            }
            let (jx, jy) = (jx as usize, jy as usize);
            let there = pos2(xs[jx], ys[jy]);
            if obstacles.iter().any(|r| seg_hits_rect(here, there, *r)) {
                continue;
            }
            // A igualdad de esquinas y de largo, mejor girar por el medio del
            // hueco entre las figuras (queda más equilibrado): esos tramos
            // salen un pelín más baratos.
            let on_mid = (*dx == 0 && (here.x - midx).abs() < 0.01) || (*dy == 0 && (here.y - midy).abs() < 0.01);
            let len = (there - here).length() * if on_mid { 0.97 } else { 1.0 };
            let step = cost(len) + if nd != d { cost(BEND_COST) } else { 0 };
            let ns = state(jx, jy, nd);
            if c + step < dist[ns] {
                dist[ns] = c + step;
                prev[ns] = s;
                heap.push(Reverse((c + step, ns)));
            }
        }
    }
    // Llegada: hay que entrar en la figura de destino de frente (en contra de
    // su dirección de salida). Llegar de lado cuesta una esquina más; llegar
    // de espaldas no vale.
    let want = dir_idx(-b.dir);
    let mut best: Option<(u64, usize)> = None;
    for d in 0..4 {
        let s = state(gx, gy, d);
        if dist[s] == u64::MAX {
            continue;
        }
        let extra = match want {
            Some(w) if d == w => 0,
            Some(w) if d == (w + 2) % 4 => continue,
            Some(_) => cost(BEND_COST),
            None => 0,
        };
        if best.is_none_or(|(c, _)| dist[s] + extra < c) {
            best = Some((dist[s] + extra, s));
        }
    }
    // Se deshace el camino hacia atrás, de la llegada a la salida.
    let mut s = best?.1;
    let mut out = Vec::new();
    loop {
        let cell = s / 4;
        out.push(pos2(xs[cell / ny], ys[cell % ny]));
        if prev[s] == usize::MAX {
            break;
        }
        s = prev[s];
    }
    out.reverse();
    Some(out)
}

/// Quita los puntos repetidos y los que están en medio de un tramo recto.
fn simplify(pts: Vec<Pos2>) -> Vec<Pos2> {
    let mut out: Vec<Pos2> = Vec::with_capacity(pts.len());
    for p in pts {
        if out.last().is_some_and(|l| (*l - p).length() < 0.01) {
            continue;
        }
        while out.len() >= 2 {
            let (a, b) = (out[out.len() - 2], out[out.len() - 1]);
            let (u, v) = (b - a, p - b);
            // `b` sobra si a → b → p van en línea recta y en el mismo sentido.
            if (u.x * v.y - u.y * v.x).abs() < 0.01 && u.dot(v) > 0.0 {
                out.pop();
            } else {
                break;
            }
        }
        out.push(p);
    }
    out
}

/// Índice del tramo central de un camino en codo (el que se puede desplazar)
/// y si es vertical. Hace falta que tenga un tramo antes y otro después.
fn mid_segment(corners: &[Pos2]) -> Option<(usize, bool)> {
    let segs = corners.len().checked_sub(1)?;
    if segs < 3 {
        return None;
    }
    let k = segs / 2;
    let d = corners[k + 1] - corners[k];
    Some((k, d.x.abs() < d.y.abs()))
}

/// Desplaza el tramo central `offset` en perpendicular (los tramos vecinos se
/// alargan o se encogen). Devuelve el centro de ese tramo y si es vertical.
fn apply_bend(corners: &mut [Pos2], offset: f32) -> Option<(Pos2, bool)> {
    let (k, vertical) = mid_segment(corners)?;
    for p in &mut corners[k..=k + 1] {
        if vertical {
            p.x += offset;
        } else {
            p.y += offset;
        }
    }
    Some((corners[k] + (corners[k + 1] - corners[k]) / 2.0, vertical))
}

/// Redondea las esquinas de una línea quebrada: cada vértice se sustituye por
/// una curvita que empieza y acaba a `radius` de él (o a la mitad del tramo,
/// si es más corto).
pub fn round_corners(corners: &[Pos2], radius: f32) -> Vec<Pos2> {
    if corners.len() < 3 {
        return corners.to_vec();
    }
    let mut out = vec![corners[0]];
    for k in 1..corners.len() - 1 {
        let (prev, v, next) = (corners[k - 1], corners[k], corners[k + 1]);
        let (din, dout) = ((prev - v).length(), (next - v).length());
        let r = radius.min(din / 2.0).min(dout / 2.0);
        if r < 0.5 {
            out.push(v);
            continue;
        }
        let (p0, p1) = (v + (prev - v) / din * r, v + (next - v) / dout * r);
        // Bézier cuadrática p0 → (v) → p1.
        const STEPS: usize = 6;
        for i in 0..=STEPS {
            let t = i as f32 / STEPS as f32;
            let u = 1.0 - t;
            out.push(pos2(u * u * p0.x + 2.0 * u * t * v.x + t * t * p1.x, u * u * p0.y + 2.0 * u * t * v.y + t * t * p1.y));
        }
    }
    out.push(corners[corners.len() - 1]);
    out
}

// ---------------------------------------------------------------- medir sobre la línea

/// Largo total de una línea quebrada.
pub fn length(pts: &[Pos2]) -> f32 {
    pts.windows(2).map(|w| (w[1] - w[0]).length()).sum()
}

/// Punto que está a distancia `d` del principio, andando por la línea.
pub fn point_at(pts: &[Pos2], d: f32) -> Pos2 {
    let mut left = d.max(0.0);
    for w in pts.windows(2) {
        let len = (w[1] - w[0]).length();
        if left <= len && len > 0.0 {
            return w[0] + (w[1] - w[0]) * (left / len);
        }
        left -= len;
    }
    pts.last().copied().unwrap_or(Pos2::ZERO)
}

/// Distancia de `p` al segmento `a → b` y en qué fracción (0–1) del segmento
/// cae el punto más cercano.
fn dist_to_segment(p: Pos2, a: Pos2, b: Pos2) -> (f32, f32) {
    let ab = b - a;
    let len2 = ab.length_sq();
    let t = if len2 > 0.0 { ((p - a).dot(ab) / len2).clamp(0.0, 1.0) } else { 0.0 };
    ((a + ab * t - p).length(), t)
}

/// Distancia de `p` a la línea quebrada.
pub fn distance(pts: &[Pos2], p: Pos2) -> f32 {
    match pts {
        [] => f32::MAX,
        [only] => (*only - p).length(),
        _ => pts.windows(2).map(|w| dist_to_segment(p, w[0], w[1]).0).fold(f32::MAX, f32::min),
    }
}

/// En qué fracción (0–1) del recorrido cae el punto de la línea más cercano
/// a `p`. Es lo que se guarda al arrastrar la etiqueta.
pub fn nearest_t(pts: &[Pos2], p: Pos2) -> f32 {
    let total = length(pts);
    if total <= 0.0 {
        return 0.5;
    }
    let (mut best, mut walked) = ((f32::MAX, 0.0), 0.0);
    for w in pts.windows(2) {
        let len = (w[1] - w[0]).length();
        let (d, t) = dist_to_segment(p, w[0], w[1]);
        if d < best.0 {
            best = (d, walked + len * t);
        }
        walked += len;
    }
    (best.1 / total).clamp(0.0, 1.0)
}

/// La línea sin sus primeros `start` y sus últimos `end` de recorrido.
fn trim(pts: &[Pos2], start: f32, end: f32) -> Vec<Pos2> {
    let total = length(pts);
    if start + end <= 0.0 || start + end >= total {
        return pts.to_vec();
    }
    let (from, to) = (start, total - end);
    let mut out = vec![point_at(pts, from)];
    let mut walked = 0.0;
    for w in pts.windows(2) {
        walked += (w[1] - w[0]).length();
        if walked > from && walked < to {
            out.push(w[1]);
        }
    }
    out.push(point_at(pts, to));
    out
}

// ---------------------------------------------------------------- dibujo

/// Largo de una punta para una línea de grosor `w`.
pub fn cap_len(w: f32) -> f32 {
    7.0 + 2.5 * w
}

/// Cuánto hay que acortar la línea para que no asome por la punta.
fn cap_inset(cap: Cap, w: f32) -> f32 {
    let l = cap_len(w);
    match cap {
        Cap::None | Cap::Arrow => 0.0,
        Cap::FilledArrow | Cap::Diamond => l * 0.8,
        Cap::Circle => l * 0.3,
    }
}

/// Dibujo de una punta colocada en `tip`. `u` es la dirección en la que
/// "apunta" (unitario): la del final de la línea.
fn cap_path(cap: Cap, tip: Pos2, u: Vec2, color: [u8; 4], w: f32) -> Option<PathDraw> {
    let l = cap_len(w);
    let n = vec2(-u.y, u.x) * (l * 0.38); // medio ancho, en perpendicular
    let solid = |pts: Vec<Pos2>, hub: Pos2| PathDraw { pts, closed: true, fill: Some(color), stroke: None, width: 0.0, dashed: false, hub: Some(hub) };
    match cap {
        Cap::None => None,
        Cap::Arrow => Some(PathDraw { pts: vec![tip - u * l + n, tip, tip - u * l - n], closed: false, fill: None, stroke: Some(color), width: w, dashed: false, hub: None }),
        Cap::FilledArrow => Some(solid(vec![tip, tip - u * l + n, tip - u * l - n], tip - u * (l * 0.6))),
        Cap::Diamond => Some(solid(vec![tip, tip - u * (l / 2.0) + n, tip - u * l, tip - u * (l / 2.0) - n], tip - u * (l / 2.0))),
        Cap::Circle => {
            let (r, c) = (l * 0.3, tip - u * (l * 0.3));
            let pts = (0..20).map(|k| c + Vec2::angled(std::f32::consts::TAU * k as f32 / 20.0) * r).collect();
            Some(solid(pts, c))
        }
    }
}

/// El dibujo completo del conector (sin la etiqueta): la línea y sus puntas.
/// Las puntas tocan justo el borde de la figura.
pub fn edge_paths(e: &Edge, r: &Routed) -> Vec<PathDraw> {
    let pts = &r.pts;
    if pts.len() < 2 {
        return Vec::new();
    }
    let total = length(pts);
    let w = e.line_width;
    // Dirección de cada punta: la de la línea en su último trocito (medida
    // sobre el largo de la punta, para que en las curvas quede bien alineada).
    let back = cap_len(w).min(total);
    let dir = |tip: Pos2, inner: Pos2| (tip - inner).normalized();
    let (first, last) = (pts[0], pts[pts.len() - 1]);
    let (u_start, u_end) = (dir(first, point_at(pts, back)), dir(last, point_at(pts, total - back)));
    let line = trim(pts, cap_inset(e.start_cap, w), cap_inset(e.end_cap, w));
    let mut out = vec![PathDraw { pts: line, closed: false, fill: None, stroke: Some(e.stroke), width: w, dashed: e.dashed, hub: None }];
    out.extend(cap_path(e.start_cap, first, u_start, e.stroke, w));
    out.extend(cap_path(e.end_cap, last, u_end, e.stroke, w));
    out
}

/// Centro de la etiqueta (mundo).
pub fn label_center(e: &Edge, r: &Routed) -> Pos2 {
    point_at(&r.pts, length(&r.pts) * e.label_t.clamp(0.0, 1.0))
}

/// Caja del fondo de la etiqueta (la "pastilla" del color del papel que la
/// mantiene legible sobre la línea). `text_w` es el ancho del texto, que
/// depende de la fuente: la pantalla y el PDF miden cada uno con la suya.
pub fn label_pill(e: &Edge, r: &Routed, text_w: f32) -> Rect {
    let s = e.label_size;
    Rect::from_center_size(label_center(e, r), vec2(text_w + s * 0.8, s * 1.5))
}

/// Caja aproximada de la etiqueta sin conocer la fuente (para seleccionar y
/// para calcular lo que ocupa el dibujo). `None` si no tiene etiqueta.
pub fn label_rect(e: &Edge, r: &Routed) -> Option<Rect> {
    let text = e.label_line();
    (!text.is_empty()).then(|| label_pill(e, r, text.chars().count() as f32 * e.label_size * 0.55))
}

/// Caja que envuelve todo lo que se pinta del conector.
pub fn bounds(e: &Edge, r: &Routed) -> Rect {
    let mut b = Rect::NOTHING;
    for p in &r.pts {
        b.extend_with(*p);
    }
    let b = b.expand(cap_len(e.line_width) * 0.5 + e.line_width);
    match label_rect(e, r) {
        Some(l) => b.union(l),
        None => b,
    }
}

/// ¿El punto `p` (mundo) toca el conector (su línea o su etiqueta)? `tol` es
/// el margen de error, en unidades del mundo.
pub fn hit(e: &Edge, r: &Routed, p: Pos2, tol: f32) -> bool {
    distance(&r.pts, p) <= tol + e.line_width / 2.0 || label_rect(e, r).is_some_and(|l| l.expand(tol).contains(p))
}

/// Lo mismo, calculando antes el camino.
pub fn hit_at(e: &Edge, items: &[Item], p: Pos2, tol: f32) -> bool {
    route(e, items).is_some_and(|r| hit(e, &r, p, tol))
}

/// Índices de los conectores que pasan por `p` (para la goma).
pub fn hit_indices(items: &[Item], p: Pos2, tol: f32) -> Vec<usize> {
    items.iter().enumerate().filter(|(_, it)| matches!(it, Item::Edge(e) if hit_at(e, items, p, tol))).map(|(i, _)| i).collect()
}

// ---------------------------------------------------------------- consultas sobre el documento

/// Apunta en cada conector dónde caen ahora sus extremos (`Edge::last`).
/// Se llama una vez por frame; es barato.
pub fn sync_ends(items: &mut [Item]) {
    let now: Vec<(usize, [[f32; 2]; 2])> = items
        .iter()
        .enumerate()
        .filter_map(|(i, it)| match it {
            Item::Edge(e) => resolve(e, items).map(|(a, b)| (i, [[a.p.x, a.p.y], [b.p.x, b.p.y]])),
            _ => None,
        })
        .collect();
    for (i, ends) in now {
        if let Item::Edge(e) = &mut items[i] {
            e.last = Some(ends);
        }
    }
}

/// Después de borrar figuras: los extremos que apuntaban a una figura que ya
/// no existe se quedan sueltos donde estaban; si un conector se queda sin
/// NINGUNA de sus dos figuras (o no se sabe dónde estaba), se borra.
/// Devuelve cuántos conectores ha borrado.
pub fn detach_dead_ends(items: &mut Vec<Item>) -> usize {
    let ids: Vec<u64> = items.iter().filter_map(|it| if let Item::Node(n) = it { Some(n.id) } else { None }).collect();
    let dead = |end: End| end.node_id().is_some_and(|id| !ids.contains(&id));
    let before = items.len();
    items.retain_mut(|it| {
        let Item::Edge(e) = it else { return true };
        let (da, db) = (dead(e.from), dead(e.to));
        if !da && !db {
            return true;
        }
        let Some(last) = e.last.filter(|_| !(da && db)) else { return false };
        if da {
            e.from = End::Free { p: last[0] };
        }
        if db {
            e.to = End::Free { p: last[1] };
        }
        true
    });
    before - items.len()
}

/// ¿Se mueve el conector con una zona de caja `zone`? Sí cuando tiene algún
/// extremo suelto y todos sus extremos sueltos caen dentro de ella (los
/// enganchados ya siguen a su figura).
pub fn carried_by_zone(e: &Edge, zone: Rect) -> bool {
    let free: Vec<Pos2> = [e.from, e.to].into_iter().filter_map(|end| if let End::Free { p } = end { Some(pos2(p[0], p[1])) } else { None }).collect();
    !free.is_empty() && free.iter().all(|p| zone.contains(*p))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Doc;

    /// Documento con cajas de 100×60 cuya esquina de arriba a la izquierda
    /// está en cada posición dada. Sus identificadores son 1, 2, 3…
    fn boxes(at: &[(f32, f32)]) -> Doc {
        let mut doc = Doc::default();
        for &(x, y) in at {
            let id = doc.new_id();
            let mut n = Node::new(id, NodeKind::Rect, pos2(0.0, 0.0), [0, 0, 0, 255]);
            n.rect = [x, y, 100.0, 60.0];
            doc.items.push(Item::Node(n));
        }
        doc
    }

    fn attached(node: u64, side: Option<Side>) -> End {
        End::Node { node, side }
    }

    fn edge(from: End, to: End) -> Edge {
        Edge::new(99, from, to, [0, 0, 0, 255])
    }

    /// Número de esquinas de un camino en codo.
    fn bends(r: &Routed) -> usize {
        r.corners.len() - 2
    }

    fn axis_aligned(corners: &[Pos2]) -> bool {
        corners.windows(2).all(|w| (w[0].x - w[1].x).abs() < 0.01 || (w[0].y - w[1].y).abs() < 0.01)
    }

    /// ¿Algún tramo atraviesa el interior de alguna de las cajas?
    fn crosses(corners: &[Pos2], doc: &Doc) -> bool {
        doc.items.iter().any(|it| match it {
            Item::Node(n) => corners.windows(2).any(|w| seg_hits_rect(w[0], w[1], n.rect().shrink(1.0))),
            _ => false,
        })
    }

    #[test]
    fn facing_boxes_get_a_straight_line_between_the_sides_that_face_each_other() {
        let doc = boxes(&[(0.0, 0.0), (300.0, 0.0)]);
        let r = route(&edge(attached(1, None), attached(2, None)), &doc.items).unwrap();
        // Lado derecho de la primera → lado izquierdo de la segunda, sin esquinas.
        assert_eq!(r.corners, vec![pos2(100.0, 30.0), pos2(300.0, 30.0)]);
        assert_eq!(bends(&r), 0);
        assert!(r.mid.is_none());
    }

    #[test]
    fn orthogonal_leaves_and_arrives_perpendicular_with_a_stub() {
        // La segunda caja, a la derecha y más abajo: una Z con dos esquinas.
        let doc = boxes(&[(0.0, 0.0), (300.0, 200.0)]);
        let r = route(&edge(attached(1, Some(Side::Right)), attached(2, Some(Side::Left))), &doc.items).unwrap();
        let c = &r.corners;
        assert!(axis_aligned(c), "{c:?}");
        assert_eq!(bends(&r), 2, "{c:?}");
        // Sale hacia la derecha y entra hacia la derecha (por la izquierda).
        let (first, last) = (c[1] - c[0], c[c.len() - 1] - c[c.len() - 2]);
        assert!(first.x >= STUB && first.y == 0.0, "sale perpendicular al lado derecho: {first:?}");
        assert!(last.x >= STUB && last.y == 0.0, "entra perpendicular al lado izquierdo: {last:?}");
        // El tramo vertical va por el medio del hueco entre las dos cajas.
        assert_eq!(c[1].x, 200.0);
        assert_eq!(r.mid, Some((pos2(200.0, 130.0), true)));
        assert!(!crosses(c, &doc));
        // La línea que se pinta lleva las esquinas redondeadas: más puntos,
        // mismos extremos, y ninguno se sale de la caja del camino.
        assert!(r.pts.len() > c.len());
        assert_eq!((r.pts[0], *r.pts.last().unwrap()), (c[0], *c.last().unwrap()));
        assert!(length(&r.pts) < length(c));
    }

    #[test]
    fn perpendicular_sides_need_a_single_bend() {
        let doc = boxes(&[(0.0, 0.0), (300.0, 200.0)]);
        // Derecha de la primera → arriba de la segunda: una L.
        let r = route(&edge(attached(1, Some(Side::Right)), attached(2, Some(Side::Top))), &doc.items).unwrap();
        assert_eq!(r.corners, vec![pos2(100.0, 30.0), pos2(350.0, 30.0), pos2(350.0, 200.0)]);
        assert!(r.mid.is_none(), "una L no tiene tramo central que mover");
    }

    #[test]
    fn auto_sides_never_need_more_than_three_bends_and_never_cross_the_boxes() {
        // La segunda caja, dando la vuelta alrededor de la primera.
        for (x, y) in [(300.0, 0.0), (300.0, 200.0), (0.0, 200.0), (-300.0, 200.0), (-300.0, 0.0), (-300.0, -200.0), (0.0, -200.0), (300.0, -200.0), (150.0, 90.0), (120.0, -100.0)] {
            let doc = boxes(&[(0.0, 0.0), (x, y)]);
            let r = route(&edge(attached(1, None), attached(2, None)), &doc.items).unwrap();
            assert!(axis_aligned(&r.corners), "({x}, {y}): {:?}", r.corners);
            assert!(bends(&r) <= 3, "({x}, {y}): {:?}", r.corners);
            assert!(!crosses(&r.corners, &doc), "({x}, {y}): {:?}", r.corners);
        }
    }

    #[test]
    fn awkward_sides_go_around_both_boxes() {
        let doc = boxes(&[(0.0, 0.0), (300.0, 0.0)]);
        // Los dos por la izquierda: hay que rodear la primera caja.
        for (sa, sb) in [(Side::Left, Side::Left), (Side::Right, Side::Right), (Side::Left, Side::Right), (Side::Top, Side::Bottom), (Side::Bottom, Side::Left)] {
            let r = route(&edge(attached(1, Some(sa)), attached(2, Some(sb))), &doc.items).unwrap();
            let c = &r.corners;
            assert!(axis_aligned(c), "{sa:?}→{sb:?}: {c:?}");
            assert!(!crosses(c, &doc), "{sa:?}→{sb:?}: {c:?}");
            assert!(bends(&r) <= 4, "{sa:?}→{sb:?}: {c:?}");
            // Sale y entra perpendicular al lado pedido.
            assert_eq!((c[1] - c[0]).normalized(), side_dir(sa), "{sa:?}→{sb:?}: {c:?}");
            assert_eq!((c[c.len() - 2] - c[c.len() - 1]).normalized(), side_dir(sb), "{sa:?}→{sb:?}: {c:?}");
        }
    }

    #[test]
    fn boxes_very_close_together_share_the_gap() {
        // Solo 10 px de hueco: los tramos de salida se acortan a 5 cada uno.
        let doc = boxes(&[(0.0, 0.0), (110.0, 100.0)]);
        let r = route(&edge(attached(1, Some(Side::Right)), attached(2, Some(Side::Left))), &doc.items).unwrap();
        assert!(axis_aligned(&r.corners) && !crosses(&r.corners, &doc), "{:?}", r.corners);
        assert_eq!(bends(&r), 2);
        assert_eq!(r.corners[1].x, 105.0);
    }

    #[test]
    fn a_free_end_is_reached_without_a_forced_direction() {
        let doc = boxes(&[(0.0, 0.0)]);
        let r = route(&edge(attached(1, None), End::free(pos2(400.0, 200.0))), &doc.items).unwrap();
        // Sale por la derecha (el lado que mira al punto) y llega con una esquina.
        assert_eq!(r.corners, vec![pos2(100.0, 30.0), pos2(400.0, 30.0), pos2(400.0, 200.0)]);
        // Dos puntos sueltos: una L.
        let free = route(&edge(End::free(pos2(0.0, 0.0)), End::free(pos2(50.0, 80.0))), &[]).unwrap();
        assert_eq!(bends(&free), 1);
    }

    #[test]
    fn the_middle_segment_can_be_shifted_by_hand() {
        let doc = boxes(&[(0.0, 0.0), (300.0, 200.0)]);
        let mut e = edge(attached(1, Some(Side::Right)), attached(2, Some(Side::Left)));
        e.bend = Some(40.0);
        let r = route(&e, &doc.items).unwrap();
        assert!(axis_aligned(&r.corners));
        assert_eq!((r.corners[1].x, r.corners[2].x), (240.0, 240.0));
        assert_eq!(r.mid, Some((pos2(240.0, 130.0), true)));
        // Los extremos no se mueven.
        assert_eq!((r.corners[0], r.corners[3]), (pos2(100.0, 30.0), pos2(300.0, 230.0)));
    }

    #[test]
    fn endpoints_follow_their_nodes() {
        let mut doc = boxes(&[(0.0, 0.0), (300.0, 0.0)]);
        let e = edge(attached(1, None), attached(2, Some(Side::Top)));
        let before = resolve(&e, &doc.items).unwrap();
        assert_eq!((before.0.p, before.1.p), (pos2(100.0, 30.0), pos2(350.0, 0.0)));
        // Se mueve la segunda caja (como hace «Mover», o una zona que la lleva).
        nodes::translate_item(&mut doc.items[1], vec2(50.0, 400.0));
        let after = resolve(&e, &doc.items).unwrap();
        assert_eq!(after.1.p, pos2(400.0, 400.0), "el extremo va con su figura");
        // El lado automático de la primera cambia: ahora la otra está debajo.
        assert_eq!((after.0.p, after.0.dir), (pos2(50.0, 60.0), vec2(0.0, 1.0)));
        // Y al cambiarla de tamaño, también.
        if let Item::Node(n) = &mut doc.items[1] {
            n.rect[2] = 200.0;
        }
        assert_eq!(resolve(&e, &doc.items).unwrap().1.p, pos2(450.0, 400.0));
    }

    #[test]
    fn straight_and_curved_routes() {
        let doc = boxes(&[(0.0, 0.0), (300.0, 200.0)]);
        let mut e = edge(attached(1, Some(Side::Right)), attached(2, Some(Side::Top)));
        e.route = Route::Straight;
        assert_eq!(route(&e, &doc.items).unwrap().pts, vec![pos2(100.0, 30.0), pos2(350.0, 200.0)]);
        e.route = Route::Curved;
        let r = route(&e, &doc.items).unwrap();
        assert_eq!((r.pts[0], *r.pts.last().unwrap()), (pos2(100.0, 30.0), pos2(350.0, 200.0)));
        // Tangentes perpendiculares a los lados: sale en horizontal y llega en vertical.
        let (first, last) = ((r.pts[1] - r.pts[0]).normalized(), (r.pts[r.pts.len() - 1] - r.pts[r.pts.len() - 2]).normalized());
        assert!(first.x > 0.99 && last.y > 0.99, "{first:?} {last:?}");
    }

    #[test]
    fn a_floating_end_is_clipped_at_the_outline() {
        let mut doc = boxes(&[(0.0, 0.0), (300.0, 0.0)]);
        if let Item::Node(n) = &mut doc.items[1] {
            n.kind = NodeKind::Ellipse;
        }
        let mut e = edge(attached(1, Some(Side::Center)), attached(2, Some(Side::Center)));
        e.route = Route::Straight;
        let (a, b) = resolve(&e, &doc.items).unwrap();
        // De centro a centro, cortada en el borde de cada figura.
        assert!((a.p - pos2(100.0, 30.0)).length() < 0.01, "{:?}", a.p);
        assert!((b.p - pos2(300.0, 30.0)).length() < 0.5, "{:?}", b.p);
        // En diagonal, el corte con la elipse cae sobre la elipse.
        nodes::translate_item(&mut doc.items[1], vec2(0.0, 200.0));
        let (_, b) = resolve(&e, &doc.items).unwrap();
        let (c, rx, ry) = (pos2(350.0, 230.0), 50.0, 30.0);
        let k = ((b.p.x - c.x) / rx).powi(2) + ((b.p.y - c.y) / ry).powi(2);
        assert!((k - 1.0).abs() < 0.02, "sobre la elipse: {k}");
    }

    #[test]
    fn cloud_and_icon_anchors_sit_on_what_is_drawn() {
        let mut cloud = Node::new(1, NodeKind::Cloud, pos2(0.0, 0.0), [0, 0, 0, 255]);
        cloud.rect = [0.0, 0.0, 200.0, 100.0];
        // El "bulto" de la derecha de la nube queda por dentro de su caja.
        let right = anchor_pos(&cloud, Side::Right);
        assert!(right.x < 199.0 && right.x > 150.0 && (right.y - 50.0).abs() < 0.01, "{right:?}");
        // Un icono con nombre: por abajo se sale por debajo del nombre.
        let icon = Node::new(2, NodeKind::Icon(crate::icons::IconKind::Server), pos2(0.0, 0.0), [0, 0, 0, 255]);
        assert!(!icon.text.is_empty());
        assert!(anchor_pos(&icon, Side::Bottom).y > icon.rect().max.y + icon.text_size);
        assert_eq!(anchor_pos(&icon, Side::Top), icon.rect().center_top());
        // Un icono importado (AWS, Azure…) se comporta igual, y su nombre
        // cuenta como obstáculo para los conectores en codo.
        let pack = Node::new_pack(3, "AWS/eks.svg", "Amazon Elastic Kubernetes Service", pos2(0.0, 0.0), [0, 0, 0, 255]);
        let label = pack.label_bounds().unwrap();
        assert_eq!(anchor_pos(&pack, Side::Bottom), pos2(0.0, label.max.y + 2.0));
        assert_eq!(anchor_pos(&pack, Side::Top), pack.rect().center_top());
        assert!(obstacle(&pack).contains_rect(label));
        assert_eq!(outline(&pack).len(), 4, "se recorta contra su caja");
    }

    #[test]
    fn deleting_a_node_detaches_or_deletes_its_edges() {
        let mut doc = boxes(&[(0.0, 0.0), (300.0, 0.0), (0.0, 300.0)]);
        doc.items.push(Item::Edge(edge(attached(1, None), attached(2, None)))); // 1 → 2
        doc.items.push(Item::Edge(edge(attached(2, None), attached(3, None)))); // 2 → 3
        doc.items.push(Item::Edge(edge(attached(1, None), End::free(pos2(-50.0, -50.0)))));
        sync_ends(&mut doc.items);
        // Se borra la caja 2: sus dos conectores se quedan con ese extremo suelto.
        doc.items.remove(1);
        assert_eq!(detach_dead_ends(&mut doc.items), 0);
        let edges: Vec<&Edge> = doc.items.iter().filter_map(|it| if let Item::Edge(e) = it { Some(e) } else { None }).collect();
        assert_eq!(edges.len(), 3);
        assert_eq!((edges[0].from, edges[0].to), (attached(1, None), End::free(pos2(300.0, 30.0))), "suelto donde estaba");
        assert_eq!(edges[1].to, attached(3, None));
        assert!(edges[1].from.is_free());
        // Todo sigue pudiéndose dibujar.
        assert!(doc.items.iter().all(|it| !matches!(it, Item::Edge(e) if route(e, &doc.items).is_none())));
        // Se borran las otras dos cajas: el conector 1 → (suelto) pierde su
        // única figura y se queda de flecha suelta; no hay ninguno con las dos
        // figuras muertas a la vez... salvo que se borren juntas:
        let mut both = boxes(&[(0.0, 0.0), (300.0, 0.0)]);
        both.items.push(Item::Edge(edge(attached(1, None), attached(2, None))));
        sync_ends(&mut both.items);
        both.items.retain(|it| !matches!(it, Item::Node(_)));
        assert_eq!(detach_dead_ends(&mut both.items), 1);
        assert!(both.items.is_empty());
        // Sin saber dónde estaba el extremo (nunca se calculó), se borra.
        let mut unknown = boxes(&[(0.0, 0.0), (300.0, 0.0)]);
        unknown.items.push(Item::Edge(edge(attached(1, None), attached(2, None))));
        unknown.items.remove(0);
        assert_eq!(detach_dead_ends(&mut unknown.items), 1);
    }

    #[test]
    fn hit_testing_follows_the_line_and_the_label() {
        let doc = boxes(&[(0.0, 0.0), (300.0, 200.0)]);
        let mut e = edge(attached(1, Some(Side::Right)), attached(2, Some(Side::Left)));
        let r = route(&e, &doc.items).unwrap();
        // Camino: (100,30) → (200,30) → (200,230) → (300,230).
        assert!(hit(&e, &r, pos2(150.0, 33.0), 6.0));
        assert!(hit(&e, &r, pos2(204.0, 120.0), 6.0));
        assert!(!hit(&e, &r, pos2(150.0, 60.0), 6.0), "lejos de la línea");
        assert!(!hit(&e, &r, pos2(260.0, 120.0), 6.0), "dentro de la caja del camino pero lejos de la línea");
        // Con etiqueta, también cuenta su pastilla (en el medio del camino).
        e.label = "HTTPS 443".into();
        assert_eq!(label_center(&e, &r).x, 200.0);
        assert!(hit(&e, &r, pos2(225.0, label_center(&e, &r).y), 6.0));
        assert!(bounds(&e, &r).contains_rect(label_rect(&e, &r).unwrap()));
        // Y por índice, para la goma.
        let mut items = doc.items.clone();
        items.push(Item::Edge(e));
        assert_eq!(hit_indices(&items, pos2(150.0, 30.0), 4.0), vec![2]);
        assert!(hit_indices(&items, pos2(150.0, 90.0), 4.0).is_empty());
    }

    #[test]
    fn label_position_runs_along_the_path() {
        let pts = [pos2(0.0, 0.0), pos2(100.0, 0.0), pos2(100.0, 100.0)];
        assert_eq!(length(&pts), 200.0);
        assert_eq!(point_at(&pts, 150.0), pos2(100.0, 50.0));
        assert!((nearest_t(&pts, pos2(110.0, 50.0)) - 0.75).abs() < 1e-4);
        assert_eq!(nearest_t(&pts, pos2(-30.0, -5.0)), 0.0);
        assert_eq!(trim(&pts, 10.0, 20.0), vec![pos2(10.0, 0.0), pos2(100.0, 0.0), pos2(100.0, 80.0)]);
    }

    #[test]
    fn caps_touch_the_node_border_and_the_line_is_trimmed_under_solid_ones() {
        let doc = boxes(&[(0.0, 0.0), (300.0, 0.0)]);
        let mut e = edge(attached(1, None), attached(2, None));
        let r = route(&e, &doc.items).unwrap();
        // Por defecto: línea + flecha abierta al final, con la punta en el borde.
        let paths = edge_paths(&e, &r);
        assert_eq!(paths.len(), 2);
        assert_eq!(paths[1].pts[1], pos2(300.0, 30.0));
        assert!(paths[1].pts[0].x < 300.0 && !paths[1].closed);
        assert_eq!(*paths[0].pts.last().unwrap(), pos2(300.0, 30.0));
        // Maciza al final y círculo al principio: la línea se acorta por los dos lados.
        e.end_cap = Cap::FilledArrow;
        e.start_cap = Cap::Circle;
        let paths = edge_paths(&e, &r);
        assert_eq!(paths.len(), 3);
        assert!(paths[0].pts[0].x > 100.0 && paths[0].pts.last().unwrap().x < 300.0);
        assert!(paths[2].closed && paths[2].fill.is_some() && paths[2].pts[0] == pos2(300.0, 30.0));
        // El círculo toca el borde de la primera caja sin meterse en ella.
        let min_x = paths[1].pts.iter().map(|p| p.x).fold(f32::MAX, f32::min);
        assert!((min_x - 100.0).abs() < 0.01, "{min_x}");
        // A rayas: solo la línea, no las puntas.
        e.dashed = true;
        let paths = edge_paths(&e, &r);
        assert!(paths[0].dashed && !paths[1].dashed && !paths[2].dashed);
    }

    #[test]
    fn swapping_direction_keeps_the_drawing() {
        let doc = boxes(&[(0.0, 0.0), (300.0, 200.0)]);
        let mut e = edge(attached(1, Some(Side::Right)), attached(2, Some(Side::Left)));
        e.label_t = 0.25;
        let before = route(&e, &doc.items).unwrap();
        let label = label_center(&e, &before);
        e.swap_direction();
        assert_eq!((e.from, e.start_cap, e.end_cap), (attached(2, Some(Side::Left)), Cap::Arrow, Cap::None));
        let after = route(&e, &doc.items).unwrap();
        let mut back = after.corners.clone();
        back.reverse();
        assert_eq!(back, before.corners);
        assert!((label_center(&e, &after) - label).length() < 0.01, "la etiqueta no se mueve");
    }

    #[test]
    fn edges_survive_a_save_and_load_and_old_files_still_open() {
        let mut doc = boxes(&[(0.0, 0.0), (300.0, 200.0)]);
        let id = doc.new_id();
        let mut e = Edge::new(id, attached(1, Some(Side::Right)), attached(2, None), [1, 2, 3, 200]);
        e.label = "VPN IPsec".into();
        e.route = Route::Curved;
        e.dashed = true;
        e.start_cap = Cap::Diamond;
        e.bend = Some(12.5);
        e.label_t = 0.3;
        doc.items.push(Item::Edge(e.clone()));
        doc.items.push(Item::Edge(Edge::new(9, End::free(pos2(1.0, 2.0)), attached(1, Some(Side::Center)), [0, 0, 0, 255])));
        sync_ends(&mut doc.items); // lo calculado no se guarda
        let json = serde_json::to_string(&doc).unwrap();
        assert!(!json.contains("\"last\""));
        let back: Doc = serde_json::from_str(&json).unwrap();
        assert_eq!(back.items.len(), 4);
        match &back.items[2] {
            Item::Edge(b) => assert_eq!(*b, e),
            _ => panic!("debía ser un conector"),
        }
        // Un conector escrito con lo mínimo se completa con los valores por defecto.
        let minimal = r#"{"items":[{"Edge":{"id":5,"from":{"Node":{"node":1}},"to":{"Free":{"p":[10.0,20.0]}}}}]}"#;
        let doc: Doc = serde_json::from_str(minimal).unwrap();
        let Item::Edge(m) = &doc.items[0] else { panic!("debía ser un conector") };
        assert_eq!((m.from, m.to), (attached(1, None), End::free(pos2(10.0, 20.0))));
        assert_eq!((m.route, m.start_cap, m.end_cap, m.line_width, m.label_t, m.dashed, m.bend), (Route::Orthogonal, Cap::None, Cap::Arrow, 2.0, 0.5, false, None));
        // Y un proyecto de antes de los conectores (solo figuras) se abre igual.
        let old = r#"{"layout":"Infinite","items":[{"Node":{"id":1,"kind":"Rect","rect":[0.0,0.0,100.0,60.0]}},{"Node":{"id":2,"kind":{"Icon":"Server"},"rect":[200.0,0.0,72.0,72.0],"text":"Servidor"}}],"next_id":2}"#;
        let doc: Doc = serde_json::from_str(old).unwrap();
        assert_eq!(doc.items.len(), 2);
    }

    #[test]
    fn zones_carry_edges_with_free_ends_inside() {
        let zone = Rect::from_min_max(pos2(0.0, 0.0), pos2(500.0, 500.0));
        let inside = edge(End::free(pos2(10.0, 10.0)), End::free(pos2(200.0, 100.0)));
        let half = edge(End::free(pos2(10.0, 10.0)), End::free(pos2(900.0, 100.0)));
        let pinned = edge(attached(1, None), attached(2, None));
        let mixed = edge(attached(1, None), End::free(pos2(50.0, 50.0)));
        assert!(carried_by_zone(&inside, zone) && carried_by_zone(&mixed, zone));
        assert!(!carried_by_zone(&half, zone) && !carried_by_zone(&pinned, zone));
        let mut it = Item::Edge(mixed);
        nodes::translate_item(&mut it, vec2(5.0, 7.0));
        let Item::Edge(m) = it else { unreachable!() };
        assert_eq!((m.from, m.to), (attached(1, None), End::free(pos2(55.0, 57.0))));
    }
}
