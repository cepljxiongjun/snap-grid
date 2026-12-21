//! Cross-platform screen capture abstraction backed by [`xcap`].
//!
//! Supports listing attached displays, capturing an entire monitor, and cropping
//! arbitrary regions into [`core_models::ImageRegion`] without any platform IPC.

use core_models::{ImageRegion, ModelError, MonitorDescriptor, RectI32, RectU32};
use thiserror::Error;
use tracing::debug;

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

/// Default [`ScreenCapturer`] implementation powered by [`xcap`].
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
        let monitors = xcap::Monitor::all()?;
        let mut descriptors = Vec::with_capacity(monitors.len());
        for monitor in &monitors {
            descriptors.push(Self::describe_monitor(monitor)?);
        }
        debug!(count = descriptors.len(), "Enumerated display monitors");
        Ok(descriptors)
    }

    fn capture_monitor(&self, monitor_id: u32) -> Result<ImageRegion, CaptureError> {
        let monitors = xcap::Monitor::all()?;
        for monitor in monitors {
            if monitor.id()? == monitor_id {
                let desc = Self::describe_monitor(&monitor)?;
                let rgba_image = monitor.capture_image()?;
                debug!(
                    monitor_id,
                    width = rgba_image.width(),
                    height = rgba_image.height(),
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

    fn capture_region(
        &self,
        monitor_id: u32,
        region: RectU32,
    ) -> Result<ImageRegion, CaptureError> {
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
