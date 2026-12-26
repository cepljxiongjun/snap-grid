//! Fullscreen frozen multi-monitor capture overlay with HiDPI-accurate selection,
//! 8-direction resize handles, keyboard pixel nudging, live pixel magnifier loupe,
//! coordinate/RGB/size HUD, real-time vector annotation editing (`AnnotationStack`),
//! and `tiny-skia` / `ab_glyph` rasterization on export.

use std::time::Instant;

use core_annotate::{
    AnnotationCommand, AnnotationId, AnnotationItem, AnnotationKind, AnnotationStack, StrokeStyle,
    contrasting_label_color, rasterize_annotations,
};
use core_capture::MonitorCapture;
use core_models::{ColorRgba, ImageRegion, MonitorDescriptor, Point2D, RectI32, RectU32};
use core_ocr::OcrMode;
use egui::{
    Align2, Color32, ColorImage, Context, CornerRadius, CursorIcon, FontId, Frame, Key, Margin,
    Pos2, Rect, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, Vec2, ViewportBuilder,
    ViewportId,
};
use tracing::info;

use crate::worker::PreparedOverlaySnapshot;

use crate::overlay_icons::{
    ButtonTone, IconKind, SELECTION_BLUE, apply_light_card_visuals, color_swatch_button,
    light_card_frame, size_dot_button, subbar_pill_button, toolbar_divider, toolbar_drag_grip,
    toolbar_icon_button,
};

/// Result emitted when the user finishes or cancels an overlay capture session.
#[derive(Debug)]
pub enum OverlayOutcome {
    None,
    Cancelled,
    Copy(ImageRegion),
    Pin(ImageRegion),
    SavePng(ImageRegion),
    RunOcr { image: ImageRegion, mode: OcrMode },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OverlayTool {
    /// Adjust selection rectangle (default).
    Region,
    /// Select and drag/delete existing vector annotations.
    Select,
    /// Click or drag over existing annotations to remove them.
    Eraser,
    Rectangle,
    Ellipse,
    Arrow,
    Freehand,
    Mosaic,
    Text,
    StepNumber,
}

impl OverlayTool {
    fn is_drawing(self) -> bool {
        !matches!(self, Self::Region | Self::Select | Self::Eraser)
    }

    fn has_style_bar(self) -> bool {
        self != Self::Region
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResizeHandle {
    NorthWest,
    North,
    NorthEast,
    East,
    SouthEast,
    South,
    SouthWest,
    West,
}

impl ResizeHandle {
    const ALL: [Self; 8] = [
        Self::NorthWest,
        Self::North,
        Self::NorthEast,
        Self::East,
        Self::SouthEast,
        Self::South,
        Self::SouthWest,
        Self::West,
    ];

    fn position_on(self, rect: Rect) -> Pos2 {
        match self {
            Self::NorthWest => rect.left_top(),
            Self::North => Pos2::new(rect.center().x, rect.top()),
            Self::NorthEast => rect.right_top(),
            Self::East => Pos2::new(rect.right(), rect.center().y),
            Self::SouthEast => rect.right_bottom(),
            Self::South => Pos2::new(rect.center().x, rect.bottom()),
            Self::SouthWest => rect.left_bottom(),
            Self::West => Pos2::new(rect.left(), rect.center().y),
        }
    }

    fn cursor_icon(self) -> CursorIcon {
        match self {
            Self::NorthWest | Self::SouthEast => CursorIcon::ResizeNwSe,
            Self::NorthEast | Self::SouthWest => CursorIcon::ResizeNeSw,
            Self::North | Self::South => CursorIcon::ResizeVertical,
            Self::East | Self::West => CursorIcon::ResizeHorizontal,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum DragMode {
    None,
    CreatingSelection { anchor: Pos2 },
    MovingSelection { last_pos: Pos2 },
    ResizingSelection { handle: ResizeHandle },
    DrawingShape { anchor: Pos2, current: Pos2 },
    DrawingFreehand { points: Vec<Point2D> },
    MovingAnnotation { id: AnnotationId, last_pos: Pos2, total_dx: f32, total_dy: f32 },
}

struct PendingTextInput {
    origin: Pos2,
    buffer: String,
    just_opened: bool,
}

struct MonitorOverlay {
    monitor: MonitorDescriptor,
    image: ImageRegion,
    texture: Option<TextureHandle>,
    selection: Option<Rect>,
    drag_mode: DragMode,
    tool: OverlayTool,
    last_shape_tool: OverlayTool,
    active_color: ColorRgba,
    stroke_width: f32,
    font_size: f32,
    mosaic_block_size: u32,
    step_radius: f32,
    annotations: AnnotationStack,
    selected_annotation: Option<AnnotationId>,
    pending_text: Option<PendingTextInput>,
    toolbar_user_offset: Vec2,
    last_toolbar_rect: Option<Rect>,
    last_subbar_rect: Option<Rect>,
}

impl MonitorOverlay {
    fn from_capture(capture: MonitorCapture) -> Self {
        Self::from_parts(capture, None)
    }

    fn from_prepared(capture: MonitorCapture, texture: TextureHandle) -> Self {
        Self::from_parts(capture, Some(texture))
    }

    fn from_parts(capture: MonitorCapture, texture: Option<TextureHandle>) -> Self {
        Self {
            monitor: capture.monitor,
            image: capture.image,
            texture,
            selection: None,
            drag_mode: DragMode::None,
            tool: OverlayTool::Region,
            last_shape_tool: OverlayTool::Rectangle,
            active_color: ColorRgba::RED,
            stroke_width: 3.0,
            font_size: 20.0,
            mosaic_block_size: 22,
            step_radius: 13.0,
            annotations: AnnotationStack::new(),
            selected_annotation: None,
            pending_text: None,
            toolbar_user_offset: Vec2::ZERO,
            last_toolbar_rect: None,
            last_subbar_rect: None,
        }
    }

    fn ensure_texture(&mut self, ctx: &Context) -> &TextureHandle {
        self.texture.get_or_insert_with(|| {
            let color_image = ColorImage::from_rgba_premultiplied(
                [self.image.width as usize, self.image.height as usize],
                &self.image.rgba,
            );
            ctx.load_texture(
                format!("overlay_monitor_{}", self.monitor.id),
                color_image,
                TextureOptions::LINEAR,
            )
        })
    }

    /// Maps a logical viewport selection rectangle onto physical pixel coordinates in `self.image`.
    fn selection_to_physical(&self, sel: Rect, viewport_rect: Rect) -> RectU32 {
        let vw = viewport_rect.width().max(1.0);
        let vh = viewport_rect.height().max(1.0);
        let scale_x = self.image.width as f32 / vw;
        let scale_y = self.image.height as f32 / vh;

        let x0 = ((sel.min.x - viewport_rect.min.x) * scale_x)
            .round()
            .clamp(0.0, self.image.width as f32) as u32;
        let y0 = ((sel.min.y - viewport_rect.min.y) * scale_y)
            .round()
            .clamp(0.0, self.image.height as f32) as u32;
        let x1 = ((sel.max.x - viewport_rect.min.x) * scale_x)
            .round()
            .clamp(0.0, self.image.width as f32) as u32;
        let y1 = ((sel.max.y - viewport_rect.min.y) * scale_y)
            .round()
            .clamp(0.0, self.image.height as f32) as u32;

        RectU32::new(x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0))
    }

    /// Crops the selected region and bakes all vector annotations onto the physical RGBA8 buffer.
    fn crop_and_bake_selection(&self, viewport_rect: Rect) -> Option<ImageRegion> {
        let sel = self.selection?;
        let phys = self.selection_to_physical(sel, viewport_rect);
        if phys.is_empty() {
            return None;
        }
        let cropped = self.image.crop(phys).ok()?;
        let items = self.annotations.items();
        if items.is_empty() {
            return Some(cropped);
        }

        let scale_x = phys.width as f32 / sel.width().max(1.0);
        let scale_y = phys.height as f32 / sel.height().max(1.0);
        let mapped: Vec<AnnotationItem> = items
            .iter()
            .map(|item| {
                AnnotationItem::new(
                    item.id,
                    item.kind
                        .transform_to_crop(sel.min.x, sel.min.y, scale_x, scale_y),
                )
            })
            .collect();

        Some(rasterize_annotations(&cropped, &mapped).unwrap_or(cropped))
    }

    fn current_stroke(&self) -> StrokeStyle {
        StrokeStyle {
            color: self.active_color,
            width: self.stroke_width,
        }
    }

    fn build_shape_kind(&self, anchor: Pos2, current: Pos2) -> Option<AnnotationKind> {
        let rect = Rect::from_two_pos(anchor, current);
        let bounds = RectI32::new(
            rect.min.x.round() as i32,
            rect.min.y.round() as i32,
            rect.width().round().max(0.0) as u32,
            rect.height().round().max(0.0) as u32,
        );
        match self.tool {
            OverlayTool::Rectangle => {
                if rect.width() >= 2.0 && rect.height() >= 2.0 {
                    Some(AnnotationKind::Rectangle {
                        bounds,
                        stroke: self.current_stroke(),
                    })
                } else {
                    None
                }
            }
            OverlayTool::Ellipse => {
                if rect.width() >= 2.0 && rect.height() >= 2.0 {
                    Some(AnnotationKind::Ellipse {
                        bounds,
                        stroke: self.current_stroke(),
                    })
                } else {
                    None
                }
            }
            OverlayTool::Arrow => {
                if anchor.distance(current) >= 4.0 {
                    Some(AnnotationKind::Arrow {
                        start: Point2D::new(anchor.x, anchor.y),
                        end: Point2D::new(current.x, current.y),
                        stroke: self.current_stroke(),
                        head_length: (self.stroke_width * 4.5).max(12.0),
                    })
                } else {
                    None
                }
            }
            OverlayTool::Mosaic => {
                if rect.width() >= 4.0 && rect.height() >= 4.0 {
                    Some(AnnotationKind::Mosaic {
                        bounds,
                        block_size: self.mosaic_block_size,
                    })
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    fn next_step_number(&self) -> u32 {
        self.annotations
            .items()
            .iter()
            .filter_map(|item| match item.kind {
                AnnotationKind::StepNumber { number, .. } => Some(number),
                _ => None,
            })
            .max()
            .unwrap_or(0)
            .saturating_add(1)
    }

    fn erase_at(&mut self, pos: Pos2) -> bool {
        let hit = self
            .annotations
            .items()
            .iter()
            .rev()
            .find(|item| item.kind.hit_test(Point2D::new(pos.x, pos.y), 8.0))
            .map(|item| item.id);
        if let Some(id) = hit {
            self.annotations.execute(AnnotationCommand::Remove(id));
            if self.selected_annotation == Some(id) {
                self.selected_annotation = None;
            }
            true
        } else {
            false
        }
    }

    fn pointer_on_toolbar(&self, pos: Option<Pos2>) -> bool {
        let Some(p) = pos else {
            return false;
        };
        self.last_toolbar_rect.is_some_and(|r| r.contains(p))
            || self.last_subbar_rect.is_some_and(|r| r.contains(p))
    }

    fn commit_pending_text(&mut self) {
        if let Some(pending) = self.pending_text.take() {
            let trimmed = pending.buffer.trim();
            if !trimmed.is_empty() {
                let id = self.annotations.allocate_id();
                self.annotations.execute(AnnotationCommand::Add(AnnotationItem::new(
                    id,
                    AnnotationKind::Text {
                        origin: Point2D::new(pending.origin.x, pending.origin.y),
                        content: trimmed.to_owned(),
                        color: self.active_color,
                        font_size: self.font_size,
                    },
                )));
            }
        }
    }
}

/// Active multi-monitor frozen overlay capture session.
#[derive(Default)]
pub struct OverlaySession {
    overlays: Vec<MonitorOverlay>,
    active: bool,
    triggered_at: Option<Instant>,
    overlay_frames: u32,
}

impl OverlaySession {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn overlay_frames(&self) -> u32 {
        self.overlay_frames
    }

    pub fn triggered_at(&self) -> Option<Instant> {
        self.triggered_at
    }

    /// Starts a new frozen multi-monitor overlay session from a [`PreparedOverlaySnapshot`]
    /// whose `ColorImage` buffers were already built off the UI thread.
    pub fn open_with_prepared_snapshot(
        &mut self,
        ctx: &Context,
        prepared: PreparedOverlaySnapshot,
    ) {
        let t_upload = Instant::now();
        self.overlays = prepared
            .monitors
            .into_iter()
            .map(|item| {
                let texture = ctx.load_texture(
                    format!("overlay_monitor_{}", item.capture.monitor.id),
                    item.color_image,
                    TextureOptions::LINEAR,
                );
                MonitorOverlay::from_prepared(item.capture, texture)
            })
            .collect();
        let texture_upload_ms = t_upload.elapsed().as_millis();
        self.active = !self.overlays.is_empty();
        self.triggered_at = Some(prepared.triggered_at);
        self.overlay_frames = 0;

        info!(
            monitors = self.overlays.len(),
            capture_ms = prepared.capture_ms,
            color_image_ms = prepared.color_image_ms,
            texture_upload_ms,
            trigger_to_ready_ms = prepared.triggered_at.elapsed().as_millis(),
            "Overlay textures queued for immediate display"
        );
    }

    /// Starts a synthetic demo overlay session when no live monitor snapshot is available.
    pub fn open_synthetic_demo(&mut self, ctx: &Context) {
        let w = 960u32;
        let h = 540u32;
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let grid = if x % 40 == 0 || y % 40 == 0 { 48 } else { 0 };
                let r = (((x * 255) / w) as u8).saturating_add(grid);
                let g = (((y * 255) / h) as u8).saturating_add(grid);
                let b = 96u8.saturating_add(grid);
                rgba.extend_from_slice(&[r, g, b, 255]);
            }
        }
        let image = ImageRegion::from_rgba(w, h, rgba, Some(RectI32::new(80, 80, w, h)), 1.0)
            .expect("valid synthetic overlay buffer");
        let monitor = MonitorDescriptor {
            id: 0,
            name: "演示画布".to_owned(),
            bounds: RectI32::new(80, 80, w, h),
            scale_factor: 1.0,
            is_primary: true,
        };
        let mut ov = MonitorOverlay::from_capture(MonitorCapture { monitor, image });
        let _ = ov.ensure_texture(ctx);
        self.overlays = vec![ov];
        self.active = true;
        self.triggered_at = Some(Instant::now());
        self.overlay_frames = 0;
    }

    pub fn close(&mut self) {
        self.active = false;
        self.overlays.clear();
        self.triggered_at = None;
        self.overlay_frames = 0;
    }

    /// Renders all per-monitor opaque borderless frozen overlay viewports and returns any outcome.
    pub fn show(&mut self, ctx: &Context) -> OverlayOutcome {
        if !self.active {
            return OverlayOutcome::None;
        }

        let mut outcome = OverlayOutcome::None;

        for overlay in &mut self.overlays {
            if !matches!(outcome, OverlayOutcome::None) {
                break;
            }

            let viewport_id = ViewportId::from_hash_of(("snap_grid_overlay", overlay.monitor.id));
            let (logical_w, logical_h) = overlay.monitor.logical_size();
            let logical_origin = overlay.monitor.logical_origin();

            // Opaque borderless always-on-top window (no transparent layered DWM surface and no
            // exclusive fullscreen mode-switch) eliminates multi-flash artifacts on Windows DX12.
            let builder = ViewportBuilder::default()
                .with_title(format!("SnapGrid 截屏遮罩 — {}", overlay.monitor.name))
                .with_decorations(false)
                .with_transparent(false)
                .with_always_on_top()
                .with_resizable(false)
                .with_minimize_button(false)
                .with_maximize_button(false)
                .with_taskbar(false)
                .with_position([logical_origin.x, logical_origin.y])
                .with_inner_size([logical_w.max(320.0), logical_h.max(200.0)]);

            ctx.show_viewport_immediate(viewport_id, builder, |ui, _class| {
                let vp_ctx = ui.ctx().clone();
                if ui.input(|i| i.viewport().close_requested()) {
                    outcome = OverlayOutcome::Cancelled;
                    return;
                }

                // Esc first cancels active text input, then switches drawing tool back to Region,
                // and finally cancels the overlay.
                if ui.input(|i| i.key_pressed(Key::Escape)) {
                    if overlay.pending_text.is_some() {
                        overlay.pending_text = None;
                    } else if overlay.tool != OverlayTool::Region {
                        overlay.tool = OverlayTool::Region;
                        overlay.selected_annotation = None;
                    } else {
                        outcome = OverlayOutcome::Cancelled;
                        return;
                    }
                }

                // Keyboard Undo / Redo (Ctrl+Z, Ctrl+Shift+Z, Ctrl+Y) and Delete selected item.
                let editing_text = overlay.pending_text.is_some();
                if !editing_text {
                    let (ctrl, shift) = ui.input(|i| (i.modifiers.command, i.modifiers.shift));
                    if ctrl && shift && ui.input(|i| i.key_pressed(Key::Z)) {
                        overlay.annotations.redo();
                    } else if ctrl && ui.input(|i| i.key_pressed(Key::Y)) {
                        overlay.annotations.redo();
                    } else if ctrl && ui.input(|i| i.key_pressed(Key::Z)) {
                        overlay.annotations.undo();
                    }

                    if let Some(sel_id) = overlay.selected_annotation
                        && ui.input(|i| i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace))
                    {
                        overlay.annotations.execute(AnnotationCommand::Remove(sel_id));
                        overlay.selected_annotation = None;
                    }
                }

                let frame = Frame::NONE
                    .fill(Color32::from_rgb(15, 23, 42))
                    .inner_margin(Margin::ZERO);
                egui::CentralPanel::default().frame(frame).show(ui, |ui| {
                    let full_rect = ui.max_rect();
                    let tex_id = overlay.ensure_texture(&vp_ctx).id();

                    // Paint frozen desktop framebuffer texture 1:1 across the monitor viewport.
                    ui.painter().image(
                        tex_id,
                        full_rect,
                        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                        Color32::WHITE,
                    );

                    let response = ui.allocate_rect(full_rect, Sense::click_and_drag());
                    let pointer_pos = ui.input(|i| i.pointer.hover_pos());

                    // Keyboard nudging & confirm shortcuts when not editing inline text.
                    if !editing_text && let Some(sel) = overlay.selection {
                        if overlay.tool == OverlayTool::Region {
                            let step = if ui.input(|i| i.modifiers.shift) {
                                10.0
                            } else {
                                1.0
                            };
                            let mut delta = Vec2::ZERO;
                            if ui.input(|i| i.key_pressed(Key::ArrowLeft)) {
                                delta.x -= step;
                            }
                            if ui.input(|i| i.key_pressed(Key::ArrowRight)) {
                                delta.x += step;
                            }
                            if ui.input(|i| i.key_pressed(Key::ArrowUp)) {
                                delta.y -= step;
                            }
                            if ui.input(|i| i.key_pressed(Key::ArrowDown)) {
                                delta.y += step;
                            }
                            if delta != Vec2::ZERO {
                                overlay.selection = Some(clamp_moved_rect(sel, delta, full_rect));
                            }
                        }

                        if ui.input(|i| i.key_pressed(Key::Enter))
                            && let Some(baked) = overlay.crop_and_bake_selection(full_rect)
                        {
                            outcome = OverlayOutcome::Copy(baked);
                            return;
                        }
                        if ui.input(|i| i.key_pressed(Key::P))
                            && !overlay.tool.is_drawing()
                            && let Some(baked) = overlay.crop_and_bake_selection(full_rect)
                        {
                            outcome = OverlayOutcome::Pin(baked);
                            return;
                        }
                    }

                    // Pointer cursor styling.
                    update_overlay_cursor(ui, overlay, pointer_pos);

                    // Click handling for Text, StepNumber, Eraser, and Select tools.
                    if response.clicked()
                        && let Some(click_pos) = response.interact_pointer_pos()
                    {
                        if overlay.tool == OverlayTool::Text
                            && overlay.selection.is_some_and(|s| s.contains(click_pos))
                        {
                            overlay.commit_pending_text();
                            overlay.pending_text = Some(PendingTextInput {
                                origin: click_pos,
                                buffer: String::new(),
                                just_opened: true,
                            });
                        } else if overlay.tool == OverlayTool::StepNumber
                            && overlay.selection.is_some_and(|s| s.contains(click_pos))
                        {
                            let id = overlay.annotations.allocate_id();
                            let number = overlay.next_step_number();
                            overlay.annotations.execute(AnnotationCommand::Add(
                                AnnotationItem::new(
                                    id,
                                    AnnotationKind::StepNumber {
                                        center: Point2D::new(click_pos.x, click_pos.y),
                                        number,
                                        color: overlay.active_color,
                                        radius: overlay.step_radius,
                                    },
                                ),
                            ));
                        } else if overlay.tool == OverlayTool::Eraser {
                            overlay.erase_at(click_pos);
                        } else if overlay.tool == OverlayTool::Select {
                            let hit = overlay
                                .annotations
                                .items()
                                .iter()
                                .rev()
                                .find(|item| {
                                    item.kind.hit_test(Point2D::new(click_pos.x, click_pos.y), 6.0)
                                })
                                .map(|item| item.id);
                            overlay.selected_annotation = hit;
                        }
                    }

                    // Drag state machine (Region selection vs Vector drawing vs Annotation dragging).
                    handle_overlay_drag(&response, overlay, full_rect);

                    // Double-clicking inside selection in Region mode copies immediately.
                    if response.double_clicked()
                        && overlay.tool == OverlayTool::Region
                        && let Some(pos) = response.interact_pointer_pos()
                        && overlay.selection.is_some_and(|s| s.contains(pos))
                        && let Some(baked) = overlay.crop_and_bake_selection(full_rect)
                    {
                        outcome = OverlayOutcome::Copy(baked);
                        return;
                    }

                    // Paint darkened scrim outside selection & selection chrome.
                    let painter = ui.painter();
                    let scrim = Color32::from_rgba_unmultiplied(8, 12, 24, 135);
                    if let Some(sel) = overlay.selection {
                        paint_scrim_around(painter, full_rect, sel, scrim);

                        // Render live vector annotations clipped to the selection region.
                        let clipped = painter.with_clip_rect(sel);
                        let moving_offset = match overlay.drag_mode {
                            DragMode::MovingAnnotation {
                                id,
                                total_dx,
                                total_dy,
                                ..
                            } => Some((id, total_dx, total_dy)),
                            _ => None,
                        };
                        for item in overlay.annotations.items() {
                            let mut preview_kind = item.kind.clone();
                            if let Some((drag_id, dx, dy)) = moving_offset
                                && drag_id == item.id
                            {
                                preview_kind.translate(dx, dy);
                            }
                            paint_annotation_preview(&clipped, &preview_kind, &overlay.image, full_rect);
                            if overlay.selected_annotation == Some(item.id) {
                                let (x0, y0, x1, y1) = preview_kind.bounding_box();
                                let bbox = Rect::from_min_max(
                                    Pos2::new(x0 - 4.0, y0 - 4.0),
                                    Pos2::new(x1 + 4.0, y1 + 4.0),
                                );
                                clipped.rect_stroke(
                                    bbox,
                                    CornerRadius::same(2),
                                    Stroke::new(1.5, SELECTION_BLUE),
                                    StrokeKind::Outside,
                                );
                            }
                        }

                        // Render in-progress vector stroke/shape preview while dragging.
                        match &overlay.drag_mode {
                            DragMode::DrawingShape { anchor, current } => {
                                if let Some(kind) = overlay.build_shape_kind(*anchor, *current) {
                                    paint_annotation_preview(&clipped, &kind, &overlay.image, full_rect);
                                }
                            }
                            DragMode::DrawingFreehand { points } => {
                                let preview = AnnotationKind::Freehand {
                                    points: points.clone(),
                                    stroke: overlay.current_stroke(),
                                };
                                paint_annotation_preview(&clipped, &preview, &overlay.image, full_rect);
                            }
                            _ => {}
                        }

                        painter.rect_stroke(
                            sel,
                            CornerRadius::ZERO,
                            Stroke::new(2.0, SELECTION_BLUE),
                            StrokeKind::Outside,
                        );
                        if overlay.tool == OverlayTool::Region {
                            paint_resize_handles(painter, sel);
                        }

                        let phys = overlay.selection_to_physical(sel, full_rect);
                        paint_size_badge(painter, sel, full_rect, phys);
                    } else {
                        painter.rect_filled(full_rect, CornerRadius::ZERO, scrim);
                        let hint_text = format!(
                            "拖拽框选区域 · 双击直接复制 · Esc 退出  ({}×{}, {:.0}%)",
                            overlay.image.width,
                            overlay.image.height,
                            overlay.monitor.safe_scale_factor() * 100.0
                        );
                        let galley = painter.layout_no_wrap(
                            hint_text,
                            FontId::proportional(13.5),
                            Color32::from_rgb(245, 245, 247),
                        );
                        let pad = Vec2::new(18.0, 9.0);
                        let pill_size = galley.size() + pad * 2.0;
                        let pill_rect = Rect::from_center_size(
                            Pos2::new(full_rect.center().x, full_rect.min.y + 42.0),
                            pill_size,
                        );
                        painter.rect_filled(
                            pill_rect,
                            CornerRadius::same(18),
                            Color32::from_rgba_unmultiplied(28, 28, 30, 225),
                        );
                        painter.rect_stroke(
                            pill_rect,
                            CornerRadius::same(18),
                            Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 36)),
                            StrokeKind::Inside,
                        );
                        painter.galley(pill_rect.min + pad, galley, Color32::WHITE);
                    }

                    // Inline floating text input editor when placing a Text annotation.
                    show_pending_text_editor(ui, overlay, full_rect);

                    // Floating pixel magnifier & RGB/coordinate HUD while selecting/resizing.
                    let show_magnifier = matches!(
                        overlay.drag_mode,
                        DragMode::CreatingSelection { .. } | DragMode::ResizingSelection { .. }
                    ) || overlay.selection.is_none();
                    if show_magnifier && let Some(pos) = pointer_pos {
                        paint_magnifier_hud(ui.painter(), overlay, full_rect, pos);
                    }

                    // Floating light-card icon toolbar + dynamic secondary style sub-bar.
                    if matches!(overlay.drag_mode, DragMode::None)
                        && let Some(sel) = overlay.selection
                        && sel.width() >= 4.0
                        && sel.height() >= 4.0
                    {
                        let toolbar_outcome = show_selection_toolbar(ui, overlay, sel, full_rect);
                        if !matches!(toolbar_outcome, OverlayOutcome::None) {
                            outcome = toolbar_outcome;
                        }
                    } else {
                        overlay.last_toolbar_rect = None;
                        overlay.last_subbar_rect = None;
                    }
                });
            });
        }

        self.overlay_frames = self.overlay_frames.saturating_add(1);
        if self.overlay_frames == 1
            && let Some(triggered_at) = self.triggered_at
        {
            info!(
                trigger_to_overlay_frame1_ms = triggered_at.elapsed().as_millis(),
                "Overlay viewport first frame rendered"
            );
        }

        if !matches!(outcome, OverlayOutcome::None) {
            self.close();
        }
        outcome
    }
}

fn update_overlay_cursor(ui: &egui::Ui, overlay: &MonitorOverlay, pointer_pos: Option<Pos2>) {
    if overlay.pointer_on_toolbar(pointer_pos) {
        return;
    }
    match overlay.tool {
        OverlayTool::Region => {
            let hovered_handle = pointer_pos
                .and_then(|pos| overlay.selection.and_then(|sel| hit_test_handle(sel, pos)));
            if let Some(handle) = hovered_handle {
                ui.ctx().set_cursor_icon(handle.cursor_icon());
            } else if let (Some(sel), Some(pos)) = (overlay.selection, pointer_pos) {
                if sel.contains(pos) {
                    ui.ctx().set_cursor_icon(CursorIcon::Grab);
                } else {
                    ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
                }
            } else {
                ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
            }
        }
        OverlayTool::Select => ui.ctx().set_cursor_icon(CursorIcon::Default),
        OverlayTool::Eraser => ui.ctx().set_cursor_icon(CursorIcon::Crosshair),
        OverlayTool::Text => ui.ctx().set_cursor_icon(CursorIcon::Text),
        OverlayTool::StepNumber => {
            if let (Some(sel), Some(pos)) = (overlay.selection, pointer_pos)
                && sel.contains(pos)
            {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            } else {
                ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
            }
        }
        _ => ui.ctx().set_cursor_icon(CursorIcon::Crosshair),
    }
}

fn handle_overlay_drag(
    response: &egui::Response,
    overlay: &mut MonitorOverlay,
    full_rect: Rect,
) {
    if response.drag_started()
        && let Some(origin) = response.interact_pointer_pos()
    {
        overlay.commit_pending_text();
        match overlay.tool {
            OverlayTool::Region => {
                if let Some(sel) = overlay.selection {
                    if let Some(handle) = hit_test_handle(sel, origin) {
                        overlay.drag_mode = DragMode::ResizingSelection { handle };
                    } else if sel.contains(origin) {
                        overlay.drag_mode = DragMode::MovingSelection { last_pos: origin };
                    } else {
                        overlay.toolbar_user_offset = Vec2::ZERO;
                        overlay.drag_mode = DragMode::CreatingSelection { anchor: origin };
                        overlay.selection = Some(Rect::from_two_pos(origin, origin));
                    }
                } else {
                    overlay.toolbar_user_offset = Vec2::ZERO;
                    overlay.drag_mode = DragMode::CreatingSelection { anchor: origin };
                    overlay.selection = Some(Rect::from_two_pos(origin, origin));
                }
            }
            OverlayTool::Select => {
                let hit = overlay
                    .annotations
                    .items()
                    .iter()
                    .rev()
                    .find(|item| item.kind.hit_test(Point2D::new(origin.x, origin.y), 6.0))
                    .map(|item| item.id);
                overlay.selected_annotation = hit;
                if let Some(id) = hit {
                    overlay.drag_mode = DragMode::MovingAnnotation {
                        id,
                        last_pos: origin,
                        total_dx: 0.0,
                        total_dy: 0.0,
                    };
                }
            }
            OverlayTool::Eraser => {
                overlay.erase_at(origin);
            }
            OverlayTool::Freehand => {
                if overlay.selection.is_some_and(|s| s.contains(origin)) {
                    overlay.drag_mode = DragMode::DrawingFreehand {
                        points: vec![Point2D::new(origin.x, origin.y)],
                    };
                }
            }
            OverlayTool::Rectangle
            | OverlayTool::Ellipse
            | OverlayTool::Arrow
            | OverlayTool::Mosaic => {
                if overlay.selection.is_some_and(|s| s.contains(origin)) {
                    overlay.drag_mode = DragMode::DrawingShape {
                        anchor: origin,
                        current: origin,
                    };
                }
            }
            OverlayTool::Text | OverlayTool::StepNumber => {}
        }
    }

    if response.dragged()
        && let Some(current) = response.interact_pointer_pos()
    {
        let clamped = clamp_pos(current, full_rect);
        if overlay.tool == OverlayTool::Eraser && matches!(overlay.drag_mode, DragMode::None) {
            overlay.erase_at(clamped);
            return;
        }
        match &mut overlay.drag_mode {
            DragMode::CreatingSelection { anchor } => {
                overlay.selection =
                    Some(Rect::from_two_pos(clamp_pos(*anchor, full_rect), clamped));
            }
            DragMode::MovingSelection { last_pos } => {
                if let Some(sel) = overlay.selection {
                    let delta = clamped - *last_pos;
                    overlay.selection = Some(clamp_moved_rect(sel, delta, full_rect));
                }
                *last_pos = clamped;
            }
            DragMode::ResizingSelection { handle } => {
                let handle = *handle;
                if let Some(sel) = overlay.selection {
                    overlay.selection = Some(apply_resize_handle(sel, handle, clamped, full_rect));
                }
            }
            DragMode::DrawingShape { current: cur, .. } => {
                let target = overlay
                    .selection
                    .map(|sel| clamp_pos(clamped, sel))
                    .unwrap_or(clamped);
                *cur = target;
            }
            DragMode::DrawingFreehand { points } => {
                let target = overlay
                    .selection
                    .map(|sel| clamp_pos(clamped, sel))
                    .unwrap_or(clamped);
                let next = Point2D::new(target.x, target.y);
                let push = points
                    .last()
                    .is_none_or(|p| ((p.x - next.x).hypot(p.y - next.y)) >= 2.0);
                if push {
                    points.push(next);
                }
            }
            DragMode::MovingAnnotation {
                id,
                last_pos,
                total_dx,
                total_dy,
            } => {
                let delta = clamped - *last_pos;
                *last_pos = clamped;
                *total_dx += delta.x;
                *total_dy += delta.y;
                // Live preview move is committed as a single reversible Move command on drag_stopped.
                // To show live feedback without flooding undo history, we update the item visually
                // by pushing a temporary undoable step only at stop; here we translate via Replace on stop.
                let _ = id;
            }
            DragMode::None => {}
        }
    }

    if response.drag_stopped() {
        let finished = std::mem::replace(&mut overlay.drag_mode, DragMode::None);
        match finished {
            DragMode::CreatingSelection { .. } | DragMode::ResizingSelection { .. } => {
                if let Some(sel) = overlay.selection
                    && (sel.width() < 2.0 || sel.height() < 2.0)
                {
                    overlay.selection = None;
                }
            }
            DragMode::DrawingShape { anchor, current } => {
                if let Some(kind) = overlay.build_shape_kind(anchor, current) {
                    let id = overlay.annotations.allocate_id();
                    overlay
                        .annotations
                        .execute(AnnotationCommand::Add(AnnotationItem::new(id, kind)));
                }
            }
            DragMode::DrawingFreehand { points } => {
                if points.len() >= 2 {
                    let id = overlay.annotations.allocate_id();
                    let stroke = overlay.current_stroke();
                    overlay.annotations.execute(AnnotationCommand::Add(
                        AnnotationItem::new(id, AnnotationKind::Freehand { points, stroke }),
                    ));
                }
            }
            DragMode::MovingAnnotation {
                id,
                total_dx,
                total_dy,
                ..
            } => {
                if total_dx.abs() >= 1.0 || total_dy.abs() >= 1.0 {
                    overlay.annotations.execute(AnnotationCommand::Move {
                        id,
                        dx: total_dx,
                        dy: total_dy,
                    });
                }
            }
            DragMode::MovingSelection { .. } | DragMode::None => {}
        }
    }
}

fn show_pending_text_editor(ui: &mut egui::Ui, overlay: &mut MonitorOverlay, full_rect: Rect) {
    let Some(raw_origin) = overlay.pending_text.as_ref().map(|p| p.origin) else {
        return;
    };
    let origin = Pos2::new(
        raw_origin.x.clamp(
            full_rect.min.x + 6.0,
            (full_rect.max.x - 280.0).max(full_rect.min.x + 6.0),
        ),
        raw_origin.y.clamp(
            full_rect.min.y + 6.0,
            (full_rect.max.y - 44.0).max(full_rect.min.y + 6.0),
        ),
    );

    let mut commit = false;
    let mut cancel = false;

    egui::Area::new(egui::Id::unique(("overlay_text_input", overlay.monitor.id)))
        .fixed_pos(origin)
        .order(egui::Order::Foreground)
        .show(ui.ctx(), |ui| {
            apply_light_card_visuals(ui);
            light_card_frame(Margin::same(6)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    if let Some(pending) = overlay.pending_text.as_mut() {
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut pending.buffer)
                                .hint_text("输入标注文字...")
                                .desired_width(190.0),
                        );
                        if pending.just_opened {
                            resp.request_focus();
                            pending.just_opened = false;
                        }
                        if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                            commit = true;
                        }
                    }
                    if ui.small_button("确定").clicked() {
                        commit = true;
                    }
                    if ui.small_button("取消").clicked() {
                        cancel = true;
                    }
                });
            });
        });

    if commit {
        overlay.commit_pending_text();
    } else if cancel {
        overlay.pending_text = None;
    }
}

fn to_egui_color(c: ColorRgba) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r, c.g, c.b, c.a)
}

fn paint_annotation_preview(
    painter: &egui::Painter,
    kind: &AnnotationKind,
    image: &ImageRegion,
    full_rect: Rect,
) {
    match kind {
        AnnotationKind::Rectangle { bounds, stroke } => {
            let rect = Rect::from_min_size(
                Pos2::new(bounds.x as f32, bounds.y as f32),
                Vec2::new(bounds.width as f32, bounds.height as f32),
            );
            painter.rect_stroke(
                rect,
                CornerRadius::ZERO,
                Stroke::new(stroke.width, to_egui_color(stroke.color)),
                StrokeKind::Middle,
            );
        }
        AnnotationKind::Ellipse { bounds, stroke } => {
            let cx = bounds.x as f32 + bounds.width as f32 * 0.5;
            let cy = bounds.y as f32 + bounds.height as f32 * 0.5;
            let rx = (bounds.width as f32 * 0.5).max(1.0);
            let ry = (bounds.height as f32 * 0.5).max(1.0);
            let segments = 48;
            let pts: Vec<Pos2> = (0..=segments)
                .map(|i| {
                    let theta = (i as f32 / segments as f32) * std::f32::consts::TAU;
                    Pos2::new(cx + rx * theta.cos(), cy + ry * theta.sin())
                })
                .collect();
            painter.add(egui::Shape::line(
                pts,
                Stroke::new(stroke.width, to_egui_color(stroke.color)),
            ));
        }
        AnnotationKind::Arrow {
            start,
            end,
            stroke,
            head_length,
        } => {
            let s = Pos2::new(start.x, start.y);
            let e = Pos2::new(end.x, end.y);
            let egui_stroke = Stroke::new(stroke.width, to_egui_color(stroke.color));
            painter.line_segment([s, e], egui_stroke);

            let angle = (end.y - start.y).atan2(end.x - start.x);
            let wing = 0.45_f32;
            let len = head_length.max(8.0);
            let left = Pos2::new(
                end.x - len * (angle - wing).cos(),
                end.y - len * (angle - wing).sin(),
            );
            let right = Pos2::new(
                end.x - len * (angle + wing).cos(),
                end.y - len * (angle + wing).sin(),
            );
            painter.line_segment([left, e], egui_stroke);
            painter.line_segment([right, e], egui_stroke);
        }
        AnnotationKind::Freehand { points, stroke } => {
            if points.len() >= 2 {
                let pts: Vec<Pos2> = points.iter().map(|p| Pos2::new(p.x, p.y)).collect();
                painter.add(egui::Shape::line(
                    pts,
                    Stroke::new(stroke.width, to_egui_color(stroke.color)),
                ));
            }
        }
        AnnotationKind::Mosaic { bounds, block_size } => {
            let rect = Rect::from_min_size(
                Pos2::new(bounds.x as f32, bounds.y as f32),
                Vec2::new(bounds.width as f32, bounds.height as f32),
            );
            let step = (*block_size as f32).max(10.0);
            let cols = ((rect.width() / step).ceil() as usize).max(1);
            let rows = ((rect.height() / step).ceil() as usize).max(1);

            let vw = full_rect.width().max(1.0);
            let vh = full_rect.height().max(1.0);
            let scale_x = image.width as f32 / vw;
            let scale_y = image.height as f32 / vh;

            // Sample 5 points inside each tile from the frozen screenshot (fast & accurate),
            // then run 3×3 neighborhood diffusion + deterministic tone mix so preview matches
            // the 100% opaque privacy export with zero letters bleeding through.
            let mut raw_grid = vec![[128u8; 3]; rows * cols];
            for gy in 0..rows {
                let cy0 = rect.min.y + gy as f32 * step;
                let cy1 = (cy0 + step).min(rect.max.y);
                for gx in 0..cols {
                    let cx0 = rect.min.x + gx as f32 * step;
                    let cx1 = (cx0 + step).min(rect.max.x);
                    let mut sr = 0u32;
                    let mut sg = 0u32;
                    let mut sb = 0u32;
                    let mut cnt = 0u32;

                    for &(fx, fy) in &[
                        (0.25f32, 0.25f32),
                        (0.75, 0.25),
                        (0.5, 0.5),
                        (0.25, 0.75),
                        (0.75, 0.75),
                    ] {
                        let lx = cx0 + (cx1 - cx0) * fx;
                        let ly = cy0 + (cy1 - cy0) * fy;
                        let px = ((lx - full_rect.min.x) * scale_x)
                            .round()
                            .clamp(0.0, image.width.saturating_sub(1) as f32)
                            as u32;
                        let py = ((ly - full_rect.min.y) * scale_y)
                            .round()
                            .clamp(0.0, image.height.saturating_sub(1) as f32)
                            as u32;
                        if let Some(c) = image.sample_rgba(px, py) {
                            sr += c.r as u32;
                            sg += c.g as u32;
                            sb += c.b as u32;
                            cnt += 1;
                        }
                    }
                    if cnt > 0 {
                        raw_grid[gy * cols + gx] = [
                            (sr / cnt) as u8,
                            (sg / cnt) as u8,
                            (sb / cnt) as u8,
                        ];
                    }
                }
            }

            for gy in 0..rows {
                let y = rect.min.y + gy as f32 * step;
                let y1 = (y + step).min(rect.max.y);
                for gx in 0..cols {
                    let x = rect.min.x + gx as f32 * step;
                    let x1 = (x + step).min(rect.max.x);

                    let mut acc_r = 0u32;
                    let mut acc_g = 0u32;
                    let mut acc_b = 0u32;
                    let mut w_sum = 0u32;
                    for dy in -1i32..=1 {
                        let ny = (gy as i32 + dy).clamp(0, rows as i32 - 1) as usize;
                        for dx in -1i32..=1 {
                            let nx = (gx as i32 + dx).clamp(0, cols as i32 - 1) as usize;
                            let w = if dx == 0 && dy == 0 {
                                2u32
                            } else if dx == 0 || dy == 0 {
                                2u32
                            } else {
                                1u32
                            };
                            let c = raw_grid[ny * cols + nx];
                            acc_r += c[0] as u32 * w;
                            acc_g += c[1] as u32 * w;
                            acc_b += c[2] as u32 * w;
                            w_sum += w;
                        }
                    }
                    let hash = ((gx as u32).wrapping_mul(374_761_393)
                        ^ (gy as u32).wrapping_mul(668_265_263))
                        .wrapping_mul(1_274_126_177);
                    let jitter = ((hash >> 24) as i32 % 17) - 8;
                    let r = ((acc_r / w_sum) as i32 + jitter).clamp(0, 255) as u8;
                    let g = ((acc_g / w_sum) as i32 + jitter).clamp(0, 255) as u8;
                    let b = ((acc_b / w_sum) as i32 + jitter).clamp(0, 255) as u8;

                    let cell = Rect::from_min_max(Pos2::new(x, y), Pos2::new(x1, y1));
                    painter.rect_filled(cell, CornerRadius::ZERO, Color32::from_rgb(r, g, b));
                }
            }
        }
        AnnotationKind::Text {
            origin,
            content,
            color,
            font_size,
        } => {
            painter.text(
                Pos2::new(origin.x, origin.y),
                Align2::LEFT_TOP,
                content,
                FontId::proportional((*font_size).max(8.0)),
                to_egui_color(*color),
            );
        }
        AnnotationKind::StepNumber {
            center,
            number,
            color,
            radius,
        } => {
            let r = (*radius).max(8.0);
            let c = Pos2::new(center.x, center.y);
            painter.circle_filled(c, r, to_egui_color(*color));
            let label = number.to_string();
            let font_size = if label.len() >= 2 {
                r * 1.15
            } else {
                r * 1.35
            };
            painter.text(
                c,
                Align2::CENTER_CENTER,
                label,
                FontId::proportional(font_size),
                to_egui_color(contrasting_label_color(*color)),
            );
        }
    }
}

fn hit_test_handle(rect: Rect, pos: Pos2) -> Option<ResizeHandle> {
    const RADIUS: f32 = 9.0;
    for handle in ResizeHandle::ALL {
        if handle.position_on(rect).distance(pos) <= RADIUS {
            return Some(handle);
        }
    }
    None
}

fn clamp_pos(pos: Pos2, bounds: Rect) -> Pos2 {
    Pos2::new(
        pos.x.clamp(bounds.min.x, bounds.max.x),
        pos.y.clamp(bounds.min.y, bounds.max.y),
    )
}

fn clamp_moved_rect(rect: Rect, delta: Vec2, bounds: Rect) -> Rect {
    let w = rect.width();
    let h = rect.height();
    let min_x = (rect.min.x + delta.x).clamp(bounds.min.x, (bounds.max.x - w).max(bounds.min.x));
    let min_y = (rect.min.y + delta.y).clamp(bounds.min.y, (bounds.max.y - h).max(bounds.min.y));
    Rect::from_min_size(Pos2::new(min_x, min_y), Vec2::new(w, h))
}

fn apply_resize_handle(rect: Rect, handle: ResizeHandle, pos: Pos2, bounds: Rect) -> Rect {
    let p = clamp_pos(pos, bounds);
    let mut min_x = rect.min.x;
    let mut min_y = rect.min.y;
    let mut max_x = rect.max.x;
    let mut max_y = rect.max.y;

    match handle {
        ResizeHandle::NorthWest => {
            min_x = p.x;
            min_y = p.y;
        }
        ResizeHandle::North => {
            min_y = p.y;
        }
        ResizeHandle::NorthEast => {
            max_x = p.x;
            min_y = p.y;
        }
        ResizeHandle::East => {
            max_x = p.x;
        }
        ResizeHandle::SouthEast => {
            max_x = p.x;
            max_y = p.y;
        }
        ResizeHandle::South => {
            max_y = p.y;
        }
        ResizeHandle::SouthWest => {
            min_x = p.x;
            max_y = p.y;
        }
        ResizeHandle::West => {
            min_x = p.x;
        }
    }

    Rect::from_two_pos(Pos2::new(min_x, min_y), Pos2::new(max_x, max_y))
}

fn paint_scrim_around(painter: &egui::Painter, full: Rect, hole: Rect, color: Color32) {
    if hole.min.y > full.min.y {
        painter.rect_filled(
            Rect::from_min_max(full.min, Pos2::new(full.max.x, hole.min.y)),
            CornerRadius::ZERO,
            color,
        );
    }
    if hole.max.y < full.max.y {
        painter.rect_filled(
            Rect::from_min_max(Pos2::new(full.min.x, hole.max.y), full.max),
            CornerRadius::ZERO,
            color,
        );
    }
    if hole.min.x > full.min.x {
        painter.rect_filled(
            Rect::from_min_max(
                Pos2::new(full.min.x, hole.min.y),
                Pos2::new(hole.min.x, hole.max.y),
            ),
            CornerRadius::ZERO,
            color,
        );
    }
    if hole.max.x < full.max.x {
        painter.rect_filled(
            Rect::from_min_max(
                Pos2::new(hole.max.x, hole.min.y),
                Pos2::new(full.max.x, hole.max.y),
            ),
            CornerRadius::ZERO,
            color,
        );
    }
}

fn paint_resize_handles(painter: &egui::Painter, rect: Rect) {
    const RADIUS: f32 = 4.5;
    for handle in ResizeHandle::ALL {
        let center = handle.position_on(rect);
        painter.circle_filled(center, RADIUS, SELECTION_BLUE);
        painter.circle_stroke(center, RADIUS, Stroke::new(1.5, Color32::WHITE));
    }
}

fn paint_size_badge(painter: &egui::Painter, sel: Rect, full: Rect, phys: RectU32) {
    let text = format!(
        "{},{}  {} × {} px",
        phys.x, phys.y, phys.width, phys.height
    );
    let font = FontId::monospace(12.0);
    let galley = painter.layout_no_wrap(text, font, Color32::WHITE);
    let pad = Vec2::new(9.0, 4.0);
    let badge_size = galley.size() + pad * 2.0;

    let mut pos = Pos2::new(sel.min.x, sel.min.y - badge_size.y - 6.0);
    if pos.y < full.min.y + 4.0 {
        pos.y = sel.min.y + 6.0;
    }
    pos.x = pos
        .x
        .clamp(full.min.x + 4.0, (full.max.x - badge_size.x - 4.0).max(full.min.x));

    let badge_rect = Rect::from_min_size(pos, badge_size);
    painter.rect_filled(
        badge_rect,
        CornerRadius::same(6),
        Color32::from_rgba_unmultiplied(15, 23, 42, 220),
    );
    painter.galley(badge_rect.min + pad, galley, Color32::WHITE);
}

fn paint_magnifier_hud(
    painter: &egui::Painter,
    overlay: &MonitorOverlay,
    full_rect: Rect,
    cursor_pos: Pos2,
) {
    const GRID_RADIUS: i32 = 5;
    const GRID_CELLS: i32 = GRID_RADIUS * 2 + 1;
    const CELL_PX: f32 = 10.0;
    const LOUPE_SIDE: f32 = GRID_CELLS as f32 * CELL_PX;
    const INFO_H: f32 = 44.0;
    const MARGIN: f32 = 18.0;

    let vw = full_rect.width().max(1.0);
    let vh = full_rect.height().max(1.0);
    let px_x = (((cursor_pos.x - full_rect.min.x) / vw) * overlay.image.width as f32)
        .floor()
        .clamp(0.0, overlay.image.width.saturating_sub(1) as f32) as i32;
    let px_y = (((cursor_pos.y - full_rect.min.y) / vh) * overlay.image.height as f32)
        .floor()
        .clamp(0.0, overlay.image.height.saturating_sub(1) as f32) as i32;

    let total_size = Vec2::new(LOUPE_SIDE + 2.0, LOUPE_SIDE + INFO_H + 2.0);
    let mut top_left = Pos2::new(cursor_pos.x + MARGIN, cursor_pos.y + MARGIN);
    if top_left.x + total_size.x > full_rect.max.x - 6.0 {
        top_left.x = cursor_pos.x - MARGIN - total_size.x;
    }
    if top_left.y + total_size.y > full_rect.max.y - 6.0 {
        top_left.y = cursor_pos.y - MARGIN - total_size.y;
    }
    top_left.x = top_left.x.max(full_rect.min.x + 4.0);
    top_left.y = top_left.y.max(full_rect.min.y + 4.0);

    let outer = Rect::from_min_size(top_left, total_size);
    painter.rect_filled(
        outer,
        CornerRadius::same(6),
        Color32::from_rgba_unmultiplied(15, 23, 42, 240),
    );
    painter.rect_stroke(
        outer,
        CornerRadius::same(6),
        Stroke::new(1.0, Color32::from_rgb(71, 85, 105)),
        StrokeKind::Inside,
    );

    let grid_origin = Pos2::new(outer.min.x + 1.0, outer.min.y + 1.0);
    for dy in -GRID_RADIUS..=GRID_RADIUS {
        for dx in -GRID_RADIUS..=GRID_RADIUS {
            let sx = px_x + dx;
            let sy = px_y + dy;
            let color = if sx >= 0 && sy >= 0 {
                overlay
                    .image
                    .sample_rgba(sx as u32, sy as u32)
                    .map(|c| Color32::from_rgb(c.r, c.g, c.b))
                    .unwrap_or(Color32::from_rgb(15, 23, 42))
            } else {
                Color32::from_rgb(15, 23, 42)
            };

            let cell_min = Pos2::new(
                grid_origin.x + (dx + GRID_RADIUS) as f32 * CELL_PX,
                grid_origin.y + (dy + GRID_RADIUS) as f32 * CELL_PX,
            );
            let cell_rect = Rect::from_min_size(cell_min, Vec2::splat(CELL_PX));
            painter.rect_filled(cell_rect, CornerRadius::ZERO, color);
        }
    }

    let center_cell = Rect::from_min_size(
        Pos2::new(
            grid_origin.x + GRID_RADIUS as f32 * CELL_PX,
            grid_origin.y + GRID_RADIUS as f32 * CELL_PX,
        ),
        Vec2::splat(CELL_PX),
    );
    painter.rect_stroke(
        center_cell,
        CornerRadius::ZERO,
        Stroke::new(1.5, Color32::from_rgb(56, 189, 248)),
        StrokeKind::Inside,
    );

    let sample = overlay
        .image
        .sample_rgba(px_x as u32, px_y as u32)
        .unwrap_or(ColorRgba::BLACK);

    let info_top = grid_origin.y + LOUPE_SIDE + 5.0;
    let swatch =
        Rect::from_min_size(Pos2::new(outer.min.x + 8.0, info_top + 2.0), Vec2::splat(12.0));
    painter.rect_filled(
        swatch,
        CornerRadius::same(2),
        Color32::from_rgb(sample.r, sample.g, sample.b),
    );
    painter.rect_stroke(
        swatch,
        CornerRadius::same(2),
        Stroke::new(1.0, Color32::WHITE),
        StrokeKind::Inside,
    );

    painter.text(
        Pos2::new(outer.min.x + 26.0, info_top + 1.0),
        Align2::LEFT_TOP,
        format!("#{:02X}{:02X}{:02X}", sample.r, sample.g, sample.b),
        FontId::monospace(11.0),
        Color32::WHITE,
    );
    painter.text(
        Pos2::new(outer.min.x + 8.0, info_top + 18.0),
        Align2::LEFT_TOP,
        format!("({}, {})", px_x, px_y),
        FontId::monospace(11.0),
        Color32::from_rgb(148, 163, 184),
    );
}

fn compute_toolbar_anchor(
    sel: Rect,
    full_rect: Rect,
    toolbar_size: Vec2,
    subbar_height: f32,
    user_offset: Vec2,
) -> (Pos2, bool) {
    let needed_below = toolbar_size.y
        + if subbar_height > 0.0 {
            subbar_height + 6.0
        } else {
            0.0
        };
    let mut base_y = sel.max.y + 8.0;
    let mut subbar_below;

    if base_y + needed_below <= full_rect.max.y - 6.0 {
        subbar_below = true;
    } else if sel.min.y - 8.0 - needed_below >= full_rect.min.y + 6.0 {
        base_y = sel.min.y - toolbar_size.y - 8.0;
        subbar_below = false;
    } else if sel.min.y - 8.0 - toolbar_size.y >= full_rect.min.y + 6.0 {
        base_y = sel.min.y - toolbar_size.y - 8.0;
        subbar_below = true;
    } else {
        base_y = (full_rect.max.y - toolbar_size.y - 12.0).max(full_rect.min.y + 6.0);
        subbar_below = false;
    }

    let base_x = sel.max.x - toolbar_size.x;
    let max_x = (full_rect.max.x - toolbar_size.x - 6.0).max(full_rect.min.x + 6.0);
    let max_y = (full_rect.max.y - toolbar_size.y - 6.0).max(full_rect.min.y + 6.0);

    let x = (base_x + user_offset.x).clamp(full_rect.min.x + 6.0, max_x);
    let y = (base_y + user_offset.y).clamp(full_rect.min.y + 6.0, max_y);

    if subbar_below
        && subbar_height > 0.0
        && y + toolbar_size.y + 6.0 + subbar_height > full_rect.max.y - 4.0
    {
        subbar_below = false;
    }

    (Pos2::new(x, y), subbar_below)
}

fn toggle_overlay_tool(overlay: &mut MonitorOverlay, target: OverlayTool) {
    overlay.commit_pending_text();
    overlay.tool = if overlay.tool == target {
        OverlayTool::Region
    } else {
        target
    };
    if overlay.tool != OverlayTool::Select {
        overlay.selected_annotation = None;
    }
}

fn show_selection_toolbar(
    ui: &mut egui::Ui,
    overlay: &mut MonitorOverlay,
    sel: Rect,
    full_rect: Rect,
) -> OverlayOutcome {
    let mut outcome = OverlayOutcome::None;
    let est_toolbar_size = overlay
        .last_toolbar_rect
        .map(|r| r.size())
        .unwrap_or(Vec2::new(570.0, 40.0));
    let est_subbar_h = if overlay.tool.has_style_bar() {
        overlay.last_subbar_rect.map(|r| r.height()).unwrap_or(38.0)
    } else {
        0.0
    };

    let (pos, mut subbar_below) = compute_toolbar_anchor(
        sel,
        full_rect,
        est_toolbar_size,
        est_subbar_h,
        overlay.toolbar_user_offset,
    );

    let area_resp = egui::Area::new(egui::Id::unique(("overlay_toolbar", overlay.monitor.id)))
        .fixed_pos(pos)
        .order(egui::Order::Foreground)
        .show(ui.ctx(), |ui| {
            apply_light_card_visuals(ui);
            light_card_frame(Margin::symmetric(8, 5)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;

                    // 1. Drag handle grip.
                    let grip = toolbar_drag_grip(ui);
                    if grip.dragged() {
                        overlay.toolbar_user_offset += grip.drag_delta();
                    }

                    // 2. Shape tool (Rectangle / Ellipse toggle).
                    let shape_active =
                        matches!(overlay.tool, OverlayTool::Rectangle | OverlayTool::Ellipse);
                    let shape_icon = if overlay.last_shape_tool == OverlayTool::Ellipse {
                        IconKind::Ellipse
                    } else {
                        IconKind::Rectangle
                    };
                    if toolbar_icon_button(
                        ui,
                        shape_icon,
                        shape_active,
                        true,
                        true,
                        ButtonTone::Normal,
                        "矩形 / 椭圆（再次点击返回调整选区）",
                    )
                    .clicked()
                    {
                        overlay.commit_pending_text();
                        overlay.tool = if shape_active {
                            OverlayTool::Region
                        } else {
                            overlay.last_shape_tool
                        };
                        overlay.selected_annotation = None;
                    }

                    // 3. Brush (Freehand).
                    if toolbar_icon_button(
                        ui,
                        IconKind::Brush,
                        overlay.tool == OverlayTool::Freehand,
                        true,
                        true,
                        ButtonTone::Normal,
                        "画笔",
                    )
                    .clicked()
                    {
                        toggle_overlay_tool(overlay, OverlayTool::Freehand);
                    }

                    // 4. Arrow.
                    if toolbar_icon_button(
                        ui,
                        IconKind::Arrow,
                        overlay.tool == OverlayTool::Arrow,
                        true,
                        true,
                        ButtonTone::Normal,
                        "箭头",
                    )
                    .clicked()
                    {
                        toggle_overlay_tool(overlay, OverlayTool::Arrow);
                    }

                    // 5. Text annotation.
                    if toolbar_icon_button(
                        ui,
                        IconKind::Text,
                        overlay.tool == OverlayTool::Text,
                        true,
                        true,
                        ButtonTone::Normal,
                        "文字标注",
                    )
                    .clicked()
                    {
                        toggle_overlay_tool(overlay, OverlayTool::Text);
                    }

                    // 6. Step number badge.
                    if toolbar_icon_button(
                        ui,
                        IconKind::StepNumber,
                        overlay.tool == OverlayTool::StepNumber,
                        true,
                        false,
                        ButtonTone::Normal,
                        "序号标注（点击依次生成 1, 2, 3…）",
                    )
                    .clicked()
                    {
                        toggle_overlay_tool(overlay, OverlayTool::StepNumber);
                    }

                    // 7. Mosaic.
                    if toolbar_icon_button(
                        ui,
                        IconKind::Mosaic,
                        overlay.tool == OverlayTool::Mosaic,
                        true,
                        true,
                        ButtonTone::Normal,
                        "马赛克",
                    )
                    .clicked()
                    {
                        toggle_overlay_tool(overlay, OverlayTool::Mosaic);
                    }

                    // 8. Eraser / Move / Clear.
                    let eraser_group_active =
                        matches!(overlay.tool, OverlayTool::Eraser | OverlayTool::Select);
                    if toolbar_icon_button(
                        ui,
                        IconKind::Eraser,
                        eraser_group_active,
                        true,
                        true,
                        ButtonTone::Normal,
                        "橡皮擦 / 移动标注 / 清空",
                    )
                    .clicked()
                    {
                        overlay.commit_pending_text();
                        overlay.tool = if eraser_group_active {
                            OverlayTool::Region
                        } else {
                            OverlayTool::Eraser
                        };
                        if overlay.tool != OverlayTool::Select {
                            overlay.selected_annotation = None;
                        }
                    }

                    toolbar_divider(ui);

                    // 9-10. Undo / Redo.
                    if toolbar_icon_button(
                        ui,
                        IconKind::Undo,
                        false,
                        overlay.annotations.can_undo(),
                        false,
                        ButtonTone::Normal,
                        "撤销 (Ctrl+Z)",
                    )
                    .clicked()
                    {
                        overlay.annotations.undo();
                    }
                    if toolbar_icon_button(
                        ui,
                        IconKind::Redo,
                        false,
                        overlay.annotations.can_redo(),
                        false,
                        ButtonTone::Normal,
                        "重做 (Ctrl+Shift+Z)",
                    )
                    .clicked()
                    {
                        overlay.annotations.redo();
                    }

                    toolbar_divider(ui);

                    // 11-13. OCR (Text / Table / Formula).
                    if toolbar_icon_button(
                        ui,
                        IconKind::OcrText,
                        false,
                        true,
                        false,
                        ButtonTone::Normal,
                        "文字识别 (OCR)",
                    )
                    .clicked()
                    {
                        overlay.commit_pending_text();
                        if let Some(baked) = overlay.crop_and_bake_selection(full_rect) {
                            outcome = OverlayOutcome::RunOcr {
                                image: baked,
                                mode: OcrMode::Text,
                            };
                        }
                    }
                    if toolbar_icon_button(
                        ui,
                        IconKind::OcrTable,
                        false,
                        true,
                        false,
                        ButtonTone::Normal,
                        "表格识别（转 Excel / Markdown）",
                    )
                    .clicked()
                    {
                        overlay.commit_pending_text();
                        if let Some(baked) = overlay.crop_and_bake_selection(full_rect) {
                            outcome = OverlayOutcome::RunOcr {
                                image: baked,
                                mode: OcrMode::Table,
                            };
                        }
                    }
                    if toolbar_icon_button(
                        ui,
                        IconKind::OcrFormula,
                        false,
                        true,
                        false,
                        ButtonTone::Normal,
                        "公式识别（转 LaTeX / MathML）",
                    )
                    .clicked()
                    {
                        overlay.commit_pending_text();
                        if let Some(baked) = overlay.crop_and_bake_selection(full_rect) {
                            outcome = OverlayOutcome::RunOcr {
                                image: baked,
                                mode: OcrMode::Formula,
                            };
                        }
                    }

                    // 14. Pin.
                    if toolbar_icon_button(
                        ui,
                        IconKind::Pin,
                        false,
                        true,
                        false,
                        ButtonTone::Normal,
                        "贴图置顶 (P)",
                    )
                    .clicked()
                    {
                        overlay.commit_pending_text();
                        if let Some(baked) = overlay.crop_and_bake_selection(full_rect) {
                            outcome = OverlayOutcome::Pin(baked);
                        }
                    }

                    // 15. Save PNG.
                    if toolbar_icon_button(
                        ui,
                        IconKind::Save,
                        false,
                        true,
                        false,
                        ButtonTone::Normal,
                        "保存为 PNG",
                    )
                    .clicked()
                    {
                        overlay.commit_pending_text();
                        if let Some(baked) = overlay.crop_and_bake_selection(full_rect) {
                            outcome = OverlayOutcome::SavePng(baked);
                        }
                    }

                    toolbar_divider(ui);

                    // 16. Cancel.
                    if toolbar_icon_button(
                        ui,
                        IconKind::Cancel,
                        false,
                        true,
                        false,
                        ButtonTone::Danger,
                        "取消截屏 (Esc)",
                    )
                    .clicked()
                    {
                        outcome = OverlayOutcome::Cancelled;
                    }

                    // 17. Copy.
                    if toolbar_icon_button(
                        ui,
                        IconKind::Copy,
                        false,
                        true,
                        false,
                        ButtonTone::Primary,
                        "复制到剪贴板 (Enter)",
                    )
                    .clicked()
                    {
                        overlay.commit_pending_text();
                        if let Some(baked) = overlay.crop_and_bake_selection(full_rect) {
                            outcome = OverlayOutcome::Copy(baked);
                        }
                    }
                });
            });
        });

    let main_rect = area_resp.response.rect;
    overlay.last_toolbar_rect = Some(main_rect);

    if overlay.tool.has_style_bar() {
        let sub_h = overlay.last_subbar_rect.map(|r| r.height()).unwrap_or(38.0);
        if subbar_below && main_rect.max.y + 6.0 + sub_h > full_rect.max.y - 4.0 {
            subbar_below = false;
        }
        let sub_y = if subbar_below {
            main_rect.max.y + 6.0
        } else {
            (main_rect.min.y - sub_h - 6.0).max(full_rect.min.y + 4.0)
        };
        let est_sub_w = overlay.last_subbar_rect.map(|r| r.width()).unwrap_or(280.0);
        let sub_x = main_rect.min.x.clamp(
            full_rect.min.x + 6.0,
            (full_rect.max.x - est_sub_w - 6.0).max(full_rect.min.x + 6.0),
        );
        show_style_subbar(ui, overlay, Pos2::new(sub_x, sub_y));
    } else {
        overlay.last_subbar_rect = None;
    }

    outcome
}

fn show_style_subbar(ui: &mut egui::Ui, overlay: &mut MonitorOverlay, pos: Pos2) {
    const PALETTE: [(ColorRgba, &str); 6] = [
        (ColorRgba::RED, "红色"),
        (ColorRgba::YELLOW, "黄色"),
        (ColorRgba::GREEN, "绿色"),
        (ColorRgba::BLUE, "蓝色"),
        (ColorRgba::WHITE, "白色"),
        (ColorRgba::BLACK, "黑色"),
    ];

    let sub_resp = egui::Area::new(egui::Id::unique(("overlay_subbar", overlay.monitor.id)))
        .fixed_pos(pos)
        .order(egui::Order::Foreground)
        .show(ui.ctx(), |ui| {
            apply_light_card_visuals(ui);
            light_card_frame(Margin::symmetric(8, 5)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;

                    match overlay.tool {
                        OverlayTool::Rectangle | OverlayTool::Ellipse => {
                            if subbar_pill_button(
                                ui,
                                IconKind::Rectangle,
                                "矩形",
                                overlay.tool == OverlayTool::Rectangle,
                                true,
                                false,
                                "绘制矩形框",
                            )
                            .clicked()
                            {
                                overlay.tool = OverlayTool::Rectangle;
                                overlay.last_shape_tool = OverlayTool::Rectangle;
                            }
                            if subbar_pill_button(
                                ui,
                                IconKind::Ellipse,
                                "椭圆",
                                overlay.tool == OverlayTool::Ellipse,
                                true,
                                false,
                                "绘制椭圆 / 圆形",
                            )
                            .clicked()
                            {
                                overlay.tool = OverlayTool::Ellipse;
                                overlay.last_shape_tool = OverlayTool::Ellipse;
                            }
                            toolbar_divider(ui);
                            for (w, dot_r, tip) in
                                [(2.0, 2.5, "细线"), (3.0, 4.0, "中线"), (5.0, 5.5, "粗线")]
                            {
                                let active = (overlay.stroke_width - w).abs() < 0.6;
                                if size_dot_button(ui, dot_r, active, tip).clicked() {
                                    overlay.stroke_width = w;
                                }
                            }
                            toolbar_divider(ui);
                            for (swatch, tip) in PALETTE {
                                if color_swatch_button(
                                    ui,
                                    to_egui_color(swatch),
                                    overlay.active_color == swatch,
                                    tip,
                                )
                                .clicked()
                                {
                                    overlay.active_color = swatch;
                                }
                            }
                        }
                        OverlayTool::Freehand | OverlayTool::Arrow => {
                            for (w, dot_r, tip) in
                                [(2.0, 2.5, "细线"), (3.0, 4.0, "中线"), (5.0, 5.5, "粗线")]
                            {
                                let active = (overlay.stroke_width - w).abs() < 0.6;
                                if size_dot_button(ui, dot_r, active, tip).clicked() {
                                    overlay.stroke_width = w;
                                }
                            }
                            toolbar_divider(ui);
                            for (swatch, tip) in PALETTE {
                                if color_swatch_button(
                                    ui,
                                    to_egui_color(swatch),
                                    overlay.active_color == swatch,
                                    tip,
                                )
                                .clicked()
                                {
                                    overlay.active_color = swatch;
                                }
                            }
                        }
                        OverlayTool::Text => {
                            for (sz, dot_r, tip) in [
                                (15.0, 2.5, "小字号 (15px)"),
                                (20.0, 4.0, "中字号 (20px)"),
                                (28.0, 5.5, "大字号 (28px)"),
                            ] {
                                let active = (overlay.font_size - sz).abs() < 1.0;
                                if size_dot_button(ui, dot_r, active, tip).clicked() {
                                    overlay.font_size = sz;
                                }
                            }
                            toolbar_divider(ui);
                            for (swatch, tip) in PALETTE {
                                if color_swatch_button(
                                    ui,
                                    to_egui_color(swatch),
                                    overlay.active_color == swatch,
                                    tip,
                                )
                                .clicked()
                                {
                                    overlay.active_color = swatch;
                                }
                            }
                        }
                        OverlayTool::StepNumber => {
                            for (r, dot_r, tip) in [
                                (11.0, 2.5, "小序号"),
                                (13.0, 4.0, "中序号"),
                                (17.0, 5.5, "大序号"),
                            ] {
                                let active = (overlay.step_radius - r).abs() < 0.6;
                                if size_dot_button(ui, dot_r, active, tip).clicked() {
                                    overlay.step_radius = r;
                                }
                            }
                            toolbar_divider(ui);
                            for (swatch, tip) in PALETTE {
                                if color_swatch_button(
                                    ui,
                                    to_egui_color(swatch),
                                    overlay.active_color == swatch,
                                    tip,
                                )
                                .clicked()
                                {
                                    overlay.active_color = swatch;
                                }
                            }
                        }
                        OverlayTool::Mosaic => {
                            ui.label(egui::RichText::new("强隐私马赛克").size(12.0));
                            for (block, dot_r, tip) in [
                                (14u32, 2.5, "细颗粒 (14px)"),
                                (22u32, 4.0, "中颗粒 (22px · 推荐)"),
                                (34u32, 5.5, "粗颗粒 (34px · 强隐私)"),
                            ] {
                                let active = overlay.mosaic_block_size == block;
                                if size_dot_button(ui, dot_r, active, tip).clicked() {
                                    overlay.mosaic_block_size = block;
                                }
                            }
                        }
                        OverlayTool::Eraser | OverlayTool::Select => {
                            if subbar_pill_button(
                                ui,
                                IconKind::Eraser,
                                "橡皮擦",
                                overlay.tool == OverlayTool::Eraser,
                                true,
                                false,
                                "点击或涂抹删除标注",
                            )
                            .clicked()
                            {
                                overlay.tool = OverlayTool::Eraser;
                                overlay.selected_annotation = None;
                            }
                            if subbar_pill_button(
                                ui,
                                IconKind::MoveCursor,
                                "移动标注",
                                overlay.tool == OverlayTool::Select,
                                true,
                                false,
                                "拖拽移动标注，按 Delete 删除选中项",
                            )
                            .clicked()
                            {
                                overlay.tool = OverlayTool::Select;
                            }
                            toolbar_divider(ui);
                            let has_items = !overlay.annotations.items().is_empty();
                            if subbar_pill_button(
                                ui,
                                IconKind::ClearTrash,
                                "清空全部",
                                false,
                                has_items,
                                true,
                                "清空当前全部标注（可撤销）",
                            )
                            .clicked()
                            {
                                overlay.annotations.execute(AnnotationCommand::Clear);
                                overlay.selected_annotation = None;
                            }
                        }
                        OverlayTool::Region => {}
                    }
                });
            });
        });

    overlay.last_subbar_rect = Some(sub_resp.response.rect);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toolbar_places_below_when_space_available() {
        let full = Rect::from_min_max(Pos2::ZERO, Pos2::new(1280.0, 720.0));
        let sel = Rect::from_min_max(Pos2::new(200.0, 100.0), Pos2::new(800.0, 300.0));
        let tb = Vec2::new(560.0, 40.0);
        let (pos, below) = compute_toolbar_anchor(sel, full, tb, 38.0, Vec2::ZERO);
        assert!(below);
        assert_eq!(pos, Pos2::new(240.0, 308.0));
    }

    #[test]
    fn toolbar_flips_above_near_bottom_edge() {
        let full = Rect::from_min_max(Pos2::ZERO, Pos2::new(1280.0, 720.0));
        let sel = Rect::from_min_max(Pos2::new(300.0, 300.0), Pos2::new(900.0, 680.0));
        let tb = Vec2::new(560.0, 40.0);
        let (pos, below) = compute_toolbar_anchor(sel, full, tb, 38.0, Vec2::ZERO);
        assert!(!below);
        assert_eq!(pos, Pos2::new(340.0, 252.0));
    }

    #[test]
    fn toolbar_tucks_inside_for_fullscreen_selection() {
        let full = Rect::from_min_max(Pos2::ZERO, Pos2::new(1280.0, 720.0));
        let sel = full;
        let tb = Vec2::new(560.0, 40.0);
        let (pos, below) = compute_toolbar_anchor(sel, full, tb, 38.0, Vec2::ZERO);
        assert!(!below);
        assert_eq!(pos, Pos2::new(714.0, 668.0));
    }

    #[test]
    fn toolbar_clamps_horizontally_and_with_drag_offset() {
        let full = Rect::from_min_max(Pos2::ZERO, Pos2::new(1280.0, 720.0));
        let sel = Rect::from_min_max(Pos2::new(10.0, 100.0), Pos2::new(200.0, 240.0));
        let tb = Vec2::new(560.0, 40.0);
        let (pos, below) = compute_toolbar_anchor(sel, full, tb, 0.0, Vec2::ZERO);
        assert!(below);
        assert_eq!(pos.x, 6.0);

        let (dragged, _) =
            compute_toolbar_anchor(sel, full, tb, 0.0, Vec2::new(5000.0, -5000.0));
        assert_eq!(dragged, Pos2::new(714.0, 6.0));
    }
}
