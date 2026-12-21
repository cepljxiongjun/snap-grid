//! Fullscreen frozen multi-monitor capture overlay with HiDPI-accurate selection,
//! 8-direction resize handles, keyboard pixel nudging, live pixel magnifier loupe,
//! coordinate/RGB/size HUD, real-time vector annotation editing (`AnnotationStack`),
//! and `tiny-skia` / `ab_glyph` rasterization on export.

use core_annotate::{
    AnnotationCommand, AnnotationId, AnnotationItem, AnnotationKind, AnnotationStack, StrokeStyle,
    rasterize_annotations,
};
use core_capture::{DesktopSnapshot, MonitorCapture};
use core_models::{ColorRgba, ImageRegion, MonitorDescriptor, Point2D, RectI32, RectU32};
use core_ocr::OcrMode;
use egui::{
    Align2, Color32, ColorImage, Context, CornerRadius, CursorIcon, FontId, Frame, Key, Margin,
    Pos2, Rect, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, Vec2, ViewportBuilder,
    ViewportId,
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
    Rectangle,
    Ellipse,
    Arrow,
    Freehand,
    Mosaic,
    Text,
}

impl OverlayTool {
    fn is_drawing(self) -> bool {
        !matches!(self, Self::Region | Self::Select)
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
    active_color: ColorRgba,
    stroke_width: f32,
    font_size: f32,
    annotations: AnnotationStack,
    selected_annotation: Option<AnnotationId>,
    pending_text: Option<PendingTextInput>,
}

impl MonitorOverlay {
    fn from_capture(capture: MonitorCapture) -> Self {
        Self {
            monitor: capture.monitor,
            image: capture.image,
            texture: None,
            selection: None,
            drag_mode: DragMode::None,
            tool: OverlayTool::Region,
            active_color: ColorRgba::RED,
            stroke_width: 3.0,
            font_size: 20.0,
            annotations: AnnotationStack::new(),
            selected_annotation: None,
            pending_text: None,
        }
    }

    fn ensure_texture(&mut self, ctx: &Context) -> &TextureHandle {
        self.texture.get_or_insert_with(|| {
            let color_image = ColorImage::from_rgba_unmultiplied(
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
                        block_size: 12,
                    })
                } else {
                    None
                }
            }
            _ => None,
        }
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
}

impl OverlaySession {
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts a new frozen multi-monitor overlay session from a [`DesktopSnapshot`],
    /// pre-uploading GPU textures BEFORE opening the overlay viewport to prevent Windows flicker.
    pub fn open_with_snapshot(&mut self, ctx: &Context, snapshot: DesktopSnapshot) {
        self.overlays = snapshot
            .captures
            .into_iter()
            .map(|cap| {
                let mut ov = MonitorOverlay::from_capture(cap);
                let _ = ov.ensure_texture(ctx);
                ov
            })
            .collect();
        self.active = !self.overlays.is_empty();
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
    }

    pub fn close(&mut self) {
        self.active = false;
        self.overlays.clear();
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

                    // Click handling for Text tool & Select tool.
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
                            paint_annotation_preview(&clipped, &preview_kind);
                            if overlay.selected_annotation == Some(item.id) {
                                let (x0, y0, x1, y1) = preview_kind.bounding_box();
                                let bbox = Rect::from_min_max(
                                    Pos2::new(x0 - 4.0, y0 - 4.0),
                                    Pos2::new(x1 + 4.0, y1 + 4.0),
                                );
                                clipped.rect_stroke(
                                    bbox,
                                    CornerRadius::same(2),
                                    Stroke::new(1.5, Color32::from_rgb(56, 189, 248)),
                                    StrokeKind::Outside,
                                );
                            }
                        }

                        // Render in-progress vector stroke/shape preview while dragging.
                        match &overlay.drag_mode {
                            DragMode::DrawingShape { anchor, current } => {
                                if let Some(kind) = overlay.build_shape_kind(*anchor, *current) {
                                    paint_annotation_preview(&clipped, &kind);
                                }
                            }
                            DragMode::DrawingFreehand { points } => {
                                let preview = AnnotationKind::Freehand {
                                    points: points.clone(),
                                    stroke: overlay.current_stroke(),
                                };
                                paint_annotation_preview(&clipped, &preview);
                            }
                            _ => {}
                        }

                        painter.rect_stroke(
                            sel,
                            CornerRadius::ZERO,
                            Stroke::new(1.5, Color32::from_rgb(56, 189, 248)),
                            StrokeKind::Outside,
                        );
                        if overlay.tool == OverlayTool::Region {
                            paint_resize_handles(painter, sel);
                        }

                        let phys = overlay.selection_to_physical(sel, full_rect);
                        paint_size_badge(painter, sel, full_rect, phys);
                    } else {
                        painter.rect_filled(full_rect, CornerRadius::ZERO, scrim);
                        painter.text(
                            full_rect.center(),
                            Align2::CENTER_CENTER,
                            format!(
                                "{} ({}×{}, {:.0}% 缩放) — 拖拽鼠标框选区域 • Esc 取消",
                                overlay.monitor.name,
                                overlay.image.width,
                                overlay.image.height,
                                overlay.monitor.safe_scale_factor() * 100.0
                            ),
                            FontId::proportional(15.0),
                            Color32::from_rgba_unmultiplied(248, 250, 252, 220),
                        );
                    }

                    // Inline floating text input editor when placing a Text annotation.
                    show_pending_text_editor(ui, overlay);

                    // Floating pixel magnifier & RGB/coordinate HUD while selecting/resizing.
                    let show_magnifier = matches!(
                        overlay.drag_mode,
                        DragMode::CreatingSelection { .. } | DragMode::ResizingSelection { .. }
                    ) || overlay.selection.is_none();
                    if show_magnifier && let Some(pos) = pointer_pos {
                        paint_magnifier_hud(ui.painter(), overlay, full_rect, pos);
                    }

                    // Floating two-row annotation + action toolbar anchored to the selection.
                    if matches!(overlay.drag_mode, DragMode::None)
                        && let Some(sel) = overlay.selection
                        && sel.width() >= 4.0
                        && sel.height() >= 4.0
                    {
                        let toolbar_outcome = show_selection_toolbar(ui, overlay, sel, full_rect);
                        if !matches!(toolbar_outcome, OverlayOutcome::None) {
                            outcome = toolbar_outcome;
                        }
                    }
                });
            });
        }

        if !matches!(outcome, OverlayOutcome::None) {
            self.close();
        }
        outcome
    }
}

fn update_overlay_cursor(ui: &egui::Ui, overlay: &MonitorOverlay, pointer_pos: Option<Pos2>) {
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
        OverlayTool::Text => ui.ctx().set_cursor_icon(CursorIcon::Text),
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
                        overlay.drag_mode = DragMode::CreatingSelection { anchor: origin };
                        overlay.selection = Some(Rect::from_two_pos(origin, origin));
                    }
                } else {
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
            OverlayTool::Text => {}
        }
    }

    if response.dragged()
        && let Some(current) = response.interact_pointer_pos()
    {
        let clamped = clamp_pos(current, full_rect);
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

fn show_pending_text_editor(ui: &mut egui::Ui, overlay: &mut MonitorOverlay) {
    let Some(origin) = overlay.pending_text.as_ref().map(|p| p.origin) else {
        return;
    };

    let mut commit = false;
    let mut cancel = false;

    egui::Area::new(egui::Id::unique(("overlay_text_input", overlay.monitor.id)))
        .fixed_pos(origin)
        .order(egui::Order::Foreground)
        .show(ui.ctx(), |ui| {
            apply_high_contrast_toolbar_visuals(ui);
            Frame::NONE
                .fill(Color32::from_rgba_unmultiplied(15, 23, 42, 245))
                .stroke(Stroke::new(1.2, Color32::from_rgb(56, 189, 248)))
                .corner_radius(CornerRadius::same(4))
                .inner_margin(Margin::same(6))
                .show(ui, |ui| {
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

fn paint_annotation_preview(painter: &egui::Painter, kind: &AnnotationKind) {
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
            let step = (*block_size as f32).max(8.0);
            let mut y = rect.min.y;
            let mut row = 0usize;
            while y < rect.max.y {
                let mut x = rect.min.x;
                let mut col = 0usize;
                while x < rect.max.x {
                    let cell = Rect::from_min_max(
                        Pos2::new(x, y),
                        Pos2::new((x + step).min(rect.max.x), (y + step).min(rect.max.y)),
                    );
                    let shade = if (row + col) % 2 == 0 {
                        Color32::from_rgba_unmultiplied(15, 23, 42, 165)
                    } else {
                        Color32::from_rgba_unmultiplied(148, 163, 184, 150)
                    };
                    painter.rect_filled(cell, CornerRadius::ZERO, shade);
                    x += step;
                    col += 1;
                }
                y += step;
                row += 1;
            }
            painter.rect_stroke(
                rect,
                CornerRadius::ZERO,
                Stroke::new(1.0, Color32::from_rgba_unmultiplied(248, 250, 252, 180)),
                StrokeKind::Inside,
            );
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
    let half = Vec2::splat(4.0);
    for handle in ResizeHandle::ALL {
        let center = handle.position_on(rect);
        let box_rect = Rect::from_center_size(center, half * 2.0);
        painter.rect_filled(box_rect, CornerRadius::same(1), Color32::WHITE);
        painter.rect_stroke(
            box_rect,
            CornerRadius::same(1),
            Stroke::new(1.25, Color32::from_rgb(14, 165, 233)),
            StrokeKind::Inside,
        );
    }
}

fn paint_size_badge(painter: &egui::Painter, sel: Rect, full: Rect, phys: RectU32) {
    let text = format!(
        "{} × {} px  ({}, {})",
        phys.width, phys.height, phys.x, phys.y
    );
    let font = FontId::monospace(12.0);
    let galley = painter.layout_no_wrap(text, font, Color32::WHITE);
    let pad = Vec2::new(8.0, 4.0);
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
        CornerRadius::same(4),
        Color32::from_rgba_unmultiplied(15, 23, 42, 225),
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

fn apply_high_contrast_toolbar_visuals(ui: &mut egui::Ui) {
    let mut visuals = egui::Visuals::dark();
    visuals.override_text_color = Some(Color32::from_rgb(248, 250, 252));
    visuals.widgets.inactive.bg_fill = Color32::from_rgb(30, 41, 59);
    visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(30, 41, 59);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, Color32::from_rgb(248, 250, 252));
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(51, 65, 85);
    visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(51, 65, 85);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.5, Color32::WHITE);
    visuals.widgets.active.bg_fill = Color32::from_rgb(2, 132, 199);
    visuals.widgets.active.fg_stroke = Stroke::new(1.5, Color32::WHITE);
    visuals.selection.bg_fill = Color32::from_rgb(2, 132, 199);
    visuals.selection.stroke = Stroke::new(1.0, Color32::WHITE);
    ui.style_mut().visuals = visuals;
}

fn show_selection_toolbar(
    ui: &mut egui::Ui,
    overlay: &mut MonitorOverlay,
    sel: Rect,
    full_rect: Rect,
) -> OverlayOutcome {
    let mut outcome = OverlayOutcome::None;
    let toolbar_w = 620.0;
    let toolbar_h = 72.0;

    let mut pos = Pos2::new(sel.max.x - toolbar_w, sel.max.y + 8.0);
    if pos.y + toolbar_h > full_rect.max.y - 6.0 {
        pos.y = (sel.min.y - toolbar_h - 8.0).max(full_rect.min.y + 8.0);
    }
    pos.x = pos
        .x
        .clamp(full_rect.min.x + 6.0, (full_rect.max.x - toolbar_w - 6.0).max(full_rect.min.x));

    egui::Area::new(egui::Id::unique(("overlay_toolbar", overlay.monitor.id)))
        .fixed_pos(pos)
        .order(egui::Order::Foreground)
        .show(ui.ctx(), |ui| {
            apply_high_contrast_toolbar_visuals(ui);
            Frame::NONE
                .fill(Color32::from_rgba_unmultiplied(15, 23, 42, 245))
                .stroke(Stroke::new(1.2, Color32::from_rgb(56, 189, 248)))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(10, 7))
                .show(ui, |ui| {
                    // Row 1: Vector annotation tools, palette, stroke size, undo/redo.
                    ui.horizontal(|ui| {
                        let tools = [
                            (OverlayTool::Region, "选区"),
                            (OverlayTool::Select, "移动"),
                            (OverlayTool::Rectangle, "矩形"),
                            (OverlayTool::Ellipse, "椭圆"),
                            (OverlayTool::Arrow, "箭头"),
                            (OverlayTool::Freehand, "画笔"),
                            (OverlayTool::Mosaic, "马赛克"),
                            (OverlayTool::Text, "文字"),
                        ];
                        for (tool, label) in tools {
                            let selected = overlay.tool == tool;
                            if ui.selectable_label(selected, label).clicked() {
                                overlay.commit_pending_text();
                                overlay.tool = tool;
                                if tool != OverlayTool::Select {
                                    overlay.selected_annotation = None;
                                }
                            }
                        }

                        ui.separator();

                        for swatch in [
                            ColorRgba::RED,
                            ColorRgba::YELLOW,
                            ColorRgba::GREEN,
                            ColorRgba::BLUE,
                            ColorRgba::WHITE,
                            ColorRgba::BLACK,
                        ] {
                            let is_active = overlay.active_color == swatch;
                            let (rect, resp) =
                                ui.allocate_exact_size(Vec2::splat(16.0), Sense::click());
                            ui.painter().rect_filled(
                                rect,
                                CornerRadius::same(3),
                                to_egui_color(swatch),
                            );
                            let border = if is_active {
                                Stroke::new(2.0, Color32::from_rgb(56, 189, 248))
                            } else {
                                Stroke::new(1.0, Color32::from_rgb(100, 116, 139))
                            };
                            ui.painter()
                                .rect_stroke(rect, CornerRadius::same(3), border, StrokeKind::Inside);
                            if resp.clicked() {
                                overlay.active_color = swatch;
                            }
                        }

                        ui.separator();

                        for (w, label) in [(2.0, "细"), (4.0, "中"), (6.0, "粗")] {
                            let active = (overlay.stroke_width - w).abs() < 0.5;
                            if ui.selectable_label(active, label).clicked() {
                                overlay.stroke_width = w;
                                overlay.font_size = match label {
                                    "细" => 15.0,
                                    "中" => 20.0,
                                    _ => 28.0,
                                };
                            }
                        }
                    });

                    ui.add_space(4.0);

                    // Row 2: Undo/Redo + Export / Copy / Pin / OCR / Cancel actions.
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(overlay.annotations.can_undo(), egui::Button::new("撤销"))
                            .clicked()
                        {
                            overlay.annotations.undo();
                        }
                        if ui
                            .add_enabled(overlay.annotations.can_redo(), egui::Button::new("重做"))
                            .clicked()
                        {
                            overlay.annotations.redo();
                        }
                        if ui
                            .add_enabled(
                                !overlay.annotations.items().is_empty(),
                                egui::Button::new("清空"),
                            )
                            .clicked()
                        {
                            overlay.annotations.execute(AnnotationCommand::Clear);
                            overlay.selected_annotation = None;
                        }

                        ui.separator();

                        if ui.button("复制 (Enter)").clicked() {
                            overlay.commit_pending_text();
                            if let Some(baked) = overlay.crop_and_bake_selection(full_rect) {
                                outcome = OverlayOutcome::Copy(baked);
                            }
                        }
                        if ui.button("贴图 (P)").clicked() {
                            overlay.commit_pending_text();
                            if let Some(baked) = overlay.crop_and_bake_selection(full_rect) {
                                outcome = OverlayOutcome::Pin(baked);
                            }
                        }
                        if ui.button("保存 PNG").clicked() {
                            overlay.commit_pending_text();
                            if let Some(baked) = overlay.crop_and_bake_selection(full_rect) {
                                outcome = OverlayOutcome::SavePng(baked);
                            }
                        }
                        if ui.button("文字识别").clicked() {
                            overlay.commit_pending_text();
                            if let Some(baked) = overlay.crop_and_bake_selection(full_rect) {
                                outcome = OverlayOutcome::RunOcr {
                                    image: baked,
                                    mode: OcrMode::Text,
                                };
                            }
                        }
                        if ui.button("表格识别").clicked() {
                            overlay.commit_pending_text();
                            if let Some(baked) = overlay.crop_and_bake_selection(full_rect) {
                                outcome = OverlayOutcome::RunOcr {
                                    image: baked,
                                    mode: OcrMode::Table,
                                };
                            }
                        }
                        if ui.button("公式识别").clicked() {
                            overlay.commit_pending_text();
                            if let Some(baked) = overlay.crop_and_bake_selection(full_rect) {
                                outcome = OverlayOutcome::RunOcr {
                                    image: baked,
                                    mode: OcrMode::Formula,
                                };
                            }
                        }
                        if ui.button("取消").clicked() {
                            outcome = OverlayOutcome::Cancelled;
                        }
                    });
                });
        });

    outcome
}
