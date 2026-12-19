//! Superficie táctil de la Wacom Intuos PT S como "trackpad" del lienzo.
//!
//! Un hilo abre la interfaz táctil (interfaz USB 1) con hidapi, descodifica los
//! dedos y los manda a la interfaz. Si la tableta se desconecta, reintenta.
//!
//! Formato verificado con capturas propias de 1 a 5 dedos (ver docs/protocolo.md):
//!   byte 0 = report id 0x02, byte 1 & 0x07 = nº de mensajes de 8 bytes
//!   cada mensaje: [id][estado][x_hi][y_hi][x_lo<<4 | y_lo][…]
//!     id 2..=17 → dedo (slot = id-2), estado & 0x80 → tocando
//!     id 0x81   → máscara de dedos apoyados (bit n = slot n); 0 = ninguno

use eframe::egui;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

const WACOM_VID: u16 = 0x056A;
const INTUOS_PT_S_PID: u16 = 0x0302;
const TOUCH_INTERFACE: i32 = 1;
/// Rango de las coordenadas táctiles (12 bits en ambos ejes).
const TOUCH_MAX: f32 = 4096.0;
/// X e Y usan el mismo rango, pero la superficie es 1,6 veces más ancha que
/// alta: un paso en Y es físicamente más corto. Se corrige en los gestos.
const TOUCH_ASPECT: f32 = 15200.0 / 9500.0;

pub const STATUS_SEARCHING: u8 = 0;
pub const STATUS_CONNECTED: u8 = 1;
pub const STATUS_RECEIVING: u8 = 2;

/// Un dedo: posición normalizada 0..1.
#[derive(Clone, Copy, Debug)]
pub struct Contact {
    pub x: f32,
    pub y: f32,
}

pub struct TouchFrame {
    pub contacts: BTreeMap<u8, Contact>,
    pub raw: Vec<u8>,
}

/// Lo que la interfaz debe hacer con el lienzo.
#[derive(Default)]
pub struct Gesture {
    /// Desplazamiento en píxeles de pantalla.
    pub pan: egui::Vec2,
    /// Multiplicador de zoom (1 = sin cambio).
    pub zoom: f32,
    /// Centro del pellizco, normalizado 0..1 sobre la tableta.
    pub zoom_center: Option<(f32, f32)>,
}

pub struct TouchPad {
    rx: Receiver<TouchFrame>,
    status: Arc<AtomicU8>,
    prev: BTreeMap<u8, Contact>,
    pub last_raw: Vec<u8>,
    pub fingers: usize,
    /// Píxeles de pantalla por recorrido completo de la tableta.
    pub sensitivity: f32,
}

impl TouchPad {
    pub fn start(ctx: egui::Context) -> Self {
        let (tx, rx) = mpsc::channel();
        let status = Arc::new(AtomicU8::new(STATUS_SEARCHING));
        let st = status.clone();
        thread::spawn(move || reader_loop(tx, st, ctx));
        Self { rx, status, prev: BTreeMap::new(), last_raw: Vec::new(), fingers: 0, sensitivity: 2400.0 }
    }

    pub fn status(&self) -> u8 {
        self.status.load(Ordering::Relaxed)
    }

    /// Procesa los paquetes pendientes y devuelve el gesto acumulado.
    /// Un dedo: mover el lienzo. Dos dedos: mover y pellizcar para el zoom.
    /// Con `ignore` (lápiz cerca) se descartan los dedos: rechazo de palma.
    pub fn poll(&mut self, ignore: bool) -> Gesture {
        let mut g = Gesture { zoom: 1.0, ..Default::default() };
        while let Ok(frame) = self.rx.try_recv() {
            if !frame.raw.is_empty() {
                self.last_raw = frame.raw;
            }
            let now = frame.contacts;
            self.fingers = now.len();
            if ignore {
                self.prev = now;
                continue;
            }
            let common: Vec<u8> = now.keys().filter(|k| self.prev.contains_key(k)).copied().take(2).collect();
            if now.len() == 1 && common.len() == 1 {
                let (a0, a1) = (self.prev[&common[0]], now[&common[0]]);
                g.pan += egui::vec2(a1.x - a0.x, (a1.y - a0.y) / TOUCH_ASPECT) * self.sensitivity;
            } else if now.len() >= 2 && common.len() == 2 {
                let (a0, b0) = (self.prev[&common[0]], self.prev[&common[1]]);
                let (a1, b1) = (now[&common[0]], now[&common[1]]);
                let c0 = ((a0.x + b0.x) / 2.0, (a0.y + b0.y) / 2.0);
                let c1 = ((a1.x + b1.x) / 2.0, (a1.y + b1.y) / 2.0);
                g.pan += egui::vec2(c1.0 - c0.0, (c1.1 - c0.1) / TOUCH_ASPECT) * self.sensitivity;
                let dist = |a: Contact, b: Contact| ((a.x - b.x).powi(2) + ((a.y - b.y) / TOUCH_ASPECT).powi(2)).sqrt();
                let (d0, d1) = (dist(a0, b0), dist(a1, b1));
                if d0 > 0.02 && d1 > 0.02 {
                    let ratio = d1 / d0;
                    // Ignorar microvariaciones para que desplazar no haga zoom.
                    if (ratio - 1.0).abs() > 0.004 {
                        g.zoom *= ratio;
                        g.zoom_center = Some(c1);
                    }
                }
            }
            self.prev = now;
        }
        g
    }
}

fn reader_loop(tx: Sender<TouchFrame>, status: Arc<AtomicU8>, ctx: egui::Context) {
    loop {
        status.store(STATUS_SEARCHING, Ordering::Relaxed);
        if let Some(dev) = open_touch() {
            status.store(STATUS_CONNECTED, Ordering::Relaxed);
            ctx.request_repaint();
            let mut contacts: BTreeMap<u8, Contact> = BTreeMap::new();
            let mut buf = [0u8; 64];
            loop {
                match dev.read_timeout(&mut buf, 500) {
                    Ok(0) => {
                        // Sin datos en 500 ms: si hubo dedos, se han levantado.
                        if !contacts.is_empty() {
                            contacts.clear();
                            let _ = tx.send(TouchFrame { contacts: contacts.clone(), raw: Vec::new() });
                        }
                    }
                    Ok(n) => {
                        let data = &buf[..n];
                        parse(data, &mut contacts);
                        status.store(STATUS_RECEIVING, Ordering::Relaxed);
                        if tx.send(TouchFrame { contacts: contacts.clone(), raw: data.to_vec() }).is_err() {
                            return;
                        }
                        ctx.request_repaint();
                    }
                    Err(_) => break, // desconectada
                }
            }
        }
        ctx.request_repaint();
        thread::sleep(Duration::from_secs(2));
    }
}

fn open_touch() -> Option<hidapi::HidDevice> {
    let api = hidapi::HidApi::new().ok()?;
    let info = api
        .device_list()
        .find(|d| d.vendor_id() == WACOM_VID && d.product_id() == INTUOS_PT_S_PID && d.interface_number() == TOUCH_INTERFACE)?
        .clone();
    info.open_device(&api).ok()
}

fn parse(data: &[u8], contacts: &mut BTreeMap<u8, Contact>) {
    if data.len() < 2 || data[0] != 0x02 {
        return;
    }
    let count = (data[1] & 0x07) as usize;
    for i in 0..count {
        let o = 2 + 8 * i;
        if o + 5 > data.len() {
            break;
        }
        let id = data[o];
        if id == 0x81 {
            // Máscara de dedos apoyados: quita los que ya no están (más fiable
            // que esperar al mensaje de "levantado").
            let mask = u32::from_le_bytes([data[o + 1], data[o + 2], data[o + 3], 0]);
            contacts.retain(|slot, _| mask & (1 << *slot) != 0);
            continue;
        }
        if !(2..=17).contains(&id) {
            continue;
        }
        let slot = id - 2;
        if data[o + 1] & 0x80 != 0 {
            let x = ((data[o + 2] as u16) << 4) | (data[o + 4] >> 4) as u16;
            let y = ((data[o + 3] as u16) << 4) | (data[o + 4] & 0x0f) as u16;
            contacts.insert(slot, Contact { x: x as f32 / TOUCH_MAX, y: y as f32 / TOUCH_MAX });
        } else {
            contacts.remove(&slot);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        let mut v: Vec<u8> = s.split_whitespace().map(|b| u8::from_str_radix(b, 16).unwrap()).collect();
        v.resize(64, 0);
        v
    }

    #[test]
    fn real_capture_three_fingers_and_mask() {
        let mut c = BTreeMap::new();
        // Paquete real con 3 dedos (ids 2, 3, 4).
        parse(&hex("02 03 02 90 af 19 02 04 04 00 03 90 6b 38 ed 05 04 00 04 90 5f e9 96 04 04 00"), &mut c);
        assert_eq!(c.len(), 3);
        assert!((c[&0].x * TOUCH_MAX - 0xaf0 as f32).abs() < 0.5 && (c[&0].y * TOUCH_MAX - 0x192 as f32).abs() < 0.5);
        // Dedo 4 (slot 2) levantado: estado 0x20.
        parse(&hex("02 01 04 20 5f e9 96 04 04 00"), &mut c);
        assert_eq!(c.len(), 2);
        // Máscara 0x81 = 0b01: solo queda el slot 0.
        parse(&hex("02 01 81 01 00 00 00 00 00 00"), &mut c);
        assert_eq!(c.keys().copied().collect::<Vec<_>>(), vec![0]);
        parse(&hex("02 01 81 00 00 00 00 00 00 00"), &mut c);
        assert!(c.is_empty());
    }

    #[test]
    fn two_fingers_then_lift_one() {
        let mut c = BTreeMap::new();
        let mut pkt = [0u8; 64];
        pkt[0] = 0x02;
        pkt[1] = 2;
        pkt[2..7].copy_from_slice(&[2, 0x80, 0x40, 0x20, 0x00]); // dedo 0: x=1024 y=512
        pkt[10..15].copy_from_slice(&[3, 0x80, 0x80, 0x80, 0x00]); // dedo 1: x=2048 y=2048
        parse(&pkt, &mut c);
        assert_eq!(c.len(), 2);
        assert!((c[&0].x - 0.25).abs() < 1e-3 && (c[&0].y - 0.125).abs() < 1e-3);
        pkt[1] = 1;
        pkt[2..7].copy_from_slice(&[2, 0x00, 0, 0, 0]);
        parse(&pkt, &mut c);
        assert_eq!(c.len(), 1);
    }
}
