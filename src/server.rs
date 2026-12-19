//! Servidor web local mínimo (solo librería estándar) que muestra los
//! paquetes en vivo en el navegador mediante Server-Sent Events.
//!
//! - `GET /`        → la página del visor (web/index.html, incluida en el binario)
//! - `GET /events`  → flujo de eventos: una línea JSON por paquete
//!
//! Además guarda cada paquete en `captures/<fecha>.log` para analizarlo luego.

use crate::device::{hex, Packet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

const INDEX_HTML: &str = include_str!("../web/index.html");

type Clients = Arc<Mutex<Vec<SyncSender<String>>>>;

pub fn serve(port: u16, packets: Receiver<Packet>) -> std::io::Result<()> {
    let clients: Clients = Arc::new(Mutex::new(Vec::new()));

    // Archivo de captura
    fs::create_dir_all("captures")?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let capture_path = format!("captures/{stamp}.log");
    let mut capture = File::create(&capture_path)?;
    eprintln!("grabando paquetes en {capture_path}");

    // Hilo "hub": reparte cada paquete a todos los navegadores conectados.
    let hub_clients = clients.clone();
    thread::spawn(move || {
        for p in packets {
            let _ = writeln!(capture, "{} if{} {}", p.time_ms, p.interface, hex(&p.data));
            let bytes: Vec<String> = p.data.iter().map(|b| b.to_string()).collect();
            let json = format!(
                r#"{{"t":{},"if":{},"d":[{}]}}"#,
                p.time_ms,
                p.interface,
                bytes.join(",")
            );
            hub_clients.lock().unwrap().retain(|c| match c.try_send(json.clone()) {
                Ok(()) | Err(TrySendError::Full(_)) => true,
                Err(TrySendError::Disconnected(_)) => false,
            });
        }
    });

    let listener = TcpListener::bind(("127.0.0.1", port))?;
    eprintln!("visor en http://localhost:{port}");
    for stream in listener.incoming().flatten() {
        let clients = clients.clone();
        thread::spawn(move || {
            let _ = handle(stream, clients);
        });
    }
    Ok(())
}

fn handle(mut stream: TcpStream, clients: Clients) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request_line = String::new();
    reader.read_line(&mut request_line)?;
    // Consumir las cabeceras hasta la línea vacía.
    let mut line = String::new();
    while reader.read_line(&mut line)? > 2 {
        line.clear();
    }
    let path = request_line.split_whitespace().nth(1).unwrap_or("/");

    match path {
        "/" | "/index.html" => {
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{}",
                INDEX_HTML.len(),
                INDEX_HTML
            )?;
        }
        "/events" => {
            let (tx, rx) = mpsc::sync_channel::<String>(1024);
            clients.lock().unwrap().push(tx);
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\nConnection: keep-alive\r\n\r\n"
            )?;
            stream.flush()?;
            loop {
                match rx.recv_timeout(Duration::from_secs(10)) {
                    Ok(json) => write!(stream, "data: {json}\n\n")?,
                    // Latido para detectar navegadores que se han ido.
                    Err(mpsc::RecvTimeoutError::Timeout) => write!(stream, ": ping\n\n")?,
                    Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
                }
                stream.flush()?;
            }
        }
        _ => {
            write!(stream, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
        }
    }
    Ok(())
}
