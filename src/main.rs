//! Prototipo: lee los paquetes crudos de una Wacom Intuos PT S.
//!
//! Uso:
//!   cargo run -- list          # lista las interfaces HID de la tableta
//!   cargo run                  # muestra los paquetes en la terminal
//!   cargo run -- serve [port]  # visor web en http://localhost:7878

mod device;
mod protocol;
mod server;

use device::{hex, Packet};
use hidapi::HidApi;
use protocol::*;
use std::sync::mpsc;

fn main() {
    let api = HidApi::new().expect("no se pudo iniciar hidapi");
    let interfaces = device::find_interfaces(&api);
    if interfaces.is_empty() {
        eprintln!("No encuentro la Intuos PT S (056A:0302). ¿Está conectada?");
        std::process::exit(1);
    }

    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("list") => {
            for d in &interfaces {
                println!(
                    "interfaz {}  usage_page=0x{:04x} usage=0x{:04x}",
                    d.interface_number(),
                    d.usage_page(),
                    d.usage()
                );
            }
        }
        Some("serve") => {
            let port = args.get(1).and_then(|p| p.parse().ok()).unwrap_or(7878);
            let (tx, rx) = mpsc::channel::<Packet>();
            let _readers = device::start_readers(&api, &interfaces, tx);
            if let Err(e) = server::serve(port, rx) {
                eprintln!("error del servidor: {e}");
                std::process::exit(1);
            }
        }
        _ => {
            let (tx, rx) = mpsc::channel::<Packet>();
            let _readers = device::start_readers(&api, &interfaces, tx);
            eprintln!("Escuchando… (Ctrl+C para salir)");
            for p in rx {
                match (p.interface, parse_pen(&p.data)) {
                    (0, Some(ev)) => print_pen(&ev),
                    _ => println!("if{} [{:2}] {}", p.interface, p.data.len(), hex(&p.data)),
                }
            }
        }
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
