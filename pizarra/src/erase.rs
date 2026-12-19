//! La goma: qué borra al pasar por un punto. Sin interfaz, con tests.
//!
//! - Trazos: los que toca.
//! - Textos: los que toca (toda la caja del texto, con todas sus líneas).
//! - Figuras: enteras al tocarlas; las notas adhesivas solo con un toque
//!   suelto (pasar la goma por encima borra lo escrito en ellas).
//! - Relaciones: si la goma toca la etiqueta, se borra solo la etiqueta y la
//!   relación queda; si toca la línea, se corta la relación. En un mismo
//!   gesto, una relación a la que se le ha quitado la etiqueta no se corta
//!   (si no, al pasar por la etiqueta se iría también la línea de debajo).

use crate::edges;
use crate::model::{Item, Stroke};
use eframe::egui::{pos2, vec2, Pos2, Rect};
use std::collections::HashSet;

/// Lo que ha hecho una pasada de la goma.
#[derive(Default, Debug, PartialEq)]
pub struct Erased {
    /// Elementos quitados.
    pub removed: usize,
    /// Etiquetas de relación borradas.
    pub labels: usize,
}

impl Erased {
    pub fn any(&self) -> bool {
        self.removed > 0 || self.labels > 0
    }
}

fn touches_rect(r: Rect, p: Pos2, rad: f32) -> bool {
    r.expand(rad).contains(p)
}

/// Pasa la goma (círculo de radio `rad`, mundo) por `p`. `tap`: toque
/// suelto (no arrastre) fuera de la tinta. `spared`: relaciones a las que se
/// les ha borrado la etiqueta en este gesto (se va rellenando).
pub fn erase_at(items: &mut Vec<Item>, p: Pos2, rad: f32, tap: bool, spared: &mut HashSet<u64>) -> Erased {
    let touches = |s: &Stroke| s.points.iter().any(|q| (pos2(q.x, q.y) - p).length() < rad + q.w / 2.0);
    let mut out = Erased::default();

    // 1. Etiquetas de relación que toca la goma: se borra el texto.
    let hits: Vec<usize> = items
        .iter()
        .enumerate()
        .filter_map(|(i, it)| match it {
            Item::Edge(e) if !e.label.is_empty() => {
                let r = edges::route(e, items)?;
                edges::label_rect(e, &r).filter(|lr| touches_rect(*lr, p, rad)).map(|_| i)
            }
            _ => None,
        })
        .collect();
    for i in hits {
        if let Item::Edge(e) = &mut items[i] {
            e.label.clear();
            spared.insert(e.id);
            out.labels += 1;
        }
    }

    // 2. Lo demás.
    let cut = edges::hit_indices(items, p, rad);
    let before = items.len();
    let mut index = 0;
    items.retain(|it| {
        let i = index;
        index += 1;
        match it {
            Item::Stroke(s) => !touches(s),
            Item::Text(t) => !touches_rect(t.world_rect(), p, rad),
            Item::Node(n) if n.is_note() => !(tap && n.hit(p, rad)),
            Item::Node(n) => !n.hit(p, rad),
            Item::Edge(e) => spared.contains(&e.id) || !cut.contains(&i),
            // Los dibujos SVG (los de «Pasar a limpio») se borran al tocarlos;
            // las fotos y páginas importadas, no.
            Item::Image(im) => {
                !(crate::svg::is_svg(&im.data) && touches_rect(Rect::from_min_size(pos2(im.pos[0], im.pos[1]), vec2(im.size[0], im.size[1])), p, rad))
            }
        }
    });
    out.removed = before - items.len();
    out
}

/// ¿Hay tinta bajo la goma? (Para decidir si un toque borra una nota.)
pub fn over_ink(items: &[Item], p: Pos2, rad: f32) -> bool {
    items.iter().any(|it| matches!(it, Item::Stroke(s) if s.points.iter().any(|q| (pos2(q.x, q.y) - p).length() < rad + q.w / 2.0)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edges::{Edge, End};
    use crate::model::TextBox;
    use crate::nodes::{Node, NodeKind};

    fn two_nodes_and_edge(label: &str) -> Vec<Item> {
        let a = Node::new(1, NodeKind::Rect, pos2(0.0, 0.0), [0; 4]);
        let b = Node::new(2, NodeKind::Rect, pos2(600.0, 0.0), [0; 4]);
        let mut e = Edge::new(3, End::Node { node: 1, side: None }, End::Node { node: 2, side: None }, [0; 4]);
        e.route = edges::Route::Straight;
        e.label = label.into();
        vec![Item::Node(a), Item::Node(b), Item::Edge(e)]
    }

    fn edge(items: &[Item]) -> Option<&Edge> {
        items.iter().find_map(|i| if let Item::Edge(e) = i { Some(e) } else { None })
    }

    #[test]
    fn borra_un_texto_al_tocar_cualquiera_de_sus_lineas() {
        let mut items = vec![Item::Text(TextBox { pos: [0.0, 0.0], text: "primera línea\nsegunda línea\ntercera".into(), size: 20.0, color: [0; 4] })];
        // Lejos: nada.
        assert!(!erase_at(&mut items, pos2(500.0, 500.0), 6.0, false, &mut HashSet::new()).any());
        // En la tercera línea (y ≈ 2,5 renglones abajo).
        let r = erase_at(&mut items, pos2(30.0, 20.0 * 1.3 * 2.5), 6.0, false, &mut HashSet::new());
        assert_eq!(r.removed, 1);
        assert!(items.is_empty());
    }

    #[test]
    fn tocar_la_etiqueta_borra_solo_la_etiqueta() {
        let mut items = two_nodes_and_edge("consulta los pedidos");
        let r = edges::route(edge(&items).unwrap(), &items).unwrap();
        let lr = edges::label_rect(edge(&items).unwrap(), &r).unwrap();
        let mut spared = HashSet::new();
        // Un gesto que pasa por la etiqueta (y por la línea, que va debajo).
        for p in [lr.left_center(), lr.center(), lr.right_center()] {
            erase_at(&mut items, p, 6.0, false, &mut spared);
        }
        let e = edge(&items).expect("la relación sigue");
        assert!(e.label.is_empty());
        assert_eq!(items.len(), 3);
        // Otro gesto sobre la línea: ahora sí se corta.
        let r = erase_at(&mut items, lr.center(), 6.0, false, &mut HashSet::new());
        assert_eq!(r.removed, 1);
        assert!(edge(&items).is_none());
    }

    #[test]
    fn tocar_la_linea_lejos_de_la_etiqueta_corta_la_relacion() {
        let mut items = two_nodes_and_edge("x");
        let r = edges::route(edge(&items).unwrap(), &items).unwrap();
        let p = r.pts[0] + (r.pts[1] - r.pts[0]) * 0.15;
        let out = erase_at(&mut items, p, 6.0, false, &mut HashSet::new());
        assert_eq!(out, Erased { removed: 1, labels: 0 });
    }

    #[test]
    fn notas_solo_con_toque_y_figuras_al_tocar() {
        let mut items = vec![Item::Node(Node::new(1, NodeKind::Note, pos2(0.0, 0.0), [0; 4])), Item::Node(Node::new(2, NodeKind::Rect, pos2(400.0, 0.0), [0; 4]))];
        assert_eq!(erase_at(&mut items, pos2(0.0, 0.0), 6.0, false, &mut HashSet::new()).removed, 0);
        assert_eq!(erase_at(&mut items, pos2(0.0, 0.0), 6.0, true, &mut HashSet::new()).removed, 1);
        assert_eq!(erase_at(&mut items, pos2(400.0, 0.0), 6.0, false, &mut HashSet::new()).removed, 1);
    }

    #[test]
    fn la_goma_borra_dibujos_svg_pero_no_fotos() {
        let img = |id: u64, data: &[u8]| {
            Item::Image(crate::model::ImageItem { id, pos: [0.0, 0.0], size: [100.0, 100.0], data: std::sync::Arc::new(data.to_vec()) })
        };
        let mut items = vec![img(1, b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>"), img(2, b"\x89PNG....")];
        let out = erase_at(&mut items, pos2(50.0, 50.0), 6.0, false, &mut HashSet::new());
        assert_eq!(out.removed, 1);
        assert!(matches!(&items[..], [Item::Image(im)] if im.id == 2));
    }
}
