//! Driver del lápiz de la Intuos PT S dentro de la app.
//!
//! Un hilo abre la interfaz del lápiz (USB 0), la pasa a "modo Wacom"
//! (feature report `[2, 2]`) y lee paquetes de 10 bytes a ~133 por segundo.
//! Encontrar y abrir la tableta cambia de macOS a Windows: eso vive en
//! `tablet.rs`; aquí solo se interpretan los paquetes, que son idénticos.
//!
//! ```text
//! byte 0   0x02 (report id)
//! byte 1   estado: 0x80 en rango · 0x40 proximidad · 0x20 datos válidos
//!                  0x08 goma · 0x04 botón 2 · 0x02 botón 1 · 0x01 punta
//! byte 2-3 X  (little endian, 0..15200)
//! byte 4-5 Y  (little endian, 0..9500)
//! byte 6-7 presión (10 bits, 0..1023)
//! ```
//!
//! Formato verificado con capturas reales (ver docs/protocolo.md).

use crate::tablet::{self, Diag, Role};
use eframe::egui;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::thread;
use std::time::Instant;

pub const MAX_X: f32 = 15200.0;
pub const MAX_Y: f32 = 9500.0;
pub const MAX_PRESSURE: f32 = 1023.0;

pub const STATUS_SEARCHING: u8 = 0;
pub const STATUS_CONNECTED: u8 = 1;
pub const STATUS_RECEIVING: u8 = 2;

/// Una lectura del lápiz.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PenSample {
    /// Posición normalizada 0..1 sobre la superficie activa.
    pub x: f32,
    pub y: f32,
    /// Presión normalizada 0..1.
    pub pressure: f32,
    pub in_range: bool,
    pub tip: bool,
    pub eraser: bool,
    pub button1: bool,
    pub button2: bool,
    /// Segundos desde que arrancó el lector (hora de llegada del paquete).
    pub t: f64,
}

/// Interpreta un paquete del lápiz. `None` si no es un paquete de lápiz.
pub fn parse(data: &[u8], t: f64) -> Option<PenSample> {
    if data.len() < 8 || data[0] != 0x02 {
        return None;
    }
    let s = data[1];
    let le16 = |i: usize| u16::from_le_bytes([data[i], data[i + 1]]) as f32;
    let valid = s & 0x20 != 0;
    let in_range = s & 0x80 != 0;
    Some(PenSample {
        x: (le16(2) / MAX_X).clamp(0.0, 1.0),
        y: (le16(4) / MAX_Y).clamp(0.0, 1.0),
        pressure: if valid { ((le16(6) as u16 & 0x03FF) as f32 / MAX_PRESSURE).clamp(0.0, 1.0) } else { 0.0 },
        in_range,
        tip: in_range && valid && s & 0x01 != 0,
        eraser: s & 0x08 != 0,
        button1: in_range && valid && s & 0x02 != 0,
        button2: in_range && valid && s & 0x04 != 0,
        t,
    })
}

pub struct PenReader {
    rx: Receiver<PenSample>,
    status: Arc<AtomicU8>,
    /// Qué encontró el hilo al buscar la tableta y si algo falló.
    diag: Arc<Diag>,
    /// Último estado conocido (para el cursor y los botones).
    pub last: Option<PenSample>,
}

impl PenReader {
    pub fn start(ctx: egui::Context) -> Self {
        let (tx, rx) = mpsc::channel();
        let status = Arc::new(AtomicU8::new(STATUS_SEARCHING));
        let st = status.clone();
        let diag = Arc::new(Diag::default());
        let dg = diag.clone();
        thread::spawn(move || {
            let epoch = Instant::now();
            loop {
                st.store(STATUS_SEARCHING, Ordering::Relaxed);
                // Sin foco no se toca la tableta (la usa el controlador).
                tablet::wait_for_focus(&ctx);
                // `open` ya pide el modo Wacom (coordenadas absolutas y presión).
                if let Some(mut port) = tablet::open(Role::Pen, &dg) {
                    st.store(STATUS_CONNECTED, Ordering::Relaxed);
                    ctx.request_repaint();
                    let mut buf = [0u8; 64];
                    loop {
                        if !tablet::has_focus(&ctx) {
                            // Se ha ido el foco: el lápiz «se aleja» (por si
                            // había un trazo a medias) y se suelta la tableta.
                            let t = epoch.elapsed().as_secs_f64();
                            let away = PenSample { x: 0.0, y: 0.0, pressure: 0.0, in_range: false, tip: false, eraser: false, button1: false, button2: false, t };
                            let _ = tx.send(away);
                            break;
                        }
                        // Lecturas cortas para notar enseguida si se va el foco.
                        match port.read(&mut buf, 100, |d| parse(d, 0.0).is_some()) {
                            Ok(0) => {}
                            Ok(n) => {
                                let t = epoch.elapsed().as_secs_f64();
                                if let Some(p) = parse(&buf[..n], t) {
                                    // Llegan paquetes de lápiz: lo que fallara al abrir ya no importa.
                                    if st.swap(STATUS_RECEIVING, Ordering::Relaxed) != STATUS_RECEIVING {
                                        dg.clear_problem();
                                    }
                                    if tx.send(p).is_err() {
                                        return;
                                    }
                                    ctx.request_repaint();
                                }
                            }
                            Err(_) => break, // desconectada
                        }
                    }
                }
                ctx.request_repaint();
                if tablet::has_focus(&ctx) {
                    thread::sleep(tablet::RETRY);
                }
            }
        });
        Self { rx, status, diag, last: None }
    }

    /// Si la tableta está pero algo falla, una frase corta que lo explica.
    pub fn problem(&self) -> Option<String> {
        self.diag.problem()
    }

    /// Qué entradas HID se vieron y qué pasó con cada una (panel de debug).
    pub fn device_log(&self) -> Vec<String> {
        self.diag.log()
    }

    pub fn status(&self) -> u8 {
        self.status.load(Ordering::Relaxed)
    }

    /// Todas las lecturas pendientes, en orden.
    pub fn drain(&mut self) -> Vec<PenSample> {
        let v: Vec<PenSample> = self.rx.try_iter().collect();
        if let Some(l) = v.last() {
            self.last = Some(*l);
        }
        v
    }

    pub fn in_range(&self) -> bool {
        self.last.is_some_and(|p| p.in_range)
    }
}

/// Rectángulo de destino (en puntos de la ventana) para un área de la tableta,
/// recortando la tableta para mantener la proporción si `keep_aspect`.
/// Devuelve la posición en la ventana de una lectura normalizada (x, y).
pub fn map_to(target: egui::Rect, keep_aspect: bool, x: f32, y: f32) -> egui::Pos2 {
    let (mut u, mut v) = (x, y);
    if keep_aspect && target.height() > 0.0 {
        let tablet_aspect = MAX_X / MAX_Y;
        let target_aspect = target.width() / target.height();
        if target_aspect > tablet_aspect {
            // Destino más ancho: se usa una franja horizontal de la tableta.
            let frac = tablet_aspect / target_aspect;
            v = ((v - (1.0 - frac) / 2.0) / frac).clamp(0.0, 1.0);
        } else {
            let frac = target_aspect / tablet_aspect;
            u = ((u - (1.0 - frac) / 2.0) / frac).clamp(0.0, 1.0);
        }
    }
    egui::pos2(target.min.x + u * target.width(), target.min.y + v * target.height())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_capture() {
        // Paquete real: punta apoyada, x=5947, y=4928, presión=178.
        let pkt = [0x02, 0xE1, 0x3B, 0x17, 0x40, 0x13, 0xB2, 0x00, 0x00, 0x00];
        let p = parse(&pkt, 1.0).unwrap();
        assert!(p.in_range && p.tip && !p.eraser);
        assert!((p.x * MAX_X - 5947.0).abs() < 0.5);
        assert!((p.y * MAX_Y - 4928.0).abs() < 0.5);
        assert!((p.pressure * MAX_PRESSURE - 178.0).abs() < 0.5);
    }

    #[test]
    fn ignores_idle_status_packets() {
        // Paquete de reposo que manda la tableta (no empieza por 0x02).
        assert!(parse(&[0xC0, 0, 0, 0, 0, 0, 0, 0, 0x40, 0x01], 0.0).is_none());
    }

    #[test]
    fn aspect_mapping_crops_tablet() {
        let r = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1600.0, 800.0)); // 2:1
        // Con proporción: el centro sigue en el centro y los bordes verticales se recortan.
        assert_eq!(map_to(r, true, 0.5, 0.5), egui::pos2(800.0, 400.0));
        assert_eq!(map_to(r, true, 0.0, 0.0).y, 0.0);
        assert_eq!(map_to(r, true, 0.0, 0.05).y, 0.0); // dentro de la franja recortada
        assert_eq!(map_to(r, false, 1.0, 1.0), egui::pos2(1600.0, 800.0));
    }
}
