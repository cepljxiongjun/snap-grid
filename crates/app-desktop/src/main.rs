mod app;
mod hotkey;
mod tray;
mod viewport;
mod worker;

use app::SnapGridApp;
use tracing_subscriber::EnvFilter;

fn main() -> eframe::Result {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        viewport: egui::ViewportBuilder::default()
            .with_title("SnapGrid — Pure Rust Screenshot & OCR Workspace")
            .with_inner_size([960.0, 620.0])
            .with_min_inner_size([640.0, 420.0]),
        ..Default::default()
    };

    eframe::run_native(
        "SnapGrid",
        options,
        Box::new(|cc| Ok(Box::new(SnapGridApp::new(cc)))),
    )
}
