//! Transparent, frameless secondary viewports powered by `egui` multi-viewport support.
//!
//! These placeholders establish the multi-window architecture for:
//! 1. Fullscreen / region capture & live annotation overlay (`capture_overlay`)
//! 2. Always-on-top pinned screenshot floating window (`pin_window`)

use egui::{Color32, Context, CornerRadius, Frame, Margin, Stroke, ViewportBuilder, ViewportId};

/// State for the transparent borderless capture overlay placeholder.
#[derive(Debug, Default)]
pub struct OverlayViewportState {
    pub open: bool,
    pub opacity: f32,
}

impl OverlayViewportState {
    pub fn new() -> Self {
        Self {
            open: false,
            opacity: 0.35,
        }
    }
}

/// State for the borderless always-on-top pinned window placeholder.
#[derive(Debug, Default)]
pub struct PinViewportState {
    pub open: bool,
    pub label: String,
}

impl PinViewportState {
    pub fn new() -> Self {
        Self {
            open: false,
            label: "Pinned Screenshot Placeholder".to_owned(),
        }
    }
}

/// Renders the transparent, frameless capture overlay viewport when active.
pub fn show_capture_overlay_viewport(ctx: &Context, state: &mut OverlayViewportState) {
    if !state.open {
        return;
    }

    let viewport_id = ViewportId::from_hash_of("snap_grid_capture_overlay");
    let builder = ViewportBuilder::default()
        .with_title("SnapGrid Capture Overlay")
        .with_decorations(false)
        .with_transparent(true)
        .with_always_on_top()
        .with_inner_size([640.0, 360.0]);

    ctx.show_viewport_immediate(viewport_id, builder, |ui, _class| {
        if ui.input(|i| i.viewport().close_requested() || i.key_pressed(egui::Key::Escape)) {
            state.open = false;
        }

        let alpha = (state.opacity.clamp(0.05, 0.85) * 255.0) as u8;
        let frame = Frame::NONE
            .fill(Color32::from_rgba_unmultiplied(15, 23, 42, alpha))
            .stroke(Stroke::new(2.0, Color32::from_rgb(56, 189, 248)))
            .inner_margin(Margin::same(16));

        egui::CentralPanel::default().frame(frame).show(ui, |ui| {
            ui.heading("Transparent Frameless Capture Overlay (Placeholder)");
            ui.label("Press Esc or click Close to dismiss. Region rubber-band selection & live annotations will live here.");
            ui.add(egui::Slider::new(&mut state.opacity, 0.1..=0.8).text("Backdrop Opacity"));
            if ui.button("Close Overlay").clicked() {
                state.open = false;
            }
        });
    });
}

/// Renders the frameless always-on-top pinned screenshot viewport when active.
pub fn show_pin_viewport(ctx: &Context, state: &mut PinViewportState) {
    if !state.open {
        return;
    }

    let viewport_id = ViewportId::from_hash_of("snap_grid_pin_window");
    let builder = ViewportBuilder::default()
        .with_title("SnapGrid Pin")
        .with_decorations(false)
        .with_transparent(true)
        .with_always_on_top()
        .with_inner_size([360.0, 220.0]);

    ctx.show_viewport_immediate(viewport_id, builder, |ui, _class| {
        if ui.input(|i| i.viewport().close_requested() || i.key_pressed(egui::Key::Escape)) {
            state.open = false;
        }

        let frame = Frame::NONE
            .fill(Color32::from_rgba_unmultiplied(30, 41, 59, 235))
            .stroke(Stroke::new(1.5, Color32::from_rgb(99, 102, 241)))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::same(12));

        egui::CentralPanel::default().frame(frame).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.strong(&state.label);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("✕").clicked() {
                        state.open = false;
                    }
                });
            });
            ui.separator();
            ui.label("Always-on-top frameless pin viewport placeholder (egui multi-viewport).");
        });
    });
}
