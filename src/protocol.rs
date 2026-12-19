//! Descodificación de los paquetes que envía la Intuos PT S (CTH-480).
//!
//! El formato está documentado en el wiki de linuxwacom
//! (https://github.com/linuxwacom/input-wacom/wiki/Wacom-Protocols).
//! Esta es una implementación propia, escrita desde esa documentación.

/// Vendor ID de Wacom.
pub const WACOM_VID: u16 = 0x056A;
/// Product ID de la Intuos PT S (CTH-480).
pub const INTUOS_PT_S_PID: u16 = 0x0302;

/// Rango máximo de coordenadas y presión de este modelo.
#[allow(dead_code)]
pub const MAX_X: u16 = 15200;
#[allow(dead_code)]
pub const MAX_Y: u16 = 9500;
pub const MAX_PRESSURE: u16 = 1023;

/// Report ID de los paquetes de lápiz en "modo Wacom".
pub const REPORT_PEN: u8 = 0x02;

/// Feature report que pasa la interfaz del lápiz de "modo ratón" a
/// "modo Wacom": [report id = 2, modo = 2].
pub const MODE_SWITCH_WACOM: [u8; 2] = [0x02, 0x02];

/// Herramienta que hay cerca de la superficie.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Pen,
    Eraser,
}

/// Estado del lápiz en un instante.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PenEvent {
    /// El lápiz está a pocos mm (la tableta lo "ve").
    pub in_range: bool,
    /// El lápiz está lo bastante cerca para dar coordenadas fiables.
    pub in_proximity: bool,
    pub tool: Tool,
    /// La punta está tocando la superficie.
    pub tip: bool,
    /// Botones laterales del lápiz.
    pub button1: bool,
    pub button2: bool,
    pub x: u16,
    pub y: u16,
    /// 0..=MAX_PRESSURE
    pub pressure: u16,
}

/// Intenta interpretar un paquete como evento de lápiz.
///
/// Estructura (10 bytes):
/// - byte 0: report id (0x02)
/// - byte 1: bits de estado
///     0x80 en rango · 0x40 proximidad · 0x20 datos válidos
///     0x08 goma · 0x04 botón 2 · 0x02 botón 1 · 0x01 punta
/// - bytes 2-3: X (little endian)
/// - bytes 4-5: Y (little endian)
/// - bytes 6-7: presión (little endian, 10 bits)
pub fn parse_pen(data: &[u8]) -> Option<PenEvent> {
    if data.len() < 8 || data[0] != REPORT_PEN {
        return None;
    }
    let s = data[1];
    let le16 = |i: usize| u16::from_le_bytes([data[i], data[i + 1]]);
    let valid = s & 0x20 != 0;
    Some(PenEvent {
        in_range: s & 0x80 != 0,
        in_proximity: s & 0x40 != 0,
        tool: if s & 0x08 != 0 { Tool::Eraser } else { Tool::Pen },
        tip: valid && s & 0x01 != 0,
        button1: valid && s & 0x02 != 0,
        button2: valid && s & 0x04 != 0,
        x: le16(2),
        y: le16(4),
        pressure: if valid { le16(6) & 0x03FF } else { 0 },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pen_touching_with_pressure() {
        // en rango + proximidad + válido + punta; X=1000, Y=2000, presión=512
        let pkt = [0x02, 0xE1, 0xE8, 0x03, 0xD0, 0x07, 0x00, 0x02, 0x00, 0x00];
        let ev = parse_pen(&pkt).unwrap();
        assert!(ev.in_range && ev.in_proximity && ev.tip);
        assert_eq!(ev.tool, Tool::Pen);
        assert_eq!((ev.x, ev.y, ev.pressure), (1000, 2000, 512));
    }

    #[test]
    fn eraser_hovering() {
        let pkt = [0x02, 0xC8, 0, 0, 0, 0, 0, 0, 0, 0];
        let ev = parse_pen(&pkt).unwrap();
        assert_eq!(ev.tool, Tool::Eraser);
        assert!(!ev.tip);
        assert_eq!(ev.pressure, 0);
    }

    #[test]
    fn ignores_other_reports() {
        assert!(parse_pen(&[0x01, 0, 0, 0, 0, 0, 0, 0]).is_none());
        assert!(parse_pen(&[0x02, 0]).is_none());
    }
}
