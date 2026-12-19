//! Pizarra: lienzo infinito para dibujar con la tableta, escribir y pegar imágenes.

use eframe::egui;

mod app;
mod background;
mod model;
mod theme;
mod touch;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Pizarra")
            .with_inner_size([1440.0, 900.0])
            .with_min_inner_size([700.0, 450.0])
            .with_drag_and_drop(true)
            // macOS: el lienzo ocupa también la barra de título (solo quedan los semáforos).
            .with_fullsize_content_view(true)
            .with_titlebar_shown(false)
            .with_title_shown(false),
        ..Default::default()
    };
    eframe::run_native("Pizarra", options, Box::new(|cc| Ok(Box::new(app::Pizarra::new(cc)))))
}
