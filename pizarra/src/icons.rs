//! Biblioteca de iconos para los diagramas (servidor, cortafuegos, base de
//! datos…). Cada icono es una lista de primitivas vectoriales en una caja
//! unidad (0..1 × 0..1, con la Y hacia abajo), así se dibuja igual de nítido
//! en pantalla y en el PDF.
//!
//! OJO: esto es un RESGUARDO (stub) con solo tres iconos. La biblioteca
//! completa (~60 iconos) sustituye a este archivo con la misma API.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub enum IconKind {
    Server,
    Firewall,
    Database,
}

pub struct IconInfo {
    pub kind: IconKind,
    /// Nombre en español (el que se ve en el panel y la etiqueta inicial).
    pub name: &'static str,
    /// Grupo del panel: "Red", "Seguridad"…
    pub group: &'static str,
    /// Palabras para el buscador.
    pub keywords: &'static [&'static str],
}

/// Primitiva de dibujo en la caja unidad. Los grosores son relativos a la
/// caja (se multiplican por min(ancho, alto)).
#[derive(Clone, Debug)]
pub enum Prim {
    /// Línea quebrada; `closed` une el último punto con el primero.
    Path { pts: Vec<[f32; 2]>, closed: bool, width: f32 },
    /// Polígono relleno con el color del icono.
    Fill { pts: Vec<[f32; 2]> },
    Circle { c: [f32; 2], r: f32, fill: bool, width: f32 },
    /// Rectángulo redondeado: contorno (o relleno).
    RoundRect { min: [f32; 2], max: [f32; 2], radius: f32, fill: bool, width: f32 },
}

const CATALOG: &[IconInfo] = &[
    IconInfo { kind: IconKind::Server, name: "Servidor", group: "Red", keywords: &["server", "host", "máquina", "equipo"] },
    IconInfo { kind: IconKind::Database, name: "Base de datos", group: "Red", keywords: &["database", "bd", "sql", "datos"] },
    IconInfo { kind: IconKind::Firewall, name: "Cortafuegos", group: "Seguridad", keywords: &["firewall", "fw", "muro", "filtro"] },
];

pub fn catalog() -> &'static [IconInfo] {
    CATALOG
}

/// Grupos en el orden en que se muestran.
pub fn groups() -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for i in CATALOG {
        if !out.contains(&i.group) {
            out.push(i.group);
        }
    }
    out
}

pub fn prims(kind: IconKind) -> Vec<Prim> {
    const W: f32 = 0.05;
    match kind {
        IconKind::Server => {
            // Tres módulos apilados, cada uno con su lucecita.
            let mut v = Vec::new();
            for k in 0..3 {
                let y = 0.1 + k as f32 * 0.28;
                v.push(Prim::RoundRect { min: [0.12, y], max: [0.88, y + 0.22], radius: 0.04, fill: false, width: W });
                v.push(Prim::Circle { c: [0.24, y + 0.11], r: 0.035, fill: true, width: 0.0 });
                v.push(Prim::Path { pts: vec![[0.5, y + 0.11], [0.78, y + 0.11]], closed: false, width: W });
            }
            v
        }
        IconKind::Firewall => {
            // Muro de ladrillos.
            let mut v = vec![Prim::RoundRect { min: [0.1, 0.14], max: [0.9, 0.86], radius: 0.03, fill: false, width: W }];
            // Un ladrillo macizo, para que se lea como muro también en pequeño.
            v.push(Prim::Fill { pts: vec![[0.1, 0.38], [0.5, 0.38], [0.5, 0.62], [0.1, 0.62]] });
            for y in [0.38, 0.62] {
                v.push(Prim::Path { pts: vec![[0.1, y], [0.9, y]], closed: false, width: W });
            }
            for (x, y0, y1) in [(0.36, 0.14, 0.38), (0.64, 0.14, 0.38), (0.5, 0.38, 0.62), (0.36, 0.62, 0.86), (0.64, 0.62, 0.86)] {
                v.push(Prim::Path { pts: vec![[x, y0], [x, y1]], closed: false, width: W });
            }
            v
        }
        IconKind::Database => {
            // Cilindro con dos anillos.
            let arc = |cy: f32, from: f32, to: f32| -> Vec<[f32; 2]> {
                (0..=16)
                    .map(|k| {
                        let a = from + (to - from) * k as f32 / 16.0;
                        [0.5 + 0.34 * a.cos(), cy + 0.12 * a.sin()]
                    })
                    .collect()
            };
            let pi = std::f32::consts::PI;
            let mut body = arc(0.22, pi, 2.0 * pi); // media elipse de arriba (por detrás)
            body.extend(arc(0.78, 0.0, pi)); // media elipse de abajo (por delante)
            vec![
                Prim::Path { pts: body, closed: true, width: W },
                Prim::Path { pts: arc(0.22, 0.0, pi), closed: false, width: W },
                Prim::Path { pts: arc(0.41, 0.0, pi), closed: false, width: W },
                Prim::Path { pts: arc(0.6, 0.0, pi), closed: false, width: W },
            ]
        }
    }
}
