//! Gestos de varios dedos y la acción que dispara cada uno (configurable).

use serde::{Deserialize, Serialize};

/// Lo que puede hacer un gesto.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Action {
    #[default]
    Nothing,
    Undo,
    Redo,
    NextTool,
    PrevTool,
    NextColor,
    PrevColor,
    NextPaper,
    PrevPaper,
    NextPattern,
    ToggleFocus,
    FitAll,
    Zoom100,
    /// Borrar lo seleccionado (con Mover o con el lazo), como ⌫.
    Delete,
}

impl Action {
    pub const ALL: [Action; 14] = [
        Action::Nothing,
        Action::Undo,
        Action::Redo,
        Action::NextTool,
        Action::PrevTool,
        Action::NextColor,
        Action::PrevColor,
        Action::NextPaper,
        Action::PrevPaper,
        Action::NextPattern,
        Action::ToggleFocus,
        Action::FitAll,
        Action::Zoom100,
        Action::Delete,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Action::Nothing => "Nada",
            Action::Undo => "Deshacer",
            Action::Redo => "Rehacer",
            Action::NextTool => "Herramienta siguiente",
            Action::PrevTool => "Herramienta anterior",
            Action::NextColor => "Color siguiente",
            Action::PrevColor => "Color anterior",
            Action::NextPaper => "Papel siguiente",
            Action::PrevPaper => "Papel anterior",
            Action::NextPattern => "Cambiar cuadrícula",
            Action::ToggleFocus => "Modo foco (ocultar paneles)",
            Action::FitAll => "Ver todo el dibujo",
            Action::Zoom100 => "Zoom al 100 %",
            Action::Delete => "Suprimir (borrar lo seleccionado)",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Dir {
    Left,
    Right,
    Up,
    Down,
}

/// Un gesto terminado que reconoce el táctil.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TouchEvent {
    /// Toque corto con N dedos, sin moverlos.
    Tap(usize),
    /// Deslizar con 4 dedos. Se repite cada tramo recorrido, así que
    /// deslizar largo con "deshacer" va recorriendo el historial.
    Swipe(usize, Dir),
    /// Pellizco con 4 o más dedos: `true` = juntar, `false` = separar.
    Pinch(bool),
}

/// Qué hace cada gesto. Por defecto: toque de 2 dedos = deshacer, de 4 = rehacer.
/// Con 1, 2 y 3 dedos se mueve el lienzo y se hace zoom.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GestureMap {
    pub tap2: Action,
    pub tap4: Action,
    pub swipe4_left: Action,
    pub swipe4_right: Action,
    pub swipe4_up: Action,
    pub swipe4_down: Action,
    pub pinch4_in: Action,
    pub pinch4_out: Action,
    /// Distancia (fracción de la tableta) que cuenta como un paso de deslizar.
    pub swipe_step: f32,
}

impl Default for GestureMap {
    fn default() -> Self {
        Self {
            tap2: Action::Undo,
            tap4: Action::Redo,
            swipe4_left: Action::Nothing,
            swipe4_right: Action::Nothing,
            swipe4_up: Action::Nothing,
            swipe4_down: Action::Nothing,
            pinch4_in: Action::Nothing,
            pinch4_out: Action::Nothing,
            swipe_step: 0.12,
        }
    }
}

impl GestureMap {
    pub fn action(&self, e: TouchEvent) -> Action {
        use Dir::*;
        match e {
            TouchEvent::Tap(2) => self.tap2,
            TouchEvent::Tap(n) if n >= 4 => self.tap4,
            TouchEvent::Swipe(_, Left) => self.swipe4_left,
            TouchEvent::Swipe(_, Right) => self.swipe4_right,
            TouchEvent::Swipe(_, Up) => self.swipe4_up,
            TouchEvent::Swipe(_, Down) => self.swipe4_down,
            TouchEvent::Pinch(true) => self.pinch4_in,
            TouchEvent::Pinch(false) => self.pinch4_out,
            _ => Action::Nothing,
        }
    }

    /// ¿Hay algo configurado que necesite reconocer movimiento de 3-4 dedos?
    pub fn needs_multi(&self) -> bool {
        let n = Action::Nothing;
        [
                self.swipe4_left,
                self.swipe4_right,
                self.swipe4_up,
                self.swipe4_down,
                self.pinch4_in,
                self.pinch4_out,
            ]
            .iter()
            .any(|a| *a != n)
    }

    /// Todas las filas configurables: (nombre, acción).
    pub fn rows(&mut self) -> [(&'static str, &mut Action); 8] {
        [
            ("Toque con 2 dedos", &mut self.tap2),
            ("Toque con 4 dedos", &mut self.tap4),
            ("4 dedos ←", &mut self.swipe4_left),
            ("4 dedos →", &mut self.swipe4_right),
            ("4 dedos ↑", &mut self.swipe4_up),
            ("4 dedos ↓", &mut self.swipe4_down),
            ("Juntar 4 dedos", &mut self.pinch4_in),
            ("Separar 4 dedos", &mut self.pinch4_out),
        ]
    }

    /// Ajustes rápidos que aplican las combinaciones propuestas.
    pub fn preset_all(&mut self) {
        *self = Self {
            swipe4_left: Action::Undo,
            swipe4_right: Action::Redo,
            swipe4_up: Action::PrevTool,
            swipe4_down: Action::NextTool,
            pinch4_in: Action::FitAll,
            pinch4_out: Action::Zoom100,
            ..Self::default()
        };
    }
}
