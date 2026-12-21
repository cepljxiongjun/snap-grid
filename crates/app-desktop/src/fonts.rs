//! Automatic system CJK & symbol font registration for `egui`.
//!
//! `egui`'s bundled default fonts cover Latin/symbols only and lack Chinese glyphs.
//! Installing a platform-native CJK font at the front of `Proportional` (and as fallback
//! for `Monospace`) ensures crisp Chinese + English rendering with zero `□□□` tofu boxes.

use std::sync::Arc;

use egui::{Context, FontData, FontDefinitions, FontFamily};
use tracing::{info, warn};

/// Loads the first available system CJK font (and Windows symbol fallback if present)
/// into `ctx`. Returns the loaded primary CJK font path if found.
pub fn install_cjk_system_fonts(ctx: &Context) -> Option<&'static str> {
    let cjk_candidates: &[&str] = &[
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

    let mut fonts = FontDefinitions::default();
    let mut loaded_path = None;

    for &path in cjk_candidates {
        if let Ok(bytes) = std::fs::read(path) {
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

            loaded_path = Some(path);
            break;
        }
    }

    // Optional symbol fallback on Windows so arrows/checkmarks never turn into tofu.
    #[cfg(target_os = "windows")]
    if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\seguisym.ttf") {
        let key = "snapgrid_symbols".to_owned();
        fonts
            .font_data
            .insert(key.clone(), Arc::new(FontData::from_owned(bytes)));
        fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .push(key.clone());
        fonts
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .push(key);
    }

    if let Some(path) = loaded_path {
        ctx.set_fonts(fonts);
        info!(font_path = path, "已加载系统 CJK 中文字体到 egui");
    } else {
        warn!("未检测到常见系统 CJK 字体，中文字符可能回退为系统默认缺省字形");
    }

    loaded_path
}
