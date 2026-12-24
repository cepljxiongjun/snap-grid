#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod clipboard;
mod config;
mod fonts;
mod hotkey;
mod overlay;
mod overlay_icons;
mod pin;
mod tray;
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
            .with_title("SnapGrid — 纯 Rust 跨平台截图与结构化 OCR")
            .with_inner_size([1080.0, 720.0])
            .with_min_inner_size([720.0, 480.0]),
        ..Default::default()
    };

    eframe::run_native(
        "SnapGrid",
        options,
        Box::new(|cc| Ok(Box::new(SnapGridApp::new(cc)))),
    )
}
