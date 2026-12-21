//! Unified OCR trait definitions for plain text, table structure, and math formula recognition.
//!
//! - On **Windows 10/11**, [`WindowsOcrEngine`] provides zero-dependency offline Chinese (`zh-Hans`)
//!   and English OCR via built-in `Windows.Media.Ocr` combined with [`table_layout::cluster_words_into_table`].
//! - On other platforms (or when explicitly selected), [`StubOcrEngine`] provides an offline
//!   pipeline placeholder until ONNX / macOS Vision backends are enabled.

pub mod table_layout;

use core_models::{
    FormulaDisplayMode, FormulaDocument, ImageRegion, RecognizedDocument, TableCell, TableDocument,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use table_layout::{PositionedWord, cluster_words_into_table};

/// Recognition mode requested by the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum OcrMode {
    #[default]
    Auto,
    Text,
    Table,
    Formula,
}

/// Runtime options passed to an [`OcrEngine`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OcrOptions {
    pub mode: OcrMode,
    /// BCP-47 language hints (e.g., `["zh-Hans", "en"]`).
    pub languages: Vec<String>,
    pub timeout_ms: Option<u64>,
}

impl Default for OcrOptions {
    fn default() -> Self {
        Self {
            mode: OcrMode::Auto,
            languages: vec!["zh-Hans".to_owned(), "en-US".to_owned()],
            timeout_ms: Some(15_000),
        }
    }
}

/// Capability advertisement for an [`OcrEngine`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct OcrCapabilities {
    pub supports_text: bool,
    pub supports_table: bool,
    pub supports_formula: bool,
    pub requires_network: bool,
}

/// Errors produced during OCR inference or engine initialization.
#[derive(Debug, Error)]
pub enum OcrError {
    #[error("OCR mode {0:?} is not supported by engine '{1}'")]
    UnsupportedMode(OcrMode, &'static str),

    #[error("OCR engine '{0}' is unavailable: {1}")]
    Unavailable(&'static str, String),

    #[error("OCR recognition failed: {0}")]
    RecognitionFailed(String),

    #[error("unexpected recognition output kind: expected {expected}")]
    UnexpectedOutput { expected: &'static str },
}

/// Unified, thread-safe OCR engine trait.
pub trait OcrEngine: Send + Sync {
    /// Stable machine identifier (e.g., `"windows-ocr"`, `"stub"`, `"local-onnx"`).
    fn id(&self) -> &'static str;

    /// Human-readable display name shown in UI settings.
    fn display_name(&self) -> &'static str;

    /// Declares which document types this engine supports.
    fn capabilities(&self) -> OcrCapabilities;

    /// Runs OCR on the provided [`ImageRegion`] and returns a unified [`RecognizedDocument`].
    fn recognize(
        &self,
        image: &ImageRegion,
        options: &OcrOptions,
    ) -> Result<RecognizedDocument, OcrError>;

    /// Convenience helper that requests table recognition and unwraps a [`TableDocument`].
    fn recognize_table(
        &self,
        image: &ImageRegion,
        options: &OcrOptions,
    ) -> Result<TableDocument, OcrError> {
        let mut table_opts = options.clone();
        table_opts.mode = OcrMode::Table;
        match self.recognize(image, &table_opts)? {
            RecognizedDocument::Table(table) => Ok(table),
            _ => Err(OcrError::UnexpectedOutput { expected: "Table" }),
        }
    }

    /// Convenience helper that requests formula recognition and unwraps a [`FormulaDocument`].
    fn recognize_formula(
        &self,
        image: &ImageRegion,
        options: &OcrOptions,
    ) -> Result<FormulaDocument, OcrError> {
        let mut formula_opts = options.clone();
        formula_opts.mode = OcrMode::Formula;
        match self.recognize(image, &formula_opts)? {
            RecognizedDocument::Formula(formula) => Ok(formula),
            _ => Err(OcrError::UnexpectedOutput {
                expected: "Formula",
            }),
        }
    }
}

/// Creates the best available built-in offline [`OcrEngine`] for the current platform.
pub fn default_platform_ocr_engine() -> Box<dyn OcrEngine> {
    #[cfg(target_os = "windows")]
    {
        Box::new(windows_ocr::WindowsOcrEngine::new())
    }

    #[cfg(not(target_os = "windows"))]
    {
        Box::new(StubOcrEngine::new())
    }
}

/// Placeholder OCR engine for offline pipeline testing and non-Windows fallback.
#[derive(Debug, Default, Clone, Copy)]
pub struct StubOcrEngine;

impl StubOcrEngine {
    pub const fn new() -> Self {
        Self
    }
}

impl OcrEngine for StubOcrEngine {
    fn id(&self) -> &'static str {
        "stub"
    }

    fn display_name(&self) -> &'static str {
        "离线占位 OCR 引擎 (Stub)"
    }

    fn capabilities(&self) -> OcrCapabilities {
        OcrCapabilities {
            supports_text: true,
            supports_table: true,
            supports_formula: true,
            requires_network: false,
        }
    }

    fn recognize(
        &self,
        image: &ImageRegion,
        options: &OcrOptions,
    ) -> Result<RecognizedDocument, OcrError> {
        match options.mode {
            OcrMode::Table => {
                let mut table = TableDocument::new(3, 3);
                table.title = Some(format!("截图表格 {}x{}", image.width, image.height));
                table.cells = vec![
                    TableCell::header(0, 0, "字段"),
                    TableCell::header(0, 1, "识别值"),
                    TableCell::header(0, 2, "备注"),
                    TableCell::new(1, 0, "宽度"),
                    TableCell::new(1, 1, format!("{} px", image.width)),
                    TableCell::new(1, 2, "可直接点击单元格编辑"),
                    TableCell::new(2, 0, "高度"),
                    TableCell::new(2, 1, format!("{} px", image.height)),
                    TableCell::new(2, 2, format!("DPI {:.2}x", image.scale_factor)),
                ];
                Ok(RecognizedDocument::Table(table))
            }
            OcrMode::Formula => Ok(RecognizedDocument::Formula(FormulaDocument::from_latex(
                r"\frac{-b \pm \sqrt{b^2 - 4ac}}{2a}",
                FormulaDisplayMode::Block,
            ))),
            OcrMode::Text | OcrMode::Auto => Ok(RecognizedDocument::PlainText(format!(
                "[离线占位 OCR] 已捕获 {}×{} 像素区域（Windows 10/11 将自动使用内置中文 OCR 引擎）",
                image.width, image.height
            ))),
        }
    }
}

// ============================================================================
// Windows 10/11 Built-in Offline OCR (Windows.Media.Ocr, MIT/Apache-2.0)
// ============================================================================
#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
pub mod windows_ocr {
    use core_models::{FormulaDisplayMode, FormulaDocument, ImageRegion, RecognizedDocument};
    use image::imageops::FilterType;
    use tracing::{debug, warn};
    use windows::Globalization::Language;
    use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
    use windows::Media::Ocr::OcrEngine as WinOcrEngine;
    use windows::Storage::Streams::DataWriter;
    use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
    use windows::core::HSTRING;

    use crate::{
        OcrCapabilities, OcrEngine, OcrError, OcrMode, OcrOptions, PositionedWord,
        cluster_words_into_table,
    };

    /// Native Windows 10/11 offline OCR engine backed by `Windows.Media.Ocr`.
    #[derive(Debug, Default, Clone, Copy)]
    pub struct WindowsOcrEngine;

    impl WindowsOcrEngine {
        pub const fn new() -> Self {
            Self
        }

        fn create_win_engine(languages: &[String]) -> Result<WinOcrEngine, OcrError> {
            // Ensure WinRT apartment is initialized on background worker threads.
            let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };

            // 1. Try user-requested BCP-47 languages in priority order.
            for tag in languages {
                let candidates: Vec<&str> = match tag.as_str() {
                    "zh-Hans" | "zh" | "zh-CN" => vec!["zh-Hans-CN", "zh-Hans", "zh-CN"],
                    "zh-Hant" | "zh-TW" => vec!["zh-Hant-TW", "zh-Hant", "zh-HK"],
                    "en" => vec!["en-US", "en-GB", "en"],
                    other => vec![other],
                };
                for cand in candidates {
                    if let Ok(lang) = Language::CreateLanguage(&HSTRING::from(cand))
                        && let Ok(engine) = WinOcrEngine::TryCreateFromLanguage(&lang)
                    {
                        debug!(language = cand, "Created Windows.Media.Ocr engine");
                        return Ok(engine);
                    }
                }
            }

            // 2. Fallback to Windows user profile languages.
            if let Ok(engine) = WinOcrEngine::TryCreateFromUserProfileLanguages() {
                debug!("Created Windows.Media.Ocr engine from user profile languages");
                return Ok(engine);
            }

            // 3. Fallback to any installed OCR recognizer language (preferring zh*, then en*).
            if let Ok(available) = WinOcrEngine::AvailableRecognizerLanguages() {
                let mut langs = Vec::new();
                for lang in available {
                    if let Ok(tag) = lang.LanguageTag() {
                        langs.push((tag.to_string(), lang));
                    }
                }
                langs.sort_by_key(|(tag, _)| {
                    if tag.starts_with("zh") {
                        0
                    } else if tag.starts_with("en") {
                        1
                    } else {
                        2
                    }
                });
                for (tag, lang) in langs {
                    if let Ok(engine) = WinOcrEngine::TryCreateFromLanguage(&lang) {
                        debug!(language = %tag, "Created Windows.Media.Ocr from available languages");
                        return Ok(engine);
                    }
                }
            }

            Err(OcrError::Unavailable(
                "windows-ocr",
                "未检测到 Windows OCR 语言包，请在 Windows「设置 -> 时间和语言 -> 语言」中安装中文或英文语言包".to_owned(),
            ))
        }

        /// Prepares the input image for `Windows.Media.Ocr`:
        /// - Upscales small crops (< 160px) 2x for dramatically higher table/UI text accuracy
        /// - Downscales huge images exceeding `OcrEngine::MaxImageDimension()`
        /// - Converts RGBA8 -> premultiplied BGRA8 `SoftwareBitmap` required by WinRT OCR
        fn image_to_bitmap(image: &ImageRegion) -> Result<(SoftwareBitmap, f32), OcrError> {
            let max_dim = WinOcrEngine::MaxImageDimension().unwrap_or(2600).max(256);
            let mut rgba_img = image
                .to_rgba_image()
                .map_err(|e| OcrError::RecognitionFailed(format!("图像缓冲无效: {e}")))?;

            let (orig_w, orig_h) = rgba_img.dimensions();
            if orig_w == 0 || orig_h == 0 {
                return Err(OcrError::RecognitionFailed("截图区域尺寸为 0".to_owned()));
            }

            let mut scale = 1.0f32;
            if orig_w > max_dim || orig_h > max_dim {
                let ratio = (max_dim as f32 / orig_w as f32).min(max_dim as f32 / orig_h as f32);
                let new_w = ((orig_w as f32) * ratio).floor().max(1.0) as u32;
                let new_h = ((orig_h as f32) * ratio).floor().max(1.0) as u32;
                rgba_img = image::imageops::resize(&rgba_img, new_w, new_h, FilterType::Lanczos3);
                scale = new_w as f32 / orig_w as f32;
            } else if orig_w < 160 || orig_h < 160 {
                let factor = 2u32;
                let new_w = (orig_w * factor).min(max_dim);
                let new_h = (orig_h * factor).min(max_dim);
                rgba_img = image::imageops::resize(&rgba_img, new_w, new_h, FilterType::CatmullRom);
                scale = new_w as f32 / orig_w as f32;
            }

            let (w, h) = rgba_img.dimensions();
            let raw_rgba = rgba_img.into_raw();
            let mut bgra_premul = vec![0u8; raw_rgba.len()];
            for (src, dst) in raw_rgba.chunks_exact(4).zip(bgra_premul.chunks_exact_mut(4)) {
                let a = src[3] as u16;
                let r = ((src[0] as u16 * a + 127) / 255) as u8;
                let g = ((src[1] as u16 * a + 127) / 255) as u8;
                let b = ((src[2] as u16 * a + 127) / 255) as u8;
                dst[0] = b;
                dst[1] = g;
                dst[2] = r;
                dst[3] = src[3];
            }

            let writer = DataWriter::new()
                .map_err(|e| OcrError::RecognitionFailed(format!("DataWriter::new: {e}")))?;
            writer
                .WriteBytes(&bgra_premul)
                .map_err(|e| OcrError::RecognitionFailed(format!("WriteBytes: {e}")))?;
            let buffer = writer
                .DetachBuffer()
                .map_err(|e| OcrError::RecognitionFailed(format!("DetachBuffer: {e}")))?;

            let raw_bitmap = SoftwareBitmap::CreateCopyFromBuffer(
                &buffer,
                BitmapPixelFormat::Bgra8,
                w as i32,
                h as i32,
            )
            .map_err(|e| OcrError::RecognitionFailed(format!("CreateCopyFromBuffer: {e}")))?;

            let bitmap = SoftwareBitmap::ConvertWithAlpha(
                &raw_bitmap,
                BitmapPixelFormat::Bgra8,
                BitmapAlphaMode::Premultiplied,
            )
            .unwrap_or(raw_bitmap);

            Ok((bitmap, scale))
        }
    }

    impl OcrEngine for WindowsOcrEngine {
        fn id(&self) -> &'static str {
            "windows-ocr"
        }

        fn display_name(&self) -> &'static str {
            "Windows 原生离线 OCR（支持中英文）"
        }

        fn capabilities(&self) -> OcrCapabilities {
            OcrCapabilities {
                supports_text: true,
                supports_table: true,
                supports_formula: true,
                requires_network: false,
            }
        }

        fn recognize(
            &self,
            image: &ImageRegion,
            options: &OcrOptions,
        ) -> Result<RecognizedDocument, OcrError> {
            let engine = Self::create_win_engine(&options.languages)?;
            let (bitmap, scale) = Self::image_to_bitmap(image)?;
            let async_op = engine
                .RecognizeAsync(&bitmap)
                .map_err(|e| OcrError::RecognitionFailed(format!("RecognizeAsync: {e}")))?;
            let result = async_op
                .join()
                .map_err(|e| OcrError::RecognitionFailed(format!("RecognizeAsync join: {e}")))?;

            let inv_scale = if scale > 0.01 { 1.0 / scale } else { 1.0 };
            let mut lines_text = Vec::new();
            let mut words_positioned = Vec::new();

            if let Ok(lines) = result.Lines() {
                for line in lines {
                    if let Ok(text) = line.Text() {
                        lines_text.push(text.to_string());
                    }
                    if let Ok(words) = line.Words() {
                        for word in words {
                            if let (Ok(text), Ok(rect)) = (word.Text(), word.BoundingRect()) {
                                words_positioned.push(PositionedWord {
                                    text: text.to_string(),
                                    x: rect.X * inv_scale,
                                    y: rect.Y * inv_scale,
                                    width: rect.Width * inv_scale,
                                    height: rect.Height * inv_scale,
                                });
                            }
                        }
                    }
                }
            }

            if words_positioned.is_empty() && lines_text.is_empty() {
                warn!(
                    width = image.width,
                    height = image.height,
                    "Windows.Media.Ocr returned empty result"
                );
            }

            match options.mode {
                OcrMode::Table => {
                    if words_positioned.is_empty() {
                        return Err(OcrError::RecognitionFailed(
                            "未在选区内识别到文字内容，请框选清晰的表格文字区域后重试".to_owned(),
                        ));
                    }
                    let table = cluster_words_into_table(
                        &words_positioned,
                        Some(format!("表格 {}x{}", image.width, image.height)),
                    );
                    Ok(RecognizedDocument::Table(table))
                }
                OcrMode::Formula => {
                    let joined = lines_text.join(" ").trim().to_owned();
                    let latex = if joined.is_empty() {
                        r"\text{未检测到公式，请手动编辑}".to_owned()
                    } else {
                        joined
                    };
                    Ok(RecognizedDocument::Formula(FormulaDocument::from_latex(
                        latex,
                        FormulaDisplayMode::Block,
                    )))
                }
                OcrMode::Text | OcrMode::Auto => {
                    let text = if lines_text.is_empty() {
                        result.Text().map(|s| s.to_string()).unwrap_or_default()
                    } else {
                        lines_text.join("\n")
                    };
                    if text.trim().is_empty() {
                        return Err(OcrError::RecognitionFailed(
                            "未在选区内识别到文字，请确认选区包含清晰文字".to_owned(),
                        ));
                    }
                    Ok(RecognizedDocument::PlainText(text))
                }
            }
        }
    }
}
