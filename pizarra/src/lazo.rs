//! El lazo: rodear a mano alzada una parte del dibujo para seleccionar
//! varias cosas a la vez (o para elegir la zona de «Pasar a limpio con IA»).
//!
//! Aquí solo hay geometría, sin interfaz: qué queda dentro de un contorno
//! libre y cómo se mueve lo seleccionado. La interfaz está en
//! `app/lazo_ui.rs`.

use crate::edges;
use crate::model::Item;
use crate::nodes;
use eframe::egui::{pos2, Pos2, Rect, Vec2};

/// Puntos más cerca que esto (mundo, a zoom 1) no se guardan: el contorno
/// no necesita más detalle y así el «dentro/fuera» es rápido.
pub const MIN_STEP: f32 = 3.0;

/// Parte de un elemento que tiene que quedar dentro para seleccionarlo.
const INSIDE_SHARE: f32 = 0.6;

/// ¿Está `p` dentro del contorno cerrado `poly`? (regla par-impar)
pub fn contains(poly: &[Pos2], p: Pos2) -> bool {
    if poly.len() < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = poly.len() - 1;
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[j]);
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Caja del contorno.
pub fn bounds(poly: &[Pos2]) -> Rect {
    Rect::from_points(poly)
}

/// ¿Vale el contorno para seleccionar algo? (no es un toque ni una raya)
pub fn usable(poly: &[Pos2]) -> bool {
    let b = bounds(poly);
    poly.len() >= 3 && b.width() >= 8.0 && b.height() >= 8.0 && area(poly).abs() >= 64.0
}

/// Área con signo (fórmula del lazo de Gauss).
pub fn area(poly: &[Pos2]) -> f32 {
    let mut s = 0.0;
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
        s += a.x * b.y - b.x * a.y;
    }
    s / 2.0
}

/// Parte de los puntos que caen dentro.
fn share_inside(poly: &[Pos2], pts: impl Iterator<Item = Pos2>) -> f32 {
    let (mut n, mut inside) = (0usize, 0usize);
    for p in pts {
        n += 1;
        if contains(poly, p) {
            inside += 1;
        }
    }
    if n == 0 { 0.0 } else { inside as f32 / n as f32 }
}

/// Puntos de muestra de una caja: esquinas, centros de los lados y centro.
fn rect_samples(r: Rect) -> impl Iterator<Item = Pos2> {
    let (a, b, c) = (r.min, r.center(), r.max);
    [pos2(a.x, a.y), pos2(b.x, a.y), pos2(c.x, a.y), pos2(a.x, b.y), b, pos2(c.x, b.y), pos2(a.x, c.y), pos2(b.x, c.y), pos2(c.x, c.y)].into_iter()
}

/// Índices de lo que queda dentro del contorno, en orden. Un elemento entra
/// si al menos el 60 % de él cae dentro. Lo que va pegado a lo elegido entra
/// con ello: lo escrito en una nota y lo que hay dentro de una zona. Las
/// relaciones entran si sus dos extremos están en la selección (o si su
/// línea cae dentro, si tienen algún extremo suelto).
pub fn select(items: &[Item], poly: &[Pos2]) -> Vec<usize> {
    if !usable(poly) {
        return Vec::new();
    }
    let mut out: Vec<usize> = Vec::new();
    for (i, it) in items.iter().enumerate() {
        let inside = match it {
            Item::Stroke(s) => s.parent.is_none() && share_inside(poly, s.points.iter().map(|q| pos2(q.x, q.y))) >= INSIDE_SHARE,
            Item::Text(t) => share_inside(poly, rect_samples(t.world_rect())) >= INSIDE_SHARE,
            Item::Image(im) => share_inside(poly, rect_samples(Rect::from_min_size(pos2(im.pos[0], im.pos[1]), Vec2::new(im.size[0], im.size[1])))) >= INSIDE_SHARE,
            Item::Node(n) => share_inside(poly, rect_samples(n.rect())) >= INSIDE_SHARE,
            Item::Edge(_) => false, // después, cuando se sepa qué figuras entran
        };
        if inside {
            out.push(i);
        }
    }
    // Lo que va pegado a las figuras elegidas.
    let picked_nodes: Vec<usize> = out.iter().copied().filter(|&i| matches!(items[i], Item::Node(_))).collect();
    for i in picked_nodes {
        out.extend(nodes::carried_items(items, i));
    }
    let ids: Vec<u64> = out.iter().filter_map(|&i| if let Item::Node(n) = &items[i] { Some(n.id) } else { None }).collect();
    for (i, it) in items.iter().enumerate() {
        let Item::Edge(e) = it else { continue };
        let ends = [e.from.node_id(), e.to.node_id()];
        let picked = if ends.iter().all(Option::is_some) {
            ends.iter().all(|id| id.is_some_and(|id| ids.contains(&id)))
        } else {
            edges::route(e, items).is_some_and(|r| share_inside(poly, r.pts.iter().copied()) >= INSIDE_SHARE)
        };
        if picked {
            out.push(i);
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// Mueve los elementos `sel` (índices) `d` en el mundo. Las relaciones
/// enganchadas a figuras las siguen solas; sus extremos sueltos se mueven.
pub fn translate(items: &mut [Item], sel: &[usize], d: Vec2) {
    for &i in sel {
        match items.get_mut(i) {
            Some(Item::Text(t)) => {
                t.pos[0] += d.x;
                t.pos[1] += d.y;
            }
            Some(Item::Image(im)) => {
                im.pos[0] += d.x;
                im.pos[1] += d.y;
            }
            Some(it) => nodes::translate_item(it, d),
            None => {}
        }
    }
}

/// Quita los elementos `sel` (índices) de la lista. Las relaciones que se
/// quedan sin una de sus figuras también se van.
pub fn remove(items: &mut Vec<Item>, sel: &[usize]) -> usize {
    let before = items.len();
    let mut index = 0;
    items.retain(|_| {
        let keep = !sel.contains(&index);
        index += 1;
        keep
    });
    // Relaciones huérfanas.
    let ids: Vec<u64> = items.iter().filter_map(|it| if let Item::Node(n) = it { Some(n.id) } else { None }).collect();
    items.retain(|it| match it {
        Item::Edge(e) => [e.from.node_id(), e.to.node_id()].iter().all(|id| id.is_none_or(|id| ids.contains(&id))),
        _ => true,
    });
    nodes::remove_orphan_strokes(items);
    before - items.len()
}

/// Añade `p` al contorno si se ha movido lo bastante (en mundo; `zoom`
/// para que el detalle sea el mismo en pantalla).
pub fn push_point(poly: &mut Vec<Pos2>, p: Pos2, zoom: f32) {
    if poly.last().is_none_or(|q| (*q - p).length() * zoom >= MIN_STEP) {
        poly.push(p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edges::{Edge, End};
    use crate::model::{Stroke, StrokePoint, TextBox};
    use crate::nodes::{Node, NodeKind};

    fn stroke(pts: &[(f32, f32)]) -> Item {
        Item::Stroke(Stroke {
            points: pts.iter().map(|&(x, y)| StrokePoint { x, y, w: 2.0 }).collect(),
            color: [0, 0, 0, 255],
            highlighter: false,
            cache: Default::default(),
            parent: None,
        })
    }

    /// Un círculo «a mano» de radio `r` alrededor de `c`.
    fn circle(c: Pos2, r: f32) -> Vec<Pos2> {
        (0..64).map(|k| {
            let a = k as f32 / 64.0 * std::f32::consts::TAU;
            c + Vec2::new(a.cos(), a.sin()) * r
        }).collect()
    }

    #[test]
    fn dentro_y_fuera_de_una_forma_libre() {
        // Una «C»: el hueco de la C queda fuera aunque esté dentro de la caja.
        let c = vec![pos2(0.0, 0.0), pos2(100.0, 0.0), pos2(100.0, 20.0), pos2(20.0, 20.0), pos2(20.0, 80.0), pos2(100.0, 80.0), pos2(100.0, 100.0), pos2(0.0, 100.0)];
        assert!(contains(&c, pos2(10.0, 50.0)));
        assert!(!contains(&c, pos2(60.0, 50.0)), "el hueco de la C");
        assert!(!contains(&c, pos2(200.0, 50.0)));
        assert!(usable(&c));
        assert!(!usable(&[pos2(0.0, 0.0), pos2(50.0, 1.0), pos2(100.0, 0.0)]), "una raya no es un lazo");
    }

    #[test]
    fn elige_lo_que_queda_dentro_y_no_lo_de_fuera() {
        let items = vec![
            stroke(&[(-20.0, 0.0), (20.0, 0.0)]),           // 0 dentro
            stroke(&[(300.0, 0.0), (340.0, 0.0)]),          // 1 fuera
            stroke(&[(60.0, 0.0), (160.0, 0.0)]),           // 2 sobresale casi todo: fuera
            Item::Text(TextBox { pos: [-30.0, 20.0], text: "hola".into(), size: 16.0, color: [0; 4] }), // 3 dentro
        ];
        let sel = select(&items, &circle(pos2(0.0, 0.0), 80.0));
        assert_eq!(sel, vec![0, 3]);
    }

    #[test]
    fn las_relaciones_van_con_sus_dos_figuras() {
        let a = Node::new(1, NodeKind::Rect, pos2(0.0, 0.0), [0; 4]);
        let b = Node::new(2, NodeKind::Rect, pos2(200.0, 0.0), [0; 4]);
        let c = Node::new(3, NodeKind::Rect, pos2(1000.0, 0.0), [0; 4]);
        let ab = Edge::new(4, End::Node { node: 1, side: None }, End::Node { node: 2, side: None }, [0; 4]);
        let ac = Edge::new(5, End::Node { node: 1, side: None }, End::Node { node: 3, side: None }, [0; 4]);
        let items = vec![Item::Node(a), Item::Node(b), Item::Node(c), Item::Edge(ab), Item::Edge(ac)];
        // Rodear a y b (no c): entra la relación a–b, no la a–c.
        let sel = select(&items, &circle(pos2(100.0, 0.0), 220.0));
        assert_eq!(sel, vec![0, 1, 3]);
    }

    #[test]
    fn mover_y_borrar_la_seleccion() {
        let a = Node::new(1, NodeKind::Rect, pos2(0.0, 0.0), [0; 4]);
        let b = Node::new(2, NodeKind::Rect, pos2(400.0, 0.0), [0; 4]);
        let e = Edge::new(3, End::Node { node: 1, side: None }, End::Node { node: 2, side: None }, [0; 4]);
        let mut items = vec![
            Item::Node(a),
            Item::Node(b),
            Item::Edge(e),
            stroke(&[(0.0, 100.0), (10.0, 100.0)]),
            Item::Text(TextBox { pos: [0.0, 150.0], text: "t".into(), size: 16.0, color: [0; 4] }),
        ];
        translate(&mut items, &[0, 3, 4], Vec2::new(10.0, 5.0));
        let Item::Node(n) = &items[0] else { panic!() };
        assert_eq!(n.rect().center(), pos2(10.0, 5.0));
        let Item::Stroke(s) = &items[3] else { panic!() };
        assert_eq!((s.points[0].x, s.points[0].y), (10.0, 105.0));
        let Item::Text(t) = &items[4] else { panic!() };
        assert_eq!(t.pos, [10.0, 155.0]);
        // Al borrar la figura 1, su relación se va con ella.
        let removed = remove(&mut items, &[0]);
        assert_eq!(removed, 2);
        assert!(!items.iter().any(|i| matches!(i, Item::Edge(_))));
    }

    #[test]
    fn el_contorno_no_guarda_puntos_de_mas() {
        let mut poly = Vec::new();
        for k in 0..100 {
            push_point(&mut poly, pos2(k as f32 * 0.5, 0.0), 1.0);
        }
        assert!(poly.len() <= 18, "{}", poly.len());
    }
}
