//! Acceso a la tableta: abre sus interfaces HID y lee paquetes en hilos.

use crate::protocol::*;
use hidapi::{DeviceInfo, HidApi};
use std::sync::mpsc::Sender;
use std::thread::{self, JoinHandle};
use std::time::{SystemTime, UNIX_EPOCH};

/// Un paquete leído de la tableta.
#[derive(Debug, Clone)]
pub struct Packet {
    /// Milisegundos desde 1970 (momento de lectura).
    pub time_ms: u128,
    /// Interfaz USB de la que viene (0 = lápiz, 1 = táctil).
    pub interface: i32,
    pub data: Vec<u8>,
}

/// Devuelve las interfaces HID de la Intuos PT S conectada.
pub fn find_interfaces(api: &HidApi) -> Vec<DeviceInfo> {
    api.device_list()
        .filter(|d| d.vendor_id() == WACOM_VID && d.product_id() == INTUOS_PT_S_PID)
        .cloned()
        .collect()
}

/// Abre el lápiz (0), el táctil (1) y el ratón genérico (2), pasa el lápiz a modo Wacom y lanza
/// un hilo por interfaz que envía cada paquete leído por `tx`.
pub fn start_readers(api: &HidApi, interfaces: &[DeviceInfo], tx: Sender<Packet>) -> Vec<JoinHandle<()>> {
    let mut handles = Vec::new();
    for if_num in [0, 1, 2] {
        let Some(info) = interfaces.iter().find(|d| d.interface_number() == if_num) else {
            eprintln!("interfaz {if_num}: no encontrada");
            continue;
        };
        let dev = match info.open_device(api) {
            Ok(d) => d,
            Err(e) => {
                eprintln!("interfaz {if_num}: no se pudo abrir: {e}");
                eprintln!("  → En macOS: Ajustes > Privacidad y seguridad > Monitorización de entrada,");
                eprintln!("    activa tu terminal y vuelve a probar.");
                continue;
            }
        };

        if if_num == 0 {
            match dev.send_feature_report(&MODE_SWITCH_WACOM) {
                Ok(()) => eprintln!("lápiz: cambiado a modo Wacom"),
                Err(e) => eprintln!("lápiz: no se pudo cambiar de modo: {e}"),
            }
        }

        let tx = tx.clone();
        handles.push(thread::spawn(move || {
            let mut buf = [0u8; 64];
            loop {
                match dev.read(&mut buf) {
                    Ok(n) => {
                        let pkt = Packet {
                            time_ms: SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis(),
                            interface: if_num,
                            data: buf[..n].to_vec(),
                        };
                        if tx.send(pkt).is_err() {
                            return;
                        }
                    }
                    Err(e) => {
                        eprintln!("interfaz {if_num}: error de lectura: {e}");
                        return;
                    }
                }
            }
        }));
    }
    handles
}

/// Bytes en hexadecimal separados por espacios: "02 e1 e8 03".
pub fn hex(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ")
}
