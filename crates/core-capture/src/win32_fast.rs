//! Ultra-fast native Win32 GDI `CreateDIBSection` + `BitBlt` screen capturer.
//!
//! Compared to `xcap`'s default GDI path, this eliminates:
//! - ~10× redundant `GetMonitorInfoW` / `EnumDisplaySettingsW` syscalls per monitor
//! - Repeated `LoadLibraryW("Shcore.dll")` / `FreeLibrary` per monitor (cached in `OnceLock`)
//! - Extra 33 MB `CreateCompatibleBitmap` + `GetDIBits` double-copy and zero-fill
//! - Per-screenshot Windows Registry reads (`RegGetValueW`)
//! - Serial multi-monitor capture (uses `std::thread::scope` for parallel capture)

#![allow(unsafe_code)]

use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::sync::OnceLock;

use core_models::{ImageRegion, MonitorDescriptor, RectI32, virtual_desktop_bounds};
use tracing::{debug, warn};
use windows_sys::Win32::Foundation::{LPARAM, RECT, TRUE};
use windows_sys::core::BOOL;
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleDC, CreateDIBSection, DEVMODEW,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, ENUM_CURRENT_SETTINGS, EnumDisplayMonitors,
    EnumDisplaySettingsW, GetDC, GetMonitorInfoW, HBITMAP, HDC, HMONITOR, MONITORINFO,
    MONITORINFOEXW, ReleaseDC, SRCCOPY, SelectObject,
};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows_sys::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;

use crate::{CaptureError, DesktopSnapshot, MonitorCapture};

type GetDpiForMonitorFn = unsafe extern "system" fn(
    hmonitor: HMONITOR,
    dpi_type: u32,
    dpi_x: *mut u32,
    dpi_y: *mut u32,
) -> i32;

/// Resolves and caches `Shcore.dll!GetDpiForMonitor` once for the process lifetime.
fn get_dpi_for_monitor_fn() -> Option<GetDpiForMonitorFn> {
    static FN_PTR: OnceLock<Option<GetDpiForMonitorFn>> = OnceLock::new();
    *FN_PTR.get_or_init(|| unsafe {
        let name: Vec<u16> = "Shcore.dll\0".encode_utf16().collect();
        let module = LoadLibraryW(name.as_ptr());
        if module.is_null() {
            return None;
        }
        let proc = GetProcAddress(module, b"GetDpiForMonitor\0".as_ptr())?;
        Some(std::mem::transmute::<_, GetDpiForMonitorFn>(proc))
    })
}

fn monitor_scale_factor(hmonitor: HMONITOR) -> f32 {
    if let Some(get_dpi) = get_dpi_for_monitor_fn() {
        let mut dpi_x: u32 = 96;
        let mut dpi_y: u32 = 96;
        let hr = unsafe { get_dpi(hmonitor, 0 /* MDT_EFFECTIVE_DPI */, &mut dpi_x, &mut dpi_y) };
        if hr >= 0 && dpi_x > 0 {
            return dpi_x as f32 / 96.0;
        }
    }
    1.0
}

unsafe extern "system" fn enum_monitors_proc(
    hmonitor: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    data: LPARAM,
) -> BOOL {
    unsafe {
        let list = &mut *(data as *mut Vec<HMONITOR>);
        list.push(hmonitor);
        TRUE
    }
}

fn enumerate_hmonitors() -> Result<Vec<HMONITOR>, CaptureError> {
    let mut handles: Vec<HMONITOR> = Vec::with_capacity(4);
    let ok = unsafe {
        EnumDisplayMonitors(
            null_mut(),
            null(),
            Some(enum_monitors_proc),
            (&mut handles as *mut Vec<HMONITOR>) as LPARAM,
        )
    };
    if ok == 0 || handles.is_empty() {
        return Err(CaptureError::NoMonitorAvailable);
    }
    Ok(handles)
}

fn describe_hmonitor(hmonitor: HMONITOR) -> Option<MonitorDescriptor> {
    unsafe {
        let mut info: MONITORINFOEXW = zeroed();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(hmonitor, (&mut info as *mut MONITORINFOEXW).cast::<MONITORINFO>()) == 0
        {
            return None;
        }

        let name_len = info
            .szDevice
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(info.szDevice.len());
        let name = String::from_utf16_lossy(&info.szDevice[..name_len]);
        let is_primary = (info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0;

        // Read exact physical position & resolution in a single EnumDisplaySettingsW call.
        let mut dm: DEVMODEW = zeroed();
        dm.dmSize = size_of::<DEVMODEW>() as u16;
        let (x, y, width, height) = if EnumDisplaySettingsW(
            info.szDevice.as_ptr(),
            ENUM_CURRENT_SETTINGS,
            &mut dm,
        ) != 0
            && dm.dmPelsWidth > 0
            && dm.dmPelsHeight > 0
        {
            let pos = dm.Anonymous1.Anonymous2.dmPosition;
            (pos.x, pos.y, dm.dmPelsWidth, dm.dmPelsHeight)
        } else {
            let rc = info.monitorInfo.rcMonitor;
            (
                rc.left,
                rc.top,
                (rc.right - rc.left).max(0) as u32,
                (rc.bottom - rc.top).max(0) as u32,
            )
        };

        if width == 0 || height == 0 {
            return None;
        }

        let scale_factor = monitor_scale_factor(hmonitor);
        Some(MonitorDescriptor {
            id: hmonitor as usize as u32,
            name,
            bounds: RectI32::new(x, y, width, height),
            scale_factor,
            is_primary,
        })
    }
}

pub fn list_monitors_fast() -> Result<Vec<MonitorDescriptor>, CaptureError> {
    let handles = enumerate_hmonitors()?;
    let descriptors: Vec<MonitorDescriptor> = handles
        .into_iter()
        .filter_map(describe_hmonitor)
        .collect();
    if descriptors.is_empty() {
        return Err(CaptureError::NoMonitorAvailable);
    }
    Ok(descriptors)
}

/// Captures a rectangular region of the Windows virtual desktop directly into an
/// opaque RGBA8 buffer using a single `CreateDIBSection` + `BitBlt` pass (no `GetDIBits`).
pub fn capture_rect_rgba(
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    scale_factor: f32,
) -> Result<ImageRegion, CaptureError> {
    if width == 0 || height == 0 {
        return Err(CaptureError::NoMonitorAvailable);
    }

    let pixel_count = (width as usize)
        .checked_mul(height as usize)
        .ok_or(CaptureError::NoMonitorAvailable)?;
    let byte_len = pixel_count
        .checked_mul(4)
        .ok_or(CaptureError::NoMonitorAvailable)?;

    unsafe {
        let screen_dc = GetDC(null_mut());
        if screen_dc.is_null() {
            return Err(CaptureError::NoMonitorAvailable);
        }

        let mem_dc = CreateCompatibleDC(screen_dc);
        if mem_dc.is_null() {
            ReleaseDC(null_mut(), screen_dc);
            return Err(CaptureError::NoMonitorAvailable);
        }

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                // Negative height requests a top-down DIB (row 0 at top).
                biHeight: -(height as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                biSizeImage: byte_len as u32,
                ..zeroed()
            },
            bmiColors: [zeroed()],
        };

        let mut bits_ptr: *mut c_void = null_mut();
        let dib: HBITMAP = CreateDIBSection(
            mem_dc,
            &bmi,
            DIB_RGB_COLORS,
            &mut bits_ptr,
            null_mut(),
            0,
        );
        if dib.is_null() || bits_ptr.is_null() {
            DeleteDC(mem_dc);
            ReleaseDC(null_mut(), screen_dc);
            return Err(CaptureError::NoMonitorAvailable);
        }

        let old_obj = SelectObject(mem_dc, dib.cast());
        let blt_ok = BitBlt(
            mem_dc,
            0,
            0,
            width as i32,
            height as i32,
            screen_dc,
            x,
            y,
            SRCCOPY,
        );

        let result = if blt_ok != 0 {
            let src = std::slice::from_raw_parts(bits_ptr.cast::<u8>(), byte_len);
            let mut rgba: Vec<u8> = Vec::with_capacity(byte_len);
            let dst = rgba.spare_capacity_mut();

            // Single-pass BGRA -> RGBA (alpha forced to 255) directly into uninitialized capacity
            // without zero-filling tens of megabytes first.
            let mut i = 0;
            while i < byte_len {
                dst[i].write(src[i + 2]);
                dst[i + 1].write(src[i + 1]);
                dst[i + 2].write(src[i]);
                dst[i + 3].write(255);
                i += 4;
            }
            rgba.set_len(byte_len);

            ImageRegion::from_rgba(
                width,
                height,
                rgba,
                Some(RectI32::new(x, y, width, height)),
                scale_factor,
            )
            .map_err(CaptureError::Model)
        } else {
            Err(CaptureError::NoMonitorAvailable)
        };

        SelectObject(mem_dc, old_obj);
        DeleteObject(dib.cast());
        DeleteDC(mem_dc);
        ReleaseDC(null_mut(), screen_dc);

        result
    }
}

pub fn capture_monitor_fast(monitor_id: u32) -> Result<ImageRegion, CaptureError> {
    let monitors = list_monitors_fast()?;
    let target = monitors
        .into_iter()
        .find(|m| m.id == monitor_id)
        .ok_or(CaptureError::MonitorNotFound(monitor_id))?;
    capture_rect_rgba(
        target.bounds.x,
        target.bounds.y,
        target.bounds.width,
        target.bounds.height,
        target.scale_factor,
    )
}

pub fn capture_all_monitors_fast() -> Result<DesktopSnapshot, CaptureError> {
    let monitors = list_monitors_fast()?;
    let captures: Vec<MonitorCapture> = if monitors.len() <= 1 {
        let mut out = Vec::with_capacity(monitors.len());
        for m in monitors {
            match capture_rect_rgba(
                m.bounds.x,
                m.bounds.y,
                m.bounds.width,
                m.bounds.height,
                m.scale_factor,
            ) {
                Ok(image) => out.push(MonitorCapture { monitor: m, image }),
                Err(err) => warn!(monitor_id = m.id, error = %err, "Fast Win32 capture skipped monitor"),
            }
        }
        out
    } else {
        std::thread::scope(|scope| {
            let jobs: Vec<_> = monitors
                .into_iter()
                .map(|m| {
                    scope.spawn(move || {
                        let res = capture_rect_rgba(
                            m.bounds.x,
                            m.bounds.y,
                            m.bounds.width,
                            m.bounds.height,
                            m.scale_factor,
                        );
                        (m, res)
                    })
                })
                .collect();

            let mut out = Vec::with_capacity(jobs.len());
            for job in jobs {
                if let Ok((m, Ok(image))) = job.join() {
                    out.push(MonitorCapture { monitor: m, image });
                }
            }
            out
        })
    };

    if captures.is_empty() {
        return Err(CaptureError::NoMonitorAvailable);
    }

    let descriptors: Vec<MonitorDescriptor> =
        captures.iter().map(|c| c.monitor.clone()).collect();
    let virtual_bounds = virtual_desktop_bounds(&descriptors);
    debug!(
        monitors = captures.len(),
        ?virtual_bounds,
        "Captured desktop snapshot via Win32 fast DIBSection path"
    );

    Ok(DesktopSnapshot {
        captures,
        virtual_bounds,
    })
}
