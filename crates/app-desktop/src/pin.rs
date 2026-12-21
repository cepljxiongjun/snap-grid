//! Multi-window always-on-top frameless pinned screenshot viewports.
//!
//! Each pinned screenshot runs in its own borderless transparent `egui` viewport with:
//! - Drag-to-move (`ViewportCommand::StartDrag`)
//! - Mouse-wheel scaling (`0.25x` – `4.0x`)
//! - `Ctrl + Scroll` or slider opacity adjustment (`20%` – `100%`)
//! - Hover quick actions: Copy to clipboard, Save PNG, OCR, 1:1 reset, Close (`Esc`).

use core_models::ImageRegion;
use core_ocr::OcrMode;
use egui::{
    Color32, ColorImage, Context, CornerRadius, Frame, Key, Margin, Pos2, Rect, Sense, Stroke,
    TextureHandle, TextureOptions, Vec2, ViewportBuilder, ViewportCommand, ViewportId,
};

/// Actions requested from a pinned screenshot window back to the main app.
#[derive(Debug)]
pub enum PinAction {
    CopyImage(ImageRegion),
    SavePng(ImageRegion),
    RunOcr { image: ImageRegion, mode: OcrMode },
}

struct PinWindow {
    id: u64,
    image: ImageRegion,
    texture: Option<TextureHandle>,
    scale: f32,
    opacity: f32,
    open: bool,
}

impl PinWindow {
    fn base_logical_size(&self) -> Vec2 {
        let dpi = if self.image.scale_factor.is_finite() && self.image.scale_factor > 0.1 {
            self.image.scale_factor
        } else {
            1.0
        };
        Vec2::new(
            (self.image.width as f32 / dpi).max(80.0),
            (self.image.height as f32 / dpi).max(60.0),
        )
    }

    fn current_size(&self) -> Vec2 {
        self.base_logical_size() * self.scale
    }

    fn ensure_texture(&mut self, ctx: &Context) -> &TextureHandle {
        self.texture.get_or_insert_with(|| {
            let color_image = ColorImage::from_rgba_unmultiplied(
                [self.image.width as usize, self.image.height as usize],
                &self.image.rgba,
            );
            ctx.load_texture(
                format!("pin_window_{}", self.id),
                color_image,
                TextureOptions::LINEAR,
            )
        })
    }
}

/// Manages all active floating pinned screenshot viewports.
#[derive(Default)]
pub struct PinManager {
    pins: Vec<PinWindow>,
    next_id: u64,
}

impl PinManager {
    pub fn new() -> Self {
        Self {
            pins: Vec::new(),
            next_id: 1,
        }
    }

    pub fn count(&self) -> usize {
        self.pins.len()
    }

    /// Creates a new floating always-on-top pin window displaying `image`.
    pub fn add_pin(&mut self, image: ImageRegion) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        self.pins.push(PinWindow {
            id,
            image,
            texture: None,
            scale: 1.0,
            opacity: 1.0,
            open: true,
        });
        id
    }

    /// Closes all currently open pinned windows.
    pub fn close_all(&mut self) {
        self.pins.clear();
    }

    /// Renders every active pin viewport and collects any actions emitted this frame.
    pub fn show_all(&mut self, ctx: &Context) -> Vec<PinAction> {
        let mut actions = Vec::new();

        for pin in &mut self.pins {
            if !pin.open {
                continue;
            }

            let viewport_id = ViewportId::from_hash_of(("snap_grid_pin", pin.id));
            let initial_size = pin.current_size();
            let builder = ViewportBuilder::default()
                .with_title(format!("SnapGrid Pin #{}", pin.id))
                .with_decorations(false)
                .with_transparent(true)
                .with_always_on_top()
                .with_inner_size([initial_size.x, initial_size.y]);

            ctx.show_viewport_immediate(viewport_id, builder, |ui, _class| {
                let vp_ctx = ui.ctx().clone();
                if ui.input(|i| i.viewport().close_requested() || i.key_pressed(Key::Escape)) {
                    pin.open = false;
                    return;
                }

                // Mouse wheel zooms window; Ctrl + wheel adjusts window opacity.
                let (scroll_y, ctrl_down) =
                    ui.input(|i| (i.smooth_scroll_delta.y, i.modifiers.ctrl));
                if scroll_y.abs() > 0.1 {
                    if ctrl_down {
                        pin.opacity = (pin.opacity + scroll_y.signum() * 0.05).clamp(0.2, 1.0);
                    } else {
                        let factor = if scroll_y > 0.0 { 1.08 } else { 1.0 / 1.08 };
                        let next_scale = (pin.scale * factor).clamp(0.25, 4.0);
                        if (next_scale - pin.scale).abs() > 0.001 {
                            pin.scale = next_scale;
                            let next_size = pin.current_size();
                            vp_ctx.send_viewport_cmd(ViewportCommand::InnerSize(next_size));
                        }
                    }
                }

                let frame = Frame::NONE
                    .fill(Color32::TRANSPARENT)
                    .stroke(Stroke::new(1.5, Color32::from_rgb(99, 102, 241)))
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(Margin::ZERO);

                egui::CentralPanel::default().frame(frame).show(ui, |ui| {
                    let full_rect = ui.max_rect();
                    let tex_id = pin.ensure_texture(&vp_ctx).id();
                    let alpha = (pin.opacity.clamp(0.2, 1.0) * 255.0).round() as u8;

                    ui.painter().image(
                        tex_id,
                        full_rect,
                        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                        Color32::from_rgba_unmultiplied(255, 255, 255, alpha),
                    );

                    // Dragging the body initiates native OS window drag.
                    let drag_resp = ui.allocate_rect(full_rect, Sense::drag());
                    if drag_resp.drag_started() {
                        vp_ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                    }

                    // Show compact floating control bar while pointer hovers the pin window.
                    let pointer_inside = ui.input(|i| i.pointer.hover_pos().is_some());
                    if pointer_inside {
                        egui::Area::new(egui::Id::unique(("pin_hud", pin.id)))
                            .fixed_pos(full_rect.min + Vec2::new(6.0, 6.0))
                            .order(egui::Order::Foreground)
                            .show(&vp_ctx, |ui| {
                                let mut visuals = egui::Visuals::dark();
                                visuals.override_text_color =
                                    Some(Color32::from_rgb(248, 250, 252));
                                visuals.widgets.inactive.bg_fill = Color32::from_rgb(30, 41, 59);
                                visuals.widgets.inactive.weak_bg_fill =
                                    Color32::from_rgb(30, 41, 59);
                                ui.style_mut().visuals = visuals;
                                Frame::NONE
                                    .fill(Color32::from_rgba_unmultiplied(15, 23, 42, 240))
                                    .stroke(Stroke::new(1.0, Color32::from_rgb(99, 102, 241)))
                                    .corner_radius(CornerRadius::same(5))
                                    .inner_margin(Margin::symmetric(6, 4))
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            ui.label(format!("{:.0}%", pin.scale * 100.0));
                                            if ui.small_button("1:1").clicked() {
                                                pin.scale = 1.0;
                                                vp_ctx.send_viewport_cmd(
                                                    ViewportCommand::InnerSize(pin.current_size()),
                                                );
                                            }
                                            ui.add(
                                                egui::Slider::new(&mut pin.opacity, 0.2..=1.0)
                                                    .show_value(false)
                                                    .custom_formatter(|v, _| {
                                                        format!("{:.0}%", v * 100.0)
                                                    }),
                                            )
                                            .on_hover_text("透明度（也可 Ctrl + 滚轮调节）");
                                            if ui.small_button("复制").clicked() {
                                                actions.push(PinAction::CopyImage(
                                                    pin.image.clone(),
                                                ));
                                            }
                                            if ui.small_button("保存").clicked() {
                                                actions.push(PinAction::SavePng(
                                                    pin.image.clone(),
                                                ));
                                            }
                                            if ui.small_button("识别").clicked() {
                                                actions.push(PinAction::RunOcr {
                                                    image: pin.image.clone(),
                                                    mode: OcrMode::Auto,
                                                });
                                            }
                                            if ui.small_button("关闭").clicked() {
                                                pin.open = false;
                                            }
                                        });
                                    });
                            });
                    }
                });
            });
        }

        self.pins.retain(|pin| pin.open);
        actions
    }
}
