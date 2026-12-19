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
}

impl Action {
    pub const ALL: [Action; 13] = [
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
    /// Deslizar con 3 o 4 dedos. Se repite cada tramo recorrido, así que
    /// deslizar largo con "deshacer" va recorriendo el historial.
    Swipe(usize, Dir),
    /// Pellizco con 4 o más dedos: `true` = juntar, `false` = separar.
    Pinch(bool),
}

/// Qué hace cada gesto. Por defecto: 2 dedos = deshacer, 3 = rehacer.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GestureMap {
    pub tap2: Action,
    pub tap3: Action,
    pub tap4: Action,
    pub swipe3_left: Action,
    pub swipe3_right: Action,
    pub swipe3_up: Action,
    pub swipe3_down: Action,
    pub swipe4_left: Action,
    pub swipe4_right: Action,
    pub swipe4_up: Action,
    pub swipe4_down: Action,
    pub pinch4_in: Action,
    pub pinch4_out: Action,
    /// Con algo seleccionado, arrastrar con 3 dedos lo mueve.
    pub drag3_moves_selection: bool,
    /// Distancia (fracción de la tableta) que cuenta como un paso de deslizar.
    pub swipe_step: f32,
}

impl Default for GestureMap {
    fn default() -> Self {
        Self {
            tap2: Action::Undo,
            tap3: Action::Redo,
            tap4: Action::Nothing,
            swipe3_left: Action::Nothing,
            swipe3_right: Action::Nothing,
            swipe3_up: Action::Nothing,
            swipe3_down: Action::Nothing,
            swipe4_left: Action::Nothing,
            swipe4_right: Action::Nothing,
            swipe4_up: Action::Nothing,
            swipe4_down: Action::Nothing,
            pinch4_in: Action::Nothing,
            pinch4_out: Action::Nothing,
            drag3_moves_selection: false,
            swipe_step: 0.12,
        }
    }
}

impl GestureMap {
    pub fn action(&self, e: TouchEvent) -> Action {
        use Dir::*;
        match e {
            TouchEvent::Tap(2) => self.tap2,
            TouchEvent::Tap(3) => self.tap3,
            TouchEvent::Tap(n) if n >= 4 => self.tap4,
            TouchEvent::Swipe(3, Left) => self.swipe3_left,
            TouchEvent::Swipe(3, Right) => self.swipe3_right,
            TouchEvent::Swipe(3, Up) => self.swipe3_up,
            TouchEvent::Swipe(3, Down) => self.swipe3_down,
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
        self.drag3_moves_selection
            || [
                self.swipe3_left,
                self.swipe3_right,
                self.swipe3_up,
                self.swipe3_down,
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
    pub fn rows(&mut self) -> [(&'static str, &mut Action); 13] {
        [
            ("Toque con 2 dedos", &mut self.tap2),
            ("Toque con 3 dedos", &mut self.tap3),
            ("Toque con 4 dedos", &mut self.tap4),
            ("3 dedos ←", &mut self.swipe3_left),
            ("3 dedos →", &mut self.swipe3_right),
            ("3 dedos ↑", &mut self.swipe3_up),
            ("3 dedos ↓", &mut self.swipe3_down),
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
            tap4: Action::ToggleFocus,
            swipe3_left: Action::Undo,
            swipe3_right: Action::Redo,
            swipe3_up: Action::PrevTool,
            swipe3_down: Action::NextTool,
            swipe4_left: Action::PrevColor,
            swipe4_right: Action::NextColor,
            swipe4_up: Action::PrevPaper,
            swipe4_down: Action::NextPaper,
            pinch4_in: Action::FitAll,
            pinch4_out: Action::Zoom100,
            drag3_moves_selection: true,
            ..Self::default()
        };
    }
}
