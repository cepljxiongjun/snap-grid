//! Pure-vector `egui::Painter` icons and sleek light-card floating toolbar widgets
//! for the screenshot capture overlay.
//!
//! Drawing every icon with geometric primitives avoids font-glyph dependencies and
//! ensures razor-sharp rendering across all Windows/Linux/macOS DPI scale factors.

use std::f32::consts::TAU;

use egui::{
    Color32, CornerRadius, CursorIcon, Frame, Margin, Pos2, Rect, Response, Sense, Shadow, Shape,
    Stroke, StrokeKind, Ui, Vec2,
};

/// Accent blue used for selection border, circular resize handles, and active tools (Apple #007AFF).
pub const SELECTION_BLUE: Color32 = Color32::from_rgb(0, 122, 255);
/// Floating card background (crisp white).
pub const CARD_BG: Color32 = Color32::WHITE;
/// Primary icon and label ink color (Apple charcoal).
pub const INK_DEFAULT: Color32 = Color32::from_rgb(29, 29, 31);
/// Muted icon/grip/chevron ink color.
pub const INK_MUTED: Color32 = Color32::from_rgb(134, 134, 139);
/// Disabled icon/button ink color.
pub const INK_DISABLED: Color32 = Color32::from_rgb(199, 199, 204);
/// Subtle pill background on pointer hover.
pub const HOVER_BG: Color32 = Color32::from_rgb(242, 242, 247);
/// Soft blue pill background for active tools/selections.
pub const ACTIVE_BG: Color32 = Color32::from_rgb(232, 242, 255);
/// Soft red background when hovering danger actions (cancel / clear).
pub const DANGER_BG: Color32 = Color32::from_rgb(255, 240, 240);
/// Red ink for danger actions (Apple System Red).
pub const DANGER_INK: Color32 = Color32::from_rgb(255, 59, 48);
/// Vertical divider line color (Apple separator).
pub const DIVIDER_COLOR: Color32 = Color32::from_rgb(229, 229, 234);

/// Returns the shared light-card floating container frame with subtle macOS drop shadow.
pub fn light_card_frame(margin: Margin) -> Frame {
    let border = Color32::from_rgba_unmultiplied(0, 0, 0, 22);
    Frame::NONE
        .fill(CARD_BG)
        .stroke(Stroke::new(1.0, border))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(margin)
        .shadow(Shadow {
            offset: [0, 6],
            blur: 20,
            spread: 0,
            color: Color32::from_rgba_unmultiplied(0, 0, 0, 42),
        })
}

/// Applies light-mode visuals locally to a floating card `Ui` without mutating the
/// global `egui::Context` visuals (so hover tooltips stay dark with crisp white text).
pub fn apply_light_card_visuals(ui: &mut Ui) {
    let mut visuals = egui::Visuals::light();
    let dark_ink = Color32::from_rgb(15, 23, 42);
    visuals.override_text_color = Some(INK_DEFAULT);
    visuals.extreme_bg_color = Color32::from_rgb(248, 250, 252);
    visuals.widgets.inactive.bg_fill = Color32::from_rgb(241, 245, 249);
    visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(241, 245, 249);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, dark_ink);
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, Color32::from_rgb(203, 213, 225));
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(226, 232, 240);
    visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(226, 232, 240);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.2, dark_ink);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, Color32::from_rgb(148, 163, 184));
    visuals.widgets.active.bg_fill = ACTIVE_BG;
    visuals.widgets.active.fg_stroke = Stroke::new(1.5, SELECTION_BLUE);
    visuals.widgets.active.bg_stroke = Stroke::new(1.2, SELECTION_BLUE);
    visuals.selection.bg_fill = ACTIVE_BG;
    visuals.selection.stroke = Stroke::new(1.5, SELECTION_BLUE);
    ui.style_mut().visuals = visuals;
}

/// Pure-vector icons rendered in the overlay toolbar and secondary style sub-bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IconKind {
    Rectangle,
    Ellipse,
    Brush,
    Arrow,
    Text,
    StepNumber,
    Mosaic,
    Eraser,
    MoveCursor,
    ClearTrash,
    Undo,
    Redo,
    OcrText,
    OcrTable,
    OcrFormula,
    Pin,
    Save,
    Cancel,
    Copy,
}

/// Hover/emphasis tone for toolbar icon buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonTone {
    Normal,
    Danger,
    Primary,
}

/// Draws a crisp pure-vector icon centered inside `rect`.
pub fn paint_icon(painter: &egui::Painter, rect: Rect, icon: IconKind, ink: Color32) {
    let c = rect.center();
    let s = (rect.width().min(rect.height()) / 18.0).clamp(0.65, 1.35);
    let p = |dx: f32, dy: f32| Pos2::new(c.x + dx * s, c.y + dy * s);
    let stroke = Stroke::new(1.45 * s, ink);
    let thin = Stroke::new(1.15 * s, ink);

    match icon {
        IconKind::Rectangle => {
            let r = Rect::from_center_size(c, Vec2::new(13.0 * s, 11.0 * s));
            painter.rect_stroke(r, CornerRadius::same(2), stroke, StrokeKind::Middle);
        }
        IconKind::Ellipse => {
            let segments = 32;
            let pts: Vec<Pos2> = (0..=segments)
                .map(|i| {
                    let t = (i as f32 / segments as f32) * TAU;
                    Pos2::new(c.x + 6.8 * s * t.cos(), c.y + 5.5 * s * t.sin())
                })
                .collect();
            painter.add(Shape::line(pts, stroke));
        }
        IconKind::Brush => {
            // 45° diagonal pencil body with pointed nib and ferrule line.
            let body = vec![
                p(-2.5, 5.2),
                p(4.4, -1.7),
                p(1.7, -4.4),
                p(-5.2, 2.5),
                p(-6.0, 6.0),
                p(-2.5, 5.2),
            ];
            painter.add(Shape::line(body, stroke));
            painter.line_segment([p(0.5, -3.2), p(3.2, -0.5)], thin);
            painter.line_segment([p(-5.0, 2.7), p(-2.7, 5.0)], thin);
            painter.line_segment([p(-5.8, 5.8), p(-4.4, 5.4)], thin);
        }
        IconKind::Arrow => {
            painter.line_segment([p(-5.4, 5.4), p(5.2, -5.2)], stroke);
            painter.line_segment([p(0.6, -5.2), p(5.2, -5.2)], stroke);
            painter.line_segment([p(5.2, -5.2), p(5.2, -0.6)], stroke);
        }
        IconKind::Text => {
            // Serifed capital T.
            painter.line_segment([p(-5.2, -5.4), p(5.2, -5.4)], stroke);
            painter.line_segment([p(-5.2, -5.4), p(-5.2, -3.2)], thin);
            painter.line_segment([p(5.2, -5.4), p(5.2, -3.2)], thin);
            painter.line_segment([p(0.0, -5.4), p(0.0, 5.8)], stroke);
            painter.line_segment([p(-2.4, 5.8), p(2.4, 5.8)], thin);
        }
        IconKind::StepNumber => {
            painter.circle_stroke(c, 6.8 * s, stroke);
            // Vector numeral "1".
            painter.line_segment([p(-1.6, -2.0), p(0.3, -3.5)], thin);
            painter.line_segment([p(0.3, -3.5), p(0.3, 3.3)], stroke);
            painter.line_segment([p(-1.7, 3.3), p(2.1, 3.3)], thin);
        }
        IconKind::Mosaic => {
            // Outer square outline + 3×3 checkerboard (5 alternating filled cells).
            let outer = Rect::from_center_size(c, Vec2::splat(13.0 * s));
            let cell = outer.width() / 3.0;
            for row in 0..3 {
                for col in 0..3 {
                    if (row + col) % 2 == 0 {
                        let min = Pos2::new(
                            outer.min.x + col as f32 * cell,
                            outer.min.y + row as f32 * cell,
                        );
                        painter.rect_filled(
                            Rect::from_min_size(min, Vec2::splat(cell)),
                            CornerRadius::ZERO,
                            ink,
                        );
                    }
                }
            }
            painter.rect_stroke(outer, CornerRadius::same(1), stroke, StrokeKind::Middle);
        }
        IconKind::Eraser => {
            // Tilted eraser block with angled dividing line and baseline.
            let body = vec![
                p(-5.6, 2.2),
                p(0.8, -4.8),
                p(5.8, 0.0),
                p(0.4, 5.6),
                p(-2.6, 5.6),
                p(-5.6, 2.2),
            ];
            painter.add(Shape::line(body, stroke));
            painter.line_segment([p(-2.8, -0.8), p(2.2, 3.8)], thin);
            painter.line_segment([p(0.6, 5.6), p(6.0, 5.6)], thin);
        }
        IconKind::MoveCursor => {
            let arrow = vec![
                p(-4.0, -6.0),
                p(-4.0, 5.0),
                p(-1.0, 2.4),
                p(1.2, 6.2),
                p(2.9, 5.3),
                p(0.8, 1.5),
                p(4.4, 1.4),
                p(-4.0, -6.0),
            ];
            painter.add(Shape::line(arrow, thin));
        }
        IconKind::ClearTrash => {
            painter.line_segment([p(-5.8, -3.6), p(5.8, -3.6)], stroke);
            painter.line_segment([p(-2.2, -5.8), p(2.2, -5.8)], thin);
            painter.line_segment([p(-2.2, -5.8), p(-2.6, -3.6)], thin);
            painter.line_segment([p(2.2, -5.8), p(2.6, -3.6)], thin);
            let bin = vec![p(-4.3, -3.6), p(-3.5, 5.8), p(3.5, 5.8), p(4.3, -3.6)];
            painter.add(Shape::line(bin, stroke));
            painter.line_segment([p(-1.5, -1.0), p(-1.2, 3.6)], thin);
            painter.line_segment([p(1.5, -1.0), p(1.2, 3.6)], thin);
        }
        IconKind::Undo => {
            let arc = vec![
                p(-4.8, -1.6),
                p(0.6, -1.6),
                p(3.2, -1.0),
                p(4.8, 0.8),
                p(4.8, 3.1),
                p(3.4, 4.9),
                p(1.0, 5.5),
                p(-2.4, 5.5),
            ];
            painter.add(Shape::line(arc, stroke));
            painter.line_segment([p(-5.0, -1.6), p(-1.8, -4.6)], stroke);
            painter.line_segment([p(-5.0, -1.6), p(-1.8, 1.4)], stroke);
        }
        IconKind::Redo => {
            let arc = vec![
                p(4.8, -1.6),
                p(-0.6, -1.6),
                p(-3.2, -1.0),
                p(-4.8, 0.8),
                p(-4.8, 3.1),
                p(-3.4, 4.9),
                p(-1.0, 5.5),
                p(2.4, 5.5),
            ];
            painter.add(Shape::line(arc, stroke));
            painter.line_segment([p(5.0, -1.6), p(1.8, -4.6)], stroke);
            painter.line_segment([p(5.0, -1.6), p(1.8, 1.4)], stroke);
        }
        IconKind::OcrText => {
            // 4 corner viewfinder brackets around a crisp vector "A".
            let b = 6.2;
            let k = 2.6;
            painter.add(Shape::line(vec![p(-b, -b + k), p(-b, -b), p(-b + k, -b)], thin));
            painter.add(Shape::line(vec![p(b - k, -b), p(b, -b), p(b, -b + k)], thin));
            painter.add(Shape::line(vec![p(-b, b - k), p(-b, b), p(-b + k, b)], thin));
            painter.add(Shape::line(vec![p(b - k, b), p(b, b), p(b, b - k)], thin));
            painter.line_segment([p(-3.0, 3.8), p(0.0, -3.6)], stroke);
            painter.line_segment([p(0.0, -3.6), p(3.0, 3.8)], stroke);
            painter.line_segment([p(-1.8, 1.2), p(1.8, 1.2)], thin);
        }
        IconKind::OcrTable => {
            let frame = Rect::from_center_size(c, Vec2::new(13.0 * s, 11.4 * s));
            painter.rect_stroke(frame, CornerRadius::same(2), stroke, StrokeKind::Middle);
            let y1 = frame.min.y + frame.height() * 0.34;
            let y2 = frame.min.y + frame.height() * 0.67;
            let x1 = frame.min.x + frame.width() * 0.34;
            let x2 = frame.min.x + frame.width() * 0.67;
            painter.line_segment([Pos2::new(frame.min.x, y1), Pos2::new(frame.max.x, y1)], thin);
            painter.line_segment([Pos2::new(frame.min.x, y2), Pos2::new(frame.max.x, y2)], thin);
            painter.line_segment([Pos2::new(x1, y1), Pos2::new(x1, frame.max.y)], thin);
            painter.line_segment([Pos2::new(x2, y1), Pos2::new(x2, frame.max.y)], thin);
        }
        IconKind::OcrFormula => {
            let sigma = vec![
                p(4.4, -3.6),
                p(4.4, -5.4),
                p(-4.4, -5.4),
                p(1.2, 0.0),
                p(-4.4, 5.4),
                p(4.4, 5.4),
                p(4.4, 3.6),
            ];
            painter.add(Shape::line(sigma, stroke));
        }
        IconKind::Pin => {
            // 45° tilted thumbtack matching the reference screenshot.
            let body = vec![
                p(0.5, -5.8),
                p(5.8, -0.5),
                p(4.4, 0.9),
                p(3.2, -0.3),
                p(0.3, 2.6),
                p(1.5, 3.8),
                p(0.2, 5.1),
                p(-5.1, -0.2),
                p(-3.8, -1.5),
                p(-2.6, -0.3),
                p(0.3, -3.2),
                p(-0.9, -4.4),
                p(0.5, -5.8),
            ];
            painter.add(Shape::line(body, thin));
            painter.line_segment([p(-2.5, 2.5), p(-6.0, 6.0)], stroke);
        }
        IconKind::Save => {
            painter.line_segment([p(0.0, -5.6), p(0.0, 2.6)], stroke);
            painter.line_segment([p(-3.4, -0.8), p(0.0, 2.6)], stroke);
            painter.line_segment([p(3.4, -0.8), p(0.0, 2.6)], stroke);
            let tray = vec![p(-5.8, 2.6), p(-5.8, 5.8), p(5.8, 5.8), p(5.8, 2.6)];
            painter.add(Shape::line(tray, stroke));
        }
        IconKind::Cancel => {
            painter.line_segment([p(-4.6, -4.6), p(4.6, 4.6)], stroke);
            painter.line_segment([p(4.6, -4.6), p(-4.6, 4.6)], stroke);
        }
        IconKind::Copy => {
            let front = Rect::from_min_max(p(-5.4, -2.4), p(2.4, 5.4));
            painter.rect_stroke(front, CornerRadius::same(2), stroke, StrokeKind::Middle);
            let back = vec![
                p(-2.4, -2.4),
                p(-2.4, -5.4),
                p(5.4, -5.4),
                p(5.4, 2.4),
                p(2.4, 2.4),
            ];
            painter.add(Shape::line(back, stroke));
        }
    }
}

/// Paints the 2×3 dot drag handle grip on the left side of the toolbar.
pub fn toolbar_drag_grip(ui: &mut Ui) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(14.0, 30.0), Sense::drag());
    let dot_color = if resp.dragged() {
        INK_DEFAULT
    } else if resp.hovered() {
        INK_MUTED
    } else {
        INK_DISABLED
    };
    let c = rect.center();
    for row in [-1.0_f32, 0.0, 1.0] {
        for col in [-0.5_f32, 0.5] {
            let pos = Pos2::new(c.x + col * 4.5, c.y + row * 4.5);
            ui.painter().circle_filled(pos, 1.15, dot_color);
        }
    }
    if resp.dragged() {
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
    } else if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::Grab);
    }
    resp.on_hover_text("拖动工具栏")
}

/// Vertical hairline separator between toolbar icon groups.
pub fn toolbar_divider(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(9.0, 26.0), Sense::hover());
    let x = rect.center().x;
    ui.painter().line_segment(
        [
            Pos2::new(x, rect.center().y - 9.0),
            Pos2::new(x, rect.center().y + 9.0),
        ],
        Stroke::new(1.0, DIVIDER_COLOR),
    );
}

/// Compact rounded icon button with optional trailing chevron `⌄`.
pub fn toolbar_icon_button(
    ui: &mut Ui,
    icon: IconKind,
    active: bool,
    enabled: bool,
    has_chevron: bool,
    tone: ButtonTone,
    tooltip: &str,
) -> Response {
    let size = if has_chevron {
        Vec2::new(34.0, 30.0)
    } else {
        Vec2::new(28.0, 30.0)
    };
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    let hovered = enabled && resp.hovered();

    let bg = if active {
        ACTIVE_BG
    } else if hovered {
        match tone {
            ButtonTone::Danger => DANGER_BG,
            ButtonTone::Primary => ACTIVE_BG,
            ButtonTone::Normal => HOVER_BG,
        }
    } else {
        Color32::TRANSPARENT
    };
    if bg != Color32::TRANSPARENT {
        ui.painter().rect_filled(rect, CornerRadius::same(6), bg);
    }

    let ink = if !enabled {
        INK_DISABLED
    } else if active {
        SELECTION_BLUE
    } else if hovered {
        match tone {
            ButtonTone::Danger => DANGER_INK,
            ButtonTone::Primary => SELECTION_BLUE,
            ButtonTone::Normal => INK_DEFAULT,
        }
    } else {
        INK_DEFAULT
    };

    let icon_rect = if has_chevron {
        Rect::from_min_max(rect.min, Pos2::new(rect.min.x + 24.0, rect.max.y))
    } else {
        rect
    };
    paint_icon(ui.painter(), icon_rect, icon, ink);

    if has_chevron {
        let ch = Pos2::new(rect.max.x - 6.5, rect.center().y + 0.5);
        let ch_color = if active { SELECTION_BLUE } else { INK_MUTED };
        let ch_stroke = Stroke::new(1.2, ch_color);
        ui.painter().add(Shape::line(
            vec![
                Pos2::new(ch.x - 2.6, ch.y - 1.3),
                Pos2::new(ch.x, ch.y + 1.5),
                Pos2::new(ch.x + 2.6, ch.y - 1.3),
            ],
            ch_stroke,
        ));
    }

    if enabled && hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp.on_hover_text(tooltip)
}

/// Compact pill button containing a vector icon and short Chinese label (used in sub-bars).
pub fn subbar_pill_button(
    ui: &mut Ui,
    icon: IconKind,
    label: &str,
    active: bool,
    enabled: bool,
    danger: bool,
    tooltip: &str,
) -> Response {
    let font = egui::FontId::proportional(12.0);
    let text_color = if !enabled {
        INK_DISABLED
    } else if danger {
        DANGER_INK
    } else if active {
        SELECTION_BLUE
    } else {
        INK_DEFAULT
    };
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font, text_color);
    let width = 8.0 + 16.0 + 4.0 + galley.size().x + 8.0;
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 24.0), sense);
    let hovered = enabled && resp.hovered();

    let bg = if active {
        ACTIVE_BG
    } else if hovered {
        if danger { DANGER_BG } else { HOVER_BG }
    } else {
        Color32::TRANSPARENT
    };
    if bg != Color32::TRANSPARENT {
        ui.painter().rect_filled(rect, CornerRadius::same(5), bg);
    }

    let icon_rect = Rect::from_center_size(
        Pos2::new(rect.min.x + 16.0, rect.center().y),
        Vec2::splat(16.0),
    );
    paint_icon(ui.painter(), icon_rect, icon, text_color);
    let text_pos = Pos2::new(
        rect.min.x + 28.0,
        rect.center().y - galley.size().y * 0.5,
    );
    ui.painter().galley(text_pos, galley, text_color);

    if enabled && hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp.on_hover_text(tooltip)
}

/// Circular dot button representing stroke width, font size, step radius, or mosaic grain.
pub fn size_dot_button(ui: &mut Ui, dot_radius: f32, active: bool, tooltip: &str) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::click());
    let hovered = resp.hovered();
    if active {
        ui.painter()
            .circle_filled(rect.center(), 10.5, ACTIVE_BG);
    } else if hovered {
        ui.painter().circle_filled(rect.center(), 10.5, HOVER_BG);
    }
    let dot_color = if active {
        SELECTION_BLUE
    } else if hovered {
        INK_DEFAULT
    } else {
        Color32::from_rgb(100, 116, 139)
    };
    ui.painter()
        .circle_filled(rect.center(), dot_radius, dot_color);
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp.on_hover_text(tooltip)
}

/// Circular color swatch button with active blue halo ring.
pub fn color_swatch_button(ui: &mut Ui, color: Color32, active: bool, tooltip: &str) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::click());
    let hovered = resp.hovered();
    let c = rect.center();
    if active {
        ui.painter()
            .circle_stroke(c, 8.8, Stroke::new(1.8, SELECTION_BLUE));
    } else if hovered {
        ui.painter()
            .circle_stroke(c, 8.8, Stroke::new(1.2, Color32::from_rgb(148, 163, 184)));
    }
    ui.painter().circle_filled(c, 6.4, color);
    if color == Color32::WHITE {
        ui.painter()
            .circle_stroke(c, 6.4, Stroke::new(1.0, Color32::from_rgb(203, 213, 225)));
    }
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp.on_hover_text(tooltip)
}
