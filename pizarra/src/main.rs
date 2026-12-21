//! Pizarra: lienzo infinito para dibujar con la tableta, escribir y pegar imágenes.

// En Windows un programa es "de consola" o "de ventanas". Sin esta línea, al
// abrir pizarra.exe con doble clic aparecería además una ventana negra de
// consola. Solo se aplica a la versión release (`not(debug_assertions)`): en
// desarrollo la consola viene bien para ver los mensajes de error.
// `cfg_attr(condición, atributo)` = "pon este atributo solo si se cumple la
// condición"; en macOS no hace nada.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use eframe::egui;

mod ai;
mod app;
mod chat;
mod cleanup;
mod background;
mod edges;
mod erase;
mod esquema;
mod ink;
mod gestures;
mod iconpacks;
mod icons;
mod lazo;
mod markdown;
mod model;
mod nodes;
mod pdf;
mod pdf_doc;
mod pen;
mod projects;
mod shapes;
mod svg;
mod syscursor;
mod tablet;
mod theme;
mod touch;

fn main() -> eframe::Result {
    // "Baja latencia" desactiva la sincronía vertical: el trazo aparece antes
    // a cambio de más consumo (se lee al arrancar).
    let low_latency = ink::InkSettings::load().low_latency;
    let options = eframe::NativeOptions {
        wgpu_options: eframe::WgpuConfiguration {
            surface: eframe::SurfaceConfig {
                present_mode: if low_latency {
                    eframe::wgpu::PresentMode::AutoNoVsync
                } else {
                    eframe::wgpu::PresentMode::AutoVsync
                },
                // En macOS esto da `latencia + 1` búferes en la capa Metal.
                // - Con vsync, 1 (2 búferes): no se acumulan frames por delante.
                // - Sin vsync, 2 (3 búferes): con solo 2, uno lo tiene la
                //   pantalla y el otro es el que se pinta, así que cada frame
                //   (que ya leyó el lápiz) se quedaba esperando en
                //   `nextDrawable` a la pantalla, igual que con vsync. Con 3
                //   siempre hay uno libre: el frame se pinta en cuanto llega el
                //   paquete y la pantalla coge el más reciente.
                desired_maximum_frame_latency: Some(if low_latency { 2 } else { 1 }),
            },
            ..Default::default()
        },
        viewport: egui::ViewportBuilder::default()
            .with_title("Pizarra")
            // Icono de la ventana (barra de tareas de Windows; en macOS el del
            // Dock sale del .icns de la app, pero así también vale sin empaquetar).
            .with_icon(std::sync::Arc::new(
                eframe::icon_data::from_png_bytes(include_bytes!("../assets/icono-256.png")).unwrap_or_default(),
            ))
            .with_inner_size([1440.0, 900.0])
            .with_min_inner_size([700.0, 450.0])
            .with_drag_and_drop(true)
            // macOS: el lienzo ocupa también la barra de título (solo quedan los semáforos).
            // En Windows estas tres opciones se ignoran: queda la barra de título normal.
            .with_fullsize_content_view(true)
            .with_titlebar_shown(false)
            .with_title_shown(false),
        ..Default::default()
    };
    eframe::run_native("Pizarra", options, Box::new(|cc| Ok(Box::new(app::Pizarra::new(cc)))))
}
