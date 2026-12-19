//! Prototipo: lee los paquetes crudos de una Wacom Intuos PT S y los muestra.
//!
//! Uso:
//!   cargo run -- list     # lista las interfaces HID de la tableta
//!   cargo run             # pasa el lápiz a modo Wacom y muestra paquetes

mod protocol;

use hidapi::{DeviceInfo, HidApi};
use protocol::*;
use std::thread;

fn main() {
    let api = HidApi::new().expect("no se pudo iniciar hidapi");
    let interfaces: Vec<DeviceInfo> = api
        .device_list()
        .filter(|d| d.vendor_id() == WACOM_VID && d.product_id() == INTUOS_PT_S_PID)
        .cloned()
        .collect();

    if interfaces.is_empty() {
        eprintln!("No encuentro la Intuos PT S (056A:0302). ¿Está conectada?");
        std::process::exit(1);
    }

    if std::env::args().nth(1).as_deref() == Some("list") {
        for d in &interfaces {
            println!(
                "interfaz {}  usage_page=0x{:04x} usage=0x{:04x}",
                d.interface_number(),
                d.usage_page(),
                d.usage()
            );
        }
        return;
    }

    // Interfaz 0 = lápiz, interfaz 1 = táctil y botones.
    // (La 2 es el ratón genérico que usa macOS; no la necesitamos.)
    let mut handles = Vec::new();
    for if_num in [0, 1] {
        let Some(info) = interfaces.iter().find(|d| d.interface_number() == if_num) else {
            eprintln!("interfaz {if_num}: no encontrada");
            continue;
        };
        let dev = match info.open_device(&api) {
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
                Ok(()) => println!("lápiz: cambiado a modo Wacom"),
                Err(e) => eprintln!("lápiz: no se pudo cambiar de modo: {e}"),
            }
        }

        handles.push(thread::spawn(move || {
            let mut buf = [0u8; 64];
            loop {
                let n = match dev.read(&mut buf) {
                    Ok(n) => n,
                    Err(e) => {
                        eprintln!("interfaz {if_num}: error de lectura: {e}");
                        return;
                    }
                };
                let data = &buf[..n];
                if if_num == 0 {
                    if let Some(ev) = parse_pen(data) {
                        print_pen(&ev);
                        continue;
                    }
                }
                println!("if{if_num} [{n:2}] {}", hex(data));
            }
        }));
    }

    println!("Escuchando… (Ctrl+C para salir)");
    for h in handles {
        let _ = h.join();
    }
}

fn print_pen(ev: &PenEvent) {
    if !ev.in_range {
        println!("lápiz: fuera de rango");
        return;
    }
    let bar_len = (ev.pressure as usize * 20) / MAX_PRESSURE as usize;
    println!(
        "{:<6} x={:5} y={:5} presión={:4} {:<20} {}{}{}",
        match ev.tool {
            Tool::Pen => "lápiz",
            Tool::Eraser => "goma",
        },
        ev.x,
        ev.y,
        ev.pressure,
        "█".repeat(bar_len),
        if ev.tip { "[punta]" } else { "" },
        if ev.button1 { "[b1]" } else { "" },
        if ev.button2 { "[b2]" } else { "" },
    );
}

fn hex(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ")
}
