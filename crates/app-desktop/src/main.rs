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
use egui_wgpu::{WgpuConfiguration, WgpuSetup, WgpuSetupCreateNew, wgpu};
use tracing_subscriber::EnvFilter;

fn build_fast_wgpu_options() -> WgpuConfiguration {
    let mut setup = WgpuSetupCreateNew::without_display_handle();

    // Prefer the always-awake integrated GPU (`LowPower`) instead of `HighPerformance`.
    // On hybrid-graphics Windows laptops this prevents waking a sleeping discrete GPU
    // (1.5–3s stall) on app startup AND every time a fullscreen screenshot overlay opens.
    setup.power_preference = wgpu::PowerPreference::from_env()
        .unwrap_or(wgpu::PowerPreference::LowPower);

    // On Windows, go directly to DX12 + built-in FXC (d3dcompiler_47.dll) so startup does
    // not probe Vulkan ICD layers, OpenGL/EGL drivers, or scan PATH for dxcompiler.dll.
    #[cfg(target_os = "windows")]
    {
        setup.instance_descriptor.backends =
            wgpu::Backends::from_env().unwrap_or(wgpu::Backends::DX12);
        setup.instance_descriptor.backend_options.dx12.shader_compiler =
            wgpu::Dx12Compiler::from_env().unwrap_or(wgpu::Dx12Compiler::Fxc);
    }

    WgpuConfiguration {
        wgpu_setup: WgpuSetup::CreateNew(setup),
        ..Default::default()
    }
}

fn main() -> eframe::Result {
    let process_start = std::time::Instant::now();

    // Kick off CJK system font disk read immediately so it runs in parallel with winit/wgpu init.
    let pending_cjk_font = fonts::prefetch_cjk_font_async();

    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        wgpu_options: build_fast_wgpu_options(),
        viewport: egui::ViewportBuilder::default()
            .with_title("SnapGrid — 纯 Rust 跨平台截图与结构化 OCR")
            .with_inner_size([1080.0, 720.0])
            .with_min_inner_size([720.0, 480.0]),
        ..Default::default()
    };

    eframe::run_native(
        "SnapGrid",
        options,
        Box::new(move |cc| Ok(Box::new(SnapGridApp::new(cc, process_start, pending_cjk_font)))),
    )
}
