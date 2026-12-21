use serde::{Deserialize, Serialize};

/// A 2D point in logical or pixel coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
pub struct Point2D {
    pub x: f32,
    pub y: f32,
}

impl Point2D {
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
}

/// Signed rectangle used for multi-monitor desktop coordinates (which may be negative).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub struct RectI32 {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl RectI32 {
    pub const fn new(x: i32, y: i32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub const fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }
}

/// Unsigned rectangle relative to an image or capture surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub struct RectU32 {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl RectU32 {
    pub const fn new(x: u32, y: u32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub const fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }

    /// Clamps this rectangle so it fits within `(max_width, max_height)`.
    pub fn clamp_to(&self, max_width: u32, max_height: u32) -> Self {
        let x = self.x.min(max_width);
        let y = self.y.min(max_height);
        let width = self.width.min(max_width.saturating_sub(x));
        let height = self.height.min(max_height.saturating_sub(y));
        Self {
            x,
            y,
            width,
            height,
        }
    }
}

/// Straight-alpha RGBA8 color.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ColorRgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl ColorRgba {
    pub const RED: Self = Self::new(239, 68, 68, 255);
    pub const GREEN: Self = Self::new(34, 197, 94, 255);
    pub const BLUE: Self = Self::new(59, 130, 246, 255);
    pub const YELLOW: Self = Self::new(250, 204, 21, 255);
    pub const WHITE: Self = Self::new(255, 255, 255, 255);
    pub const BLACK: Self = Self::new(0, 0, 0, 255);

    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }
}

impl Default for ColorRgba {
    fn default() -> Self {
        Self::RED
    }
}

/// Platform-agnostic metadata describing an attached display monitor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MonitorDescriptor {
    pub id: u32,
    pub name: String,
    pub bounds: RectI32,
    pub scale_factor: f32,
    pub is_primary: bool,
}

impl MonitorDescriptor {
    /// Returns the monitor's logical size in DPI-independent points.
    pub fn logical_size(&self) -> (f32, f32) {
        let scale = self.safe_scale_factor();
        (
            self.bounds.width as f32 / scale,
            self.bounds.height as f32 / scale,
        )
    }

    /// Returns the monitor's logical origin in virtual desktop coordinates.
    pub fn logical_origin(&self) -> Point2D {
        let scale = self.safe_scale_factor();
        Point2D::new(self.bounds.x as f32 / scale, self.bounds.y as f32 / scale)
    }

    /// Guards against zero/NaN scale factors reported by unusual display drivers.
    pub fn safe_scale_factor(&self) -> f32 {
        if self.scale_factor.is_finite() && self.scale_factor > 0.1 {
            self.scale_factor
        } else {
            1.0
        }
    }
}

/// Converts a logical-coordinate rectangle into a clamped physical pixel rectangle.
pub fn logical_rect_to_physical(
    min_x: f32,
    min_y: f32,
    max_x: f32,
    max_y: f32,
    scale_factor: f32,
    image_width: u32,
    image_height: u32,
) -> RectU32 {
    let scale = if scale_factor.is_finite() && scale_factor > 0.1 {
        scale_factor
    } else {
        1.0
    };
    let x0 = (min_x.min(max_x) * scale).round().max(0.0) as u32;
    let y0 = (min_y.min(max_y) * scale).round().max(0.0) as u32;
    let x1 = (min_x.max(max_x) * scale).round().max(0.0) as u32;
    let y1 = (min_y.max(max_y) * scale).round().max(0.0) as u32;

    let clamped_x0 = x0.min(image_width);
    let clamped_y0 = y0.min(image_height);
    let clamped_x1 = x1.min(image_width);
    let clamped_y1 = y1.min(image_height);

    RectU32::new(
        clamped_x0,
        clamped_y0,
        clamped_x1.saturating_sub(clamped_x0),
        clamped_y1.saturating_sub(clamped_y0),
    )
}

/// Computes the union bounding box across a set of monitor rectangles (handling negative origins).
pub fn virtual_desktop_bounds(monitors: &[MonitorDescriptor]) -> RectI32 {
    let Some(first) = monitors.first() else {
        return RectI32::default();
    };
    let mut min_x = first.bounds.x;
    let mut min_y = first.bounds.y;
    let mut max_x = first.bounds.x.saturating_add(first.bounds.width as i32);
    let mut max_y = first.bounds.y.saturating_add(first.bounds.height as i32);

    for m in monitors.iter().skip(1) {
        min_x = min_x.min(m.bounds.x);
        min_y = min_y.min(m.bounds.y);
        max_x = max_x.max(m.bounds.x.saturating_add(m.bounds.width as i32));
        max_y = max_y.max(m.bounds.y.saturating_add(m.bounds.height as i32));
    }

    RectI32::new(
        min_x,
        min_y,
        max_x.saturating_sub(min_x).max(0) as u32,
        max_y.saturating_sub(min_y).max(0) as u32,
    )
}
