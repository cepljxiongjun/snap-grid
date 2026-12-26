//! Cross-platform screen capture abstraction backed by [`xcap`].
//!
//! Supports listing attached displays, capturing an entire monitor, and cropping
//! arbitrary regions into [`core_models::ImageRegion`] without any platform IPC.

use core_models::{
    ImageRegion, ModelError, MonitorDescriptor, RectI32, RectU32, virtual_desktop_bounds,
};
use thiserror::Error;
use tracing::{debug, warn};

/// A single monitor's descriptor paired with its frozen framebuffer snapshot.
#[derive(Debug, Clone)]
pub struct MonitorCapture {
    pub monitor: MonitorDescriptor,
    pub image: ImageRegion,
}

/// Simultaneous snapshot of all attached monitors along with virtual desktop bounds.
#[derive(Debug, Clone)]
pub struct DesktopSnapshot {
    pub captures: Vec<MonitorCapture>,
    pub virtual_bounds: RectI32,
}

impl DesktopSnapshot {
    pub fn primary(&self) -> Option<&MonitorCapture> {
        self.captures
            .iter()
            .find(|c| c.monitor.is_primary)
            .or_else(|| self.captures.first())
    }
}

/// Errors returned by screen capture operations.
#[derive(Debug, Error)]
pub enum CaptureError {
    #[error("screen capture backend failed: {0}")]
    Backend(#[from] xcap::XCapError),

    #[error("monitor with id {0} was not found")]
    MonitorNotFound(u32),

    #[error("no active display monitor was found")]
    NoMonitorAvailable,

    #[error("image region error: {0}")]
    Model(#[from] ModelError),
}

/// Platform-agnostic screen capture service interface.
pub trait ScreenCapturer: Send + Sync {
    /// Lists all currently attached display monitors.
    fn list_monitors(&self) -> Result<Vec<MonitorDescriptor>, CaptureError>;

    /// Captures the full framebuffer of the monitor identified by `monitor_id`.
    fn capture_monitor(&self, monitor_id: u32) -> Result<ImageRegion, CaptureError>;

    /// Captures the primary display monitor (or falls back to the first monitor).
    fn capture_primary(&self) -> Result<ImageRegion, CaptureError> {
        let monitors = self.list_monitors()?;
        let target = monitors
            .iter()
            .find(|m| m.is_primary)
            .or_else(|| monitors.first())
            .ok_or(CaptureError::NoMonitorAvailable)?;
        self.capture_monitor(target.id)
    }

    /// Captures all attached display monitors into a unified [`DesktopSnapshot`]
    /// preserving each monitor's native HiDPI scale factor and virtual desktop bounds.
    fn capture_all_monitors(&self) -> Result<DesktopSnapshot, CaptureError> {
        let monitors = self.list_monitors()?;
        if monitors.is_empty() {
            return Err(CaptureError::NoMonitorAvailable);
        }
        let mut captures = Vec::with_capacity(monitors.len());
        for monitor in monitors {
            match self.capture_monitor(monitor.id) {
                Ok(image) => captures.push(MonitorCapture { monitor, image }),
                Err(err) => {
                    warn!(monitor_id = monitor.id, error = %err, "Skipping monitor during snapshot");
                }
            }
        }
        if captures.is_empty() {
            return Err(CaptureError::NoMonitorAvailable);
        }
        let descriptors: Vec<MonitorDescriptor> =
            captures.iter().map(|c| c.monitor.clone()).collect();
        let virtual_bounds = virtual_desktop_bounds(&descriptors);
        Ok(DesktopSnapshot {
            captures,
            virtual_bounds,
        })
    }

    /// Captures a cropped sub-region on the specified monitor (in monitor-local coordinates).
    fn capture_region(
        &self,
        monitor_id: u32,
        region: RectU32,
    ) -> Result<ImageRegion, CaptureError> {
        let full = self.capture_monitor(monitor_id)?;
        Ok(full.crop(region)?)
    }
}

#[cfg(target_os = "windows")]
mod win32_fast;

/// Default [`ScreenCapturer`] implementation.
///
/// Uses the single-pass Win32 `CreateDIBSection` + `BitBlt` fast path on Windows
/// (with automatic fallback to [`xcap`]), and [`xcap`] on Linux/macOS.
#[derive(Debug, Default, Clone, Copy)]
pub struct XcapCapturer;

impl XcapCapturer {
    pub const fn new() -> Self {
        Self
    }

    fn describe_monitor(monitor: &xcap::Monitor) -> Result<MonitorDescriptor, CaptureError> {
        Ok(MonitorDescriptor {
            id: monitor.id()?,
            name: monitor.name()?,
            bounds: RectI32::new(
                monitor.x()?,
                monitor.y()?,
                monitor.width()?,
                monitor.height()?,
            ),
            scale_factor: monitor.scale_factor()?,
            is_primary: monitor.is_primary()?,
        })
    }
}

impl ScreenCapturer for XcapCapturer {
    fn list_monitors(&self) -> Result<Vec<MonitorDescriptor>, CaptureError> {
        #[cfg(target_os = "windows")]
        if let Ok(monitors) = win32_fast::list_monitors_fast() {
            debug!(count = monitors.len(), "Enumerated monitors via Win32 fast path");
            return Ok(monitors);
        }

        let monitors = xcap::Monitor::all()?;
        let mut descriptors = Vec::with_capacity(monitors.len());
        for monitor in &monitors {
            descriptors.push(Self::describe_monitor(monitor)?);
        }
        debug!(count = descriptors.len(), "Enumerated display monitors");
        Ok(descriptors)
    }

    fn capture_monitor(&self, monitor_id: u32) -> Result<ImageRegion, CaptureError> {
        #[cfg(target_os = "windows")]
        if let Ok(region) = win32_fast::capture_monitor_fast(monitor_id) {
            return Ok(region);
        }

        let monitors = xcap::Monitor::all()?;
        for monitor in monitors {
            if monitor.id()? == monitor_id {
                let desc = Self::describe_monitor(&monitor)?;
                let rgba_image = monitor.capture_image()?;
                debug!(
                    monitor_id,
                    width = rgba_image.width(),
                    height = rgba_image.height(),
                    scale = desc.scale_factor,
                    "Captured monitor framebuffer"
                );
                return Ok(ImageRegion::from_rgba_image(
                    rgba_image,
                    Some(desc.bounds),
                    desc.scale_factor,
                ));
            }
        }
        Err(CaptureError::MonitorNotFound(monitor_id))
    }

    fn capture_all_monitors(&self) -> Result<DesktopSnapshot, CaptureError> {
        #[cfg(target_os = "windows")]
        if let Ok(snapshot) = win32_fast::capture_all_monitors_fast() {
            return Ok(snapshot);
        }

        let monitors = xcap::Monitor::all()?;
        if monitors.is_empty() {
            return Err(CaptureError::NoMonitorAvailable);
        }
        let mut captures = Vec::with_capacity(monitors.len());
        for monitor in monitors {
            let desc = match Self::describe_monitor(&monitor) {
                Ok(d) => d,
                Err(err) => {
                    warn!(error = %err, "Failed to read monitor metadata");
                    continue;
                }
            };
            match monitor.capture_image() {
                Ok(rgba_image) => {
                    let image = ImageRegion::from_rgba_image(
                        rgba_image,
                        Some(desc.bounds),
                        desc.scale_factor,
                    );
                    captures.push(MonitorCapture {
                        monitor: desc,
                        image,
                    });
                }
                Err(err) => {
                    warn!(monitor_id = desc.id, error = %err, "Failed to capture monitor");
                }
            }
        }
        if captures.is_empty() {
            return Err(CaptureError::NoMonitorAvailable);
        }
        let descriptors: Vec<MonitorDescriptor> =
            captures.iter().map(|c| c.monitor.clone()).collect();
        let virtual_bounds = virtual_desktop_bounds(&descriptors);
        debug!(
            monitors = captures.len(),
            ?virtual_bounds,
            "Captured full multi-monitor desktop snapshot"
        );
        Ok(DesktopSnapshot {
            captures,
            virtual_bounds,
        })
    }

    fn capture_region(
        &self,
        monitor_id: u32,
        region: RectU32,
    ) -> Result<ImageRegion, CaptureError> {
        #[cfg(target_os = "windows")]
        if let Ok(monitors) = win32_fast::list_monitors_fast()
            && let Some(target) = monitors.into_iter().find(|m| m.id == monitor_id)
            && let Ok(img) = win32_fast::capture_rect_rgba(
                target.bounds.x + region.x as i32,
                target.bounds.y + region.y as i32,
                region.width,
                region.height,
                target.scale_factor,
            )
        {
            return Ok(img);
        }

        let monitors = xcap::Monitor::all()?;
        for monitor in monitors {
            if monitor.id()? == monitor_id {
                let desc = Self::describe_monitor(&monitor)?;
                let rgba_image =
                    monitor.capture_region(region.x, region.y, region.width, region.height)?;
                let bounds = RectI32::new(
                    desc.bounds.x + region.x as i32,
                    desc.bounds.y + region.y as i32,
                    rgba_image.width(),
                    rgba_image.height(),
                );
                return Ok(ImageRegion::from_rgba_image(
                    rgba_image,
                    Some(bounds),
                    desc.scale_factor,
                ));
            }
        }
        Err(CaptureError::MonitorNotFound(monitor_id))
    }
}
