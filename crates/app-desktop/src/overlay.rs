//! Fullscreen frozen multi-monitor capture overlay with HiDPI-accurate selection,
//! 8-direction resize handles, keyboard pixel nudging, live pixel magnifier loupe,
//! coordinate/RGB/size HUD, and floating action toolbar.

use core_capture::{DesktopSnapshot, MonitorCapture};
use core_models::{ColorRgba, ImageRegion, MonitorDescriptor, RectU32};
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

#[derive(Debug, Clone, Copy, PartialEq)]
enum DragMode {
    None,
    Creating { anchor: Pos2 },
    Moving { last_pos: Pos2 },
    Resizing { handle: ResizeHandle },
}

struct MonitorOverlay {
    monitor: MonitorDescriptor,
    image: ImageRegion,
    texture: Option<TextureHandle>,
    selection: Option<Rect>,
    drag_mode: DragMode,
}

impl MonitorOverlay {
    fn from_capture(capture: MonitorCapture) -> Self {
        Self {
            monitor: capture.monitor,
            image: capture.image,
            texture: None,
            selection: None,
            drag_mode: DragMode::None,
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

    fn crop_selection(&self, viewport_rect: Rect) -> Option<ImageRegion> {
        let sel = self.selection?;
        let phys = self.selection_to_physical(sel, viewport_rect);
        if phys.is_empty() {
            return None;
        }
        self.image.crop(phys).ok()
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

    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Starts a new frozen multi-monitor overlay session from a [`DesktopSnapshot`].
    pub fn open_with_snapshot(&mut self, snapshot: DesktopSnapshot) {
        self.overlays = snapshot
            .captures
            .into_iter()
            .map(MonitorOverlay::from_capture)
            .collect();
        self.active = !self.overlays.is_empty();
    }

    /// Starts a synthetic demo overlay session when no live monitor snapshot is available.
    pub fn open_synthetic_demo(&mut self) {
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
        let image = ImageRegion::from_rgba(w, h, rgba, Some(core_models::RectI32::new(80, 80, w, h)), 1.0)
            .expect("valid synthetic overlay buffer");
        let monitor = MonitorDescriptor {
            id: 0,
            name: "Demo Canvas".to_owned(),
            bounds: core_models::RectI32::new(80, 80, w, h),
            scale_factor: 1.0,
            is_primary: true,
        };
        self.overlays = vec![MonitorOverlay::from_capture(MonitorCapture {
            monitor,
            image,
        })];
        self.active = true;
    }

    pub fn close(&mut self) {
        self.active = false;
        self.overlays.clear();
    }

    /// Renders all per-monitor transparent borderless overlay viewports and returns any outcome.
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

            let builder = ViewportBuilder::default()
                .with_title(format!("SnapGrid Overlay — {}", overlay.monitor.name))
                .with_decorations(false)
                .with_transparent(true)
                .with_always_on_top()
                .with_position([logical_origin.x, logical_origin.y])
                .with_inner_size([logical_w.max(320.0), logical_h.max(200.0)]);

            ctx.show_viewport_immediate(viewport_id, builder, |ui, _class| {
                let vp_ctx = ui.ctx().clone();
                if ui.input(|i| i.viewport().close_requested() || i.key_pressed(Key::Escape)) {
                    outcome = OverlayOutcome::Cancelled;
                    return;
                }

                let frame = Frame::NONE.fill(Color32::TRANSPARENT).inner_margin(Margin::ZERO);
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

                    // Allocate full-viewport interaction surface (excluding toolbar area later).
                    let response = ui.allocate_rect(full_rect, Sense::click_and_drag());
                    let pointer_pos = ui.input(|i| i.pointer.hover_pos());

                    // Handle keyboard nudging & shortcuts when a selection exists.
                    if let Some(sel) = overlay.selection {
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

                        if ui.input(|i| i.key_pressed(Key::Enter))
                            && let Some(cropped) = overlay.crop_selection(full_rect)
                        {
                            outcome = OverlayOutcome::Copy(cropped);
                            return;
                        }
                        if ui.input(|i| i.key_pressed(Key::P))
                            && let Some(cropped) = overlay.crop_selection(full_rect)
                        {
                            outcome = OverlayOutcome::Pin(cropped);
                            return;
                        }
                    }

                    // Pointer hover cursor & drag state transitions.
                    let hovered_handle = pointer_pos.and_then(|pos| {
                        overlay.selection.and_then(|sel| hit_test_handle(sel, pos))
                    });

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

                    if response.drag_started()
                        && let Some(origin) = response.interact_pointer_pos()
                    {
                        if let Some(sel) = overlay.selection {
                            if let Some(handle) = hit_test_handle(sel, origin) {
                                overlay.drag_mode = DragMode::Resizing { handle };
                            } else if sel.contains(origin) {
                                overlay.drag_mode = DragMode::Moving { last_pos: origin };
                            } else {
                                overlay.drag_mode = DragMode::Creating { anchor: origin };
                                overlay.selection = Some(Rect::from_two_pos(origin, origin));
                            }
                        } else {
                            overlay.drag_mode = DragMode::Creating { anchor: origin };
                            overlay.selection = Some(Rect::from_two_pos(origin, origin));
                        }
                    }

                    if response.dragged()
                        && let Some(current) = response.interact_pointer_pos()
                    {
                        let clamped = clamp_pos(current, full_rect);
                        match overlay.drag_mode {
                            DragMode::Creating { anchor } => {
                                overlay.selection =
                                    Some(Rect::from_two_pos(clamp_pos(anchor, full_rect), clamped));
                            }
                            DragMode::Moving { last_pos } => {
                                if let Some(sel) = overlay.selection {
                                    let delta = clamped - last_pos;
                                    overlay.selection =
                                        Some(clamp_moved_rect(sel, delta, full_rect));
                                }
                                overlay.drag_mode = DragMode::Moving { last_pos: clamped };
                            }
                            DragMode::Resizing { handle } => {
                                if let Some(sel) = overlay.selection {
                                    overlay.selection =
                                        Some(apply_resize_handle(sel, handle, clamped, full_rect));
                                }
                            }
                            DragMode::None => {}
                        }
                    }

                    if response.drag_stopped() {
                        overlay.drag_mode = DragMode::None;
                        if let Some(sel) = overlay.selection
                            && (sel.width() < 2.0 || sel.height() < 2.0)
                        {
                            overlay.selection = None;
                        }
                    }

                    // Double-clicking inside selection copies immediately.
                    if response.double_clicked()
                        && let Some(pos) = response.interact_pointer_pos()
                        && overlay.selection.is_some_and(|s| s.contains(pos))
                        && let Some(cropped) = overlay.crop_selection(full_rect)
                    {
                        outcome = OverlayOutcome::Copy(cropped);
                        return;
                    }

                    // Paint darkened scrim outside selection & selection chrome.
                    let painter = ui.painter();
                    let scrim = Color32::from_rgba_unmultiplied(8, 12, 24, 135);
                    if let Some(sel) = overlay.selection {
                        paint_scrim_around(painter, full_rect, sel, scrim);
                        painter.rect_stroke(
                            sel,
                            CornerRadius::ZERO,
                            Stroke::new(1.5, Color32::from_rgb(56, 189, 248)),
                            StrokeKind::Outside,
                        );
                        paint_resize_handles(painter, sel);

                        // Physical pixel dimension badge above selection top-left.
                        let phys = overlay.selection_to_physical(sel, full_rect);
                        paint_size_badge(painter, sel, full_rect, phys);
                    } else {
                        painter.rect_filled(full_rect, CornerRadius::ZERO, scrim);
                        painter.text(
                            full_rect.center(),
                            Align2::CENTER_CENTER,
                            format!(
                                "{} ({}×{}, {:.0}% DPI) — Drag to select • Esc to cancel",
                                overlay.monitor.name,
                                overlay.image.width,
                                overlay.image.height,
                                overlay.monitor.safe_scale_factor() * 100.0
                            ),
                            FontId::proportional(15.0),
                            Color32::from_rgba_unmultiplied(248, 250, 252, 220),
                        );
                    }

                    // Paint floating pixel magnifier & RGB/coordinate HUD near cursor.
                    let show_magnifier = matches!(
                        overlay.drag_mode,
                        DragMode::Creating { .. } | DragMode::Resizing { .. }
                    ) || overlay.selection.is_none();
                    if show_magnifier && let Some(pos) = pointer_pos {
                        paint_magnifier_hud(painter, overlay, full_rect, pos);
                    }

                    // Floating action toolbar anchored below (or above) the finished selection.
                    if matches!(overlay.drag_mode, DragMode::None)
                        && let Some(sel) = overlay.selection
                        && sel.width() >= 4.0
                        && sel.height() >= 4.0
                    {
                        let toolbar_outcome =
                            show_selection_toolbar(ui, overlay, sel, full_rect);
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
    // Top band
    if hole.min.y > full.min.y {
        painter.rect_filled(
            Rect::from_min_max(full.min, Pos2::new(full.max.x, hole.min.y)),
            CornerRadius::ZERO,
            color,
        );
    }
    // Bottom band
    if hole.max.y < full.max.y {
        painter.rect_filled(
            Rect::from_min_max(Pos2::new(full.min.x, hole.max.y), full.max),
            CornerRadius::ZERO,
            color,
        );
    }
    // Left band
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
    // Right band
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
    let text = format!("{} × {} px  ({}, {})", phys.width, phys.height, phys.x, phys.y);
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
    const GRID_RADIUS: i32 = 5; // 11x11 sampled pixels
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

    // Center pixel crosshair highlight.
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
    let swatch = Rect::from_min_size(Pos2::new(outer.min.x + 8.0, info_top + 2.0), Vec2::splat(12.0));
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

fn show_selection_toolbar(
    ui: &mut egui::Ui,
    overlay: &MonitorOverlay,
    sel: Rect,
    full_rect: Rect,
) -> OverlayOutcome {
    let mut outcome = OverlayOutcome::None;
    let toolbar_w = 430.0;
    let toolbar_h = 36.0;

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
            Frame::NONE
                .fill(Color32::from_rgba_unmultiplied(15, 23, 42, 238))
                .stroke(Stroke::new(1.0, Color32::from_rgb(56, 189, 248)))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(8, 5))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        if ui.button("Copy (Enter)").clicked()
                            && let Some(cropped) = overlay.crop_selection(full_rect)
                        {
                            outcome = OverlayOutcome::Copy(cropped);
                        }
                        if ui.button("Pin (P)").clicked()
                            && let Some(cropped) = overlay.crop_selection(full_rect)
                        {
                            outcome = OverlayOutcome::Pin(cropped);
                        }
                        if ui.button("Save PNG").clicked()
                            && let Some(cropped) = overlay.crop_selection(full_rect)
                        {
                            outcome = OverlayOutcome::SavePng(cropped);
                        }
                        if ui.button("Table OCR").clicked()
                            && let Some(cropped) = overlay.crop_selection(full_rect)
                        {
                            outcome = OverlayOutcome::RunOcr {
                                image: cropped,
                                mode: OcrMode::Table,
                            };
                        }
                        if ui.button("Formula OCR").clicked()
                            && let Some(cropped) = overlay.crop_selection(full_rect)
                        {
                            outcome = OverlayOutcome::RunOcr {
                                image: cropped,
                                mode: OcrMode::Formula,
                            };
                        }
                        if ui.button("Cancel").clicked() {
                            outcome = OverlayOutcome::Cancelled;
                        }
                    });
                });
        });

    outcome
}
