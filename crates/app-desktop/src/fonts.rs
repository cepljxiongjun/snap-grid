//! Automatic system CJK font registration for `egui` with parallel startup prefetch.
//!
//! Reading the 19–22 MB system CJK font file on a background thread at the very start of
//! `main()` overlaps disk I/O with `winit`/`wgpu` initialization so Frame 1 renders crisp
//! Chinese glyphs with zero UI-thread disk stall.

use std::sync::Arc;
use std::thread;

use crossbeam_channel::{Receiver, bounded};
use egui::{Context, FontData, FontDefinitions, FontFamily};
use tracing::{info, warn};

const CJK_CANDIDATES: &[&str] = &[
    // Windows (Microsoft YaHei / SimHei / DengXian / SimSun)
    r"C:\Windows\Fonts\msyh.ttc",
    r"C:\Windows\Fonts\msyh.ttf",
    r"C:\Windows\Fonts\simhei.ttf",
    r"C:\Windows\Fonts\Deng.ttf",
    r"C:\Windows\Fonts\simsun.ttc",
    // Linux (Noto Sans CJK / WenQuanYi / Source Han Sans)
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/truetype/noto/NotoSansSC-Regular.otf",
    "/usr/share/fonts/opentype/noto/NotoSansSC-Regular.otf",
    "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
    "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
    // macOS (PingFang / STHeiti / Hiragino)
    "/System/Library/Fonts/PingFang.ttc",
    "/System/Library/Fonts/STHeiti Medium.ttc",
    "/System/Library/Fonts/Hiragino Sans GB.ttc",
];

struct PrefetchedFont {
    path: &'static str,
    definitions: FontDefinitions,
}

/// Handle to an in-flight background CJK system font load.
pub struct PendingCjkFont {
    rx: Option<Receiver<Option<PrefetchedFont>>>,
    loaded_path: Option<&'static str>,
}

impl PendingCjkFont {
    /// Attempts to install the prefetched CJK font into `ctx` without blocking.
    ///
    /// If `wait_ms > 0` and the background disk read is nearly done (e.g., during
    /// `SnapGridApp::new` right after `wgpu` init), waits up to `wait_ms` so Frame 1
    /// already displays crisp Chinese glyphs without a fallback flash.
    pub fn poll_install(&mut self, ctx: &Context, wait_ms: u64) -> bool {
        let Some(rx) = self.rx.as_ref() else {
            return self.loaded_path.is_some();
        };

        let received = if wait_ms > 0 {
            rx.recv_timeout(std::time::Duration::from_millis(wait_ms))
                .ok()
        } else {
            rx.try_recv().ok()
        };

        if let Some(maybe_font) = received {
            self.rx = None;
            if let Some(font) = maybe_font {
                ctx.set_fonts(font.definitions);
                info!(font_path = font.path, "已加载系统 CJK 中文字体到 egui");
                self.loaded_path = Some(font.path);
            } else {
                warn!("未检测到常见系统 CJK 字体，中文字符可能回退为系统默认缺省字形");
            }
        }

        self.loaded_path.is_some()
    }

    pub fn is_pending(&self) -> bool {
        self.rx.is_some()
    }
}

/// Spawns a background thread to read the system CJK font and construct `FontDefinitions`
/// in parallel with `winit` window creation and `wgpu` device initialization.
pub fn prefetch_cjk_font_async() -> PendingCjkFont {
    let (tx, rx) = bounded::<Option<PrefetchedFont>>(1);
    let _ = thread::Builder::new()
        .name("snap-grid-font-prefetch".to_owned())
        .spawn(move || {
            let mut result = None;
            for &path in CJK_CANDIDATES {
                if let Ok(bytes) = std::fs::read(path) {
                    let mut fonts = FontDefinitions::default();
                    let mut data = FontData::from_owned(bytes);
                    data.index = 0;

                    let key = "snapgrid_cjk".to_owned();
                    fonts.font_data.insert(key.clone(), Arc::new(data));

                    // Place CJK font FIRST in Proportional so Chinese + English + punctuation share uniform metrics.
                    fonts
                        .families
                        .entry(FontFamily::Proportional)
                        .or_default()
                        .insert(0, key.clone());
                    // Keep Hack monospace first for code/hex, with CJK fallback right behind it.
                    fonts
                        .families
                        .entry(FontFamily::Monospace)
                        .or_default()
                        .push(key);

                    result = Some(PrefetchedFont {
                        path,
                        definitions: fonts,
                    });
                    break;
                }
            }
            let _ = tx.send(result);
        });

    PendingCjkFont {
        rx: Some(rx),
        loaded_path: None,
    }
}
