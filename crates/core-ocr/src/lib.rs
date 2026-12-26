//! Unified OCR trait definitions for plain text, table structure, and math formula recognition.
//!
//! - On **Windows 10/11**, [`windows_ocr::WindowsOcrEngine`] combines a high-accuracy screen-capture
//!   preprocessing pipeline ([`preprocess::preprocess_for_ocr`]: 3x upscaling, Rec.709 grayscale,
//!   dark-mode auto-inversion, contrast stretching, unsharp masking, and 32px white quiet-zone padding)
//!   with **dual-pass bilingual (`zh-Hans` + `en-US`) spatial fusion** so serial codes like `SOMX000938`
//!   and characters like `X` are never corrupted into `SOM×佣0938` or `*`.
//! - Across platforms, [`OpenAiVisionOcrEngine`] optionally connects to local Ollama (`qwen2.5vl`)
//!   or cloud OpenAI-compatible vision APIs for near-100% accuracy on complex tables and LaTeX formulas.

pub mod preprocess;
pub mod table_layout;
pub mod vision_http;

use core_models::{
    FormulaDisplayMode, FormulaDocument, ImageRegion, RecognizedDocument, TableCell, TableDocument,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use preprocess::{PreprocessedOcrImage, preprocess_for_ocr};
pub use table_layout::{
    PositionedWord, cluster_words_into_table, is_likely_table, merge_bilingual_words,
    try_cluster_words_into_table, words_to_plain_text,
};
pub use vision_http::{
    DASHSCOPE_COMPATIBLE_ENDPOINT, OpenAiVisionOcrEngine, VisionApiConfig, VisionPreset,
    parse_markdown_table,
};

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
    /// BCP-47 language hints (e.g., `["zh-Hans", "en-US"]`).
    pub languages: Vec<String>,
    /// Enables screen-OCR preprocessing (3x upscaling, grayscale, dark auto-invert, sharpen, padding).
    pub enhance_image: bool,
    pub timeout_ms: Option<u64>,
}

impl Default for OcrOptions {
    fn default() -> Self {
        Self {
            mode: OcrMode::Auto,
            languages: vec!["zh-Hans".to_owned(), "en-US".to_owned()],
            enhance_image: true,
            timeout_ms: Some(30_000),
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

    #[error("未检测到有效表格结构：{0}")]
    NotATable(String),

    #[error("unexpected recognition output kind: expected {expected}")]
    UnexpectedOutput { expected: &'static str },
}

/// Unified, thread-safe OCR engine trait.
pub trait OcrEngine: Send + Sync {
    /// Stable machine identifier (e.g., `"windows-ocr"`, `"openai-vision"`, `"stub"`).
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
                    TableCell::header(0, 0, "编号"),
                    TableCell::header(0, 1, "识别值"),
                    TableCell::header(0, 2, "备注"),
                    TableCell::new(1, 0, "SOMX000938"),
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
                "[离线占位 OCR] 已捕获 {}×{} 像素区域（Windows 10/11 将自动使用增强双语本地 OCR）",
                image.width, image.height
            ))),
        }
    }
}

// ============================================================================
// Windows 10/11 Enhanced Offline OCR (Windows.Media.Ocr + Dual-Pass Fusion)
// ============================================================================
#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
pub mod windows_ocr {
    use core_models::{FormulaDisplayMode, FormulaDocument, ImageRegion, RecognizedDocument};
    use tracing::{debug, warn};
    use windows::Globalization::Language;
    use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
    use windows::Media::Ocr::OcrEngine as WinOcrEngine;
    use windows::Storage::Streams::DataWriter;
    use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
    use windows::core::HSTRING;

    use crate::{
        OcrCapabilities, OcrEngine, OcrError, OcrMode, OcrOptions, PositionedWord,
        PreprocessedOcrImage, merge_bilingual_words, preprocess_for_ocr,
        try_cluster_words_into_table, words_to_plain_text,
    };

    /// Native Windows 10/11 offline OCR engine enhanced with screen preprocessing
    /// and dual-pass `zh-Hans` + `en-US` spatial consensus fusion.
    #[derive(Debug, Default, Clone, Copy)]
    pub struct WindowsOcrEngine;

    impl WindowsOcrEngine {
        pub const fn new() -> Self {
            Self
        }

        fn try_create_for_tags(candidates: &[&str]) -> Option<WinOcrEngine> {
            for &cand in candidates {
                if let Ok(lang) = Language::CreateLanguage(&HSTRING::from(cand))
                    && let Ok(engine) = WinOcrEngine::TryCreateFromLanguage(&lang)
                {
                    debug!(language = cand, "Created Windows.Media.Ocr engine");
                    return Some(engine);
                }
            }
            None
        }

        fn create_fallback_engine() -> Result<WinOcrEngine, OcrError> {
            if let Ok(engine) = WinOcrEngine::TryCreateFromUserProfileLanguages() {
                return Ok(engine);
            }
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
                for (_, lang) in langs {
                    if let Ok(engine) = WinOcrEngine::TryCreateFromLanguage(&lang) {
                        return Ok(engine);
                    }
                }
            }
            Err(OcrError::Unavailable(
                "windows-ocr",
                "未检测到 Windows OCR 语言包，请在 Windows「设置 -> 时间和语言 -> 语言」中安装中文或英文语言包".to_owned(),
            ))
        }

        fn prep_to_bitmap(prep: &PreprocessedOcrImage) -> Result<SoftwareBitmap, OcrError> {
            let writer = DataWriter::new()
                .map_err(|e| OcrError::RecognitionFailed(format!("DataWriter::new: {e}")))?;
            writer
                .WriteBytes(&prep.bgra_premul)
                .map_err(|e| OcrError::RecognitionFailed(format!("WriteBytes: {e}")))?;
            let buffer = writer
                .DetachBuffer()
                .map_err(|e| OcrError::RecognitionFailed(format!("DetachBuffer: {e}")))?;

            let raw_bitmap = SoftwareBitmap::CreateCopyFromBuffer(
                &buffer,
                BitmapPixelFormat::Bgra8,
                prep.width as i32,
                prep.height as i32,
            )
            .map_err(|e| OcrError::RecognitionFailed(format!("CreateCopyFromBuffer: {e}")))?;

            Ok(SoftwareBitmap::ConvertWithAlpha(
                &raw_bitmap,
                BitmapPixelFormat::Bgra8,
                BitmapAlphaMode::Premultiplied,
            )
            .unwrap_or(raw_bitmap))
        }

        fn run_single_pass(
            engine: &WinOcrEngine,
            bitmap: &SoftwareBitmap,
            prep: &PreprocessedOcrImage,
        ) -> Result<Vec<PositionedWord>, OcrError> {
            let async_op = engine
                .RecognizeAsync(bitmap)
                .map_err(|e| OcrError::RecognitionFailed(format!("RecognizeAsync: {e}")))?;
            let result = async_op
                .join()
                .map_err(|e| OcrError::RecognitionFailed(format!("RecognizeAsync join: {e}")))?;

            let mut words = Vec::new();
            if let Ok(lines) = result.Lines() {
                for line in lines {
                    if let Ok(line_words) = line.Words() {
                        for word in line_words {
                            if let (Ok(text), Ok(rect)) = (word.Text(), word.BoundingRect()) {
                                let (x, y, width, height) = prep.map_rect_to_original(
                                    rect.X,
                                    rect.Y,
                                    rect.Width,
                                    rect.Height,
                                );
                                words.push(PositionedWord {
                                    text: text.to_string(),
                                    x,
                                    y,
                                    width,
                                    height,
                                });
                            }
                        }
                    }
                }
            }
            Ok(words)
        }
    }

    impl OcrEngine for WindowsOcrEngine {
        fn id(&self) -> &'static str {
            "windows-ocr"
        }

        fn display_name(&self) -> &'static str {
            "Windows 本地增强 OCR（3×锐化 + 中英双语融合）"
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
            let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };

            let max_dim = WinOcrEngine::MaxImageDimension().unwrap_or(2600).max(256);
            let prep = preprocess_for_ocr(image, max_dim, options.enhance_image)
                .map_err(|e| OcrError::RecognitionFailed(format!("图像预处理失败: {e}")))?;
            debug!(
                orig_w = image.width,
                orig_h = image.height,
                prep_w = prep.width,
                prep_h = prep.height,
                scale = prep.scale,
                inverted = prep.inverted,
                "Prepared screenshot bitmap for Windows.Media.Ocr"
            );

            let bitmap = Self::prep_to_bitmap(&prep)?;

            let wants_zh = options.languages.iter().any(|l| l.starts_with("zh"));
            let wants_en = options.languages.iter().any(|l| l.starts_with("en"));

            // Dual-pass bilingual consensus when both zh and en are requested:
            // `zh-Hans` captures Chinese text, while `en-US` cleanly captures ASCII serial codes
            // (e.g., `SOMX000938`) and standalone letters (`X`) without CJK hallucinations.
            let fused_words = if wants_zh && wants_en {
                let zh_engine = Self::try_create_for_tags(&["zh-Hans-CN", "zh-Hans", "zh-CN"]);
                let en_engine = Self::try_create_for_tags(&["en-US", "en-GB", "en"]);
                match (zh_engine, en_engine) {
                    (Some(zh), Some(en)) => {
                        let zh_words = Self::run_single_pass(&zh, &bitmap, &prep)?;
                        let en_words = Self::run_single_pass(&en, &bitmap, &prep)?;
                        merge_bilingual_words(&zh_words, &en_words)
                    }
                    (Some(zh), None) => Self::run_single_pass(&zh, &bitmap, &prep)?,
                    (None, Some(en)) => Self::run_single_pass(&en, &bitmap, &prep)?,
                    (None, None) => {
                        let fallback = Self::create_fallback_engine()?;
                        Self::run_single_pass(&fallback, &bitmap, &prep)?
                    }
                }
            } else if wants_en && !wants_zh {
                let engine = Self::try_create_for_tags(&["en-US", "en-GB", "en"])
                    .map(Ok)
                    .unwrap_or_else(Self::create_fallback_engine)?;
                Self::run_single_pass(&engine, &bitmap, &prep)?
            } else if wants_zh {
                let engine = Self::try_create_for_tags(&["zh-Hans-CN", "zh-Hans", "zh-CN"])
                    .map(Ok)
                    .unwrap_or_else(Self::create_fallback_engine)?;
                Self::run_single_pass(&engine, &bitmap, &prep)?
            } else {
                let fallback = Self::create_fallback_engine()?;
                Self::run_single_pass(&fallback, &bitmap, &prep)?
            };

            if fused_words.is_empty() {
                warn!(
                    width = image.width,
                    height = image.height,
                    "Windows.Media.Ocr returned empty result"
                );
            }

            match options.mode {
                OcrMode::Table => {
                    if fused_words.is_empty() {
                        return Err(OcrError::NotATable(
                            "未在选区内识别到文字，已跳过表格识别".to_owned(),
                        ));
                    }
                    let Some(table) = try_cluster_words_into_table(
                        &fused_words,
                        Some(format!("表格 {}x{}", image.width, image.height)),
                    ) else {
                        return Err(OcrError::NotATable(
                            "当前截图未检测到多行多列的表格结构，已跳过表格识别".to_owned(),
                        ));
                    };
                    Ok(RecognizedDocument::Table(table))
                }
                OcrMode::Formula => {
                    let joined = words_to_plain_text(&fused_words)
                        .replace('\n', " ")
                        .trim()
                        .to_owned();
                    let latex = if joined.is_empty() {
                        r"\text{未检测到公式，请手动编辑或切换高精度视觉模型}".to_owned()
                    } else {
                        joined
                    };
                    Ok(RecognizedDocument::Formula(FormulaDocument::from_latex(
                        latex,
                        FormulaDisplayMode::Block,
                    )))
                }
                OcrMode::Text | OcrMode::Auto => {
                    let text = words_to_plain_text(&fused_words);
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
