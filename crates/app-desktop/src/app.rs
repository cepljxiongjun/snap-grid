use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use core_export::{ExportFormat, ExportPayload};
use core_models::{
    FormulaDisplayMode, ImageRegion, MonitorDescriptor, RecognizedDocument,
};
use core_ocr::{OcrMode, OcrOptions, VisionApiConfig, VisionPreset};
use egui::{
    Align, Color32, ColorImage, CornerRadius, FontId, Frame, Layout, Margin, Pos2, Rect, RichText,
    Sense, Shadow, Stroke, StrokeKind, TextureHandle, TextureOptions, Ui, Vec2,
};
use tracing::info;

use crate::config::AppConfig;
use crate::fonts;
use crate::hotkey::{HotkeyAction, HotkeyManager, create_platform_hotkeys};
use crate::overlay::{OverlayOutcome, OverlaySession};
use crate::pin::{PinAction, PinManager};
use crate::tray::{TrayAction, TrayHost, create_platform_tray};
use crate::worker::{BackgroundWorker, WorkerCommand, WorkerEvent};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AppTab {
    Workspace,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResultViewTab {
    Edit,
    Preview,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StatusTone {
    Ok,
    Busy,
    Notice,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OcrLangPreset {
    ZhAndEn,
    EnOnly,
    ZhOnly,
}

impl OcrLangPreset {
    fn label(self) -> &'static str {
        match self {
            Self::ZhAndEn => "中英双语融合（推荐）",
            Self::EnOnly => "仅英文与编号 (en-US)",
            Self::ZhOnly => "仅简体中文 (zh-Hans)",
        }
    }

    fn tags(self) -> Vec<String> {
        match self {
            Self::ZhAndEn => vec!["zh-Hans".to_owned(), "en-US".to_owned()],
            Self::EnOnly => vec!["en-US".to_owned()],
            Self::ZhOnly => vec!["zh-Hans".to_owned()],
        }
    }
}

/// Apple macOS HIG semantic palette (supports both Apple Light and Apple Dark).
#[derive(Clone, Copy)]
struct ApplePalette {
    dark: bool,
    bg: Color32,
    header_bg: Color32,
    card: Color32,
    surface: Color32,
    track: Color32,
    border: Color32,
    border_strong: Color32,
    text: Color32,
    text_sub: Color32,
    text_muted: Color32,
    accent: Color32,
    accent_soft: Color32,
    green: Color32,
    orange: Color32,
    orange_bg: Color32,
    orange_border: Color32,
    red: Color32,
    card_shadow: Color32,
    thumb_shadow: Color32,
}

impl ApplePalette {
    fn for_mode(dark: bool) -> Self {
        if !dark {
            // Apple macOS Light (Sonoma / Sequoia HIG)
            Self {
                dark: false,
                bg: Color32::from_rgb(245, 245, 247),
                header_bg: Color32::from_rgb(251, 251, 253),
                card: Color32::WHITE,
                surface: Color32::from_rgb(242, 242, 247),
                track: Color32::from_rgb(232, 232, 237),
                border: Color32::from_rgb(229, 229, 234),
                border_strong: Color32::from_rgb(209, 209, 214),
                text: Color32::from_rgb(29, 29, 31),
                text_sub: Color32::from_rgb(110, 110, 115),
                text_muted: Color32::from_rgb(142, 142, 147),
                accent: Color32::from_rgb(0, 122, 255),
                accent_soft: Color32::from_rgb(232, 242, 255),
                green: Color32::from_rgb(36, 138, 61),
                orange: Color32::from_rgb(178, 80, 0),
                orange_bg: Color32::from_rgb(255, 247, 235),
                orange_border: Color32::from_rgb(255, 214, 153),
                red: Color32::from_rgb(255, 59, 48),
                card_shadow: Color32::from_rgba_unmultiplied(0, 0, 0, 12),
                thumb_shadow: Color32::from_rgba_unmultiplied(0, 0, 0, 22),
            }
        } else {
            // Apple macOS Dark (Sonoma / Sequoia HIG)
            Self {
                dark: true,
                bg: Color32::from_rgb(28, 28, 30),
                header_bg: Color32::from_rgb(36, 36, 38),
                card: Color32::from_rgb(44, 44, 46),
                surface: Color32::from_rgb(31, 31, 33),
                track: Color32::from_rgb(24, 24, 26),
                border: Color32::from_rgb(56, 56, 58),
                border_strong: Color32::from_rgb(72, 72, 74),
                text: Color32::from_rgb(245, 245, 247),
                text_sub: Color32::from_rgb(152, 152, 157),
                text_muted: Color32::from_rgb(142, 142, 147),
                accent: Color32::from_rgb(10, 132, 255),
                accent_soft: Color32::from_rgba_unmultiplied(10, 132, 255, 46),
                green: Color32::from_rgb(48, 209, 88),
                orange: Color32::from_rgb(255, 159, 10),
                orange_bg: Color32::from_rgba_unmultiplied(255, 159, 10, 32),
                orange_border: Color32::from_rgba_unmultiplied(255, 159, 10, 96),
                red: Color32::from_rgb(255, 69, 58),
                card_shadow: Color32::from_rgba_unmultiplied(0, 0, 0, 48),
                thumb_shadow: Color32::from_rgba_unmultiplied(0, 0, 0, 64),
            }
        }
    }

    fn clear_color(self) -> [f32; 4] {
        [
            self.bg.r() as f32 / 255.0,
            self.bg.g() as f32 / 255.0,
            self.bg.b() as f32 / 255.0,
            1.0,
        ]
    }
}

fn apply_apple_theme(ctx: &egui::Context, dark: bool) {
    let pal = ApplePalette::for_mode(dark);
    let mut visuals = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };

    visuals.override_text_color = Some(pal.text);
    visuals.panel_fill = pal.bg;
    visuals.window_fill = pal.card;
    visuals.extreme_bg_color = if dark {
        Color32::from_rgb(24, 24, 26)
    } else {
        Color32::WHITE
    };
    visuals.faint_bg_color = pal.surface;
    visuals.window_corner_radius = CornerRadius::same(12);
    visuals.menu_corner_radius = CornerRadius::same(10);
    visuals.window_stroke = Stroke::new(1.0, pal.border);

    visuals.selection.bg_fill = pal.accent;
    visuals.selection.stroke = Stroke::new(1.0, Color32::WHITE);

    visuals.widgets.noninteractive.bg_fill = pal.card;
    visuals.widgets.noninteractive.weak_bg_fill = pal.surface;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, pal.border);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, pal.text);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(8);

    visuals.widgets.inactive.bg_fill = if dark {
        Color32::from_rgb(58, 58, 60)
    } else {
        Color32::WHITE
    };
    visuals.widgets.inactive.weak_bg_fill = pal.surface;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, pal.border_strong);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, pal.text);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(8);

    visuals.widgets.hovered.bg_fill = if dark {
        Color32::from_rgb(72, 72, 74)
    } else {
        Color32::from_rgb(242, 242, 247)
    };
    visuals.widgets.hovered.weak_bg_fill = pal.surface;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, pal.accent);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, pal.text);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(8);

    visuals.widgets.active.bg_fill = pal.accent_soft;
    visuals.widgets.active.bg_stroke = Stroke::new(1.2, pal.accent);
    visuals.widgets.active.fg_stroke = Stroke::new(1.2, pal.accent);
    visuals.widgets.active.corner_radius = CornerRadius::same(8);

    ctx.set_visuals(visuals);

    let mut style = (*ctx.global_style()).clone();
    style.spacing.item_spacing = Vec2::new(8.0, 8.0);
    style.spacing.button_padding = Vec2::new(11.0, 5.5);
    style.spacing.interact_size.y = 28.0;
    ctx.set_global_style(style);
}

/// Main `eframe` application state for `snap-grid`.
pub struct SnapGridApp {
    worker: BackgroundWorker,
    tray: Box<dyn TrayHost>,
    hotkeys: Box<dyn HotkeyManager>,
    monitors: Vec<MonitorDescriptor>,
    last_capture: Option<ImageRegion>,
    last_capture_texture: Option<TextureHandle>,
    last_document: Option<RecognizedDocument>,
    table_skipped_reason: Option<String>,
    last_export_format: Option<ExportFormat>,
    last_export_preview: String,
    active_tab: AppTab,
    result_view_tab: ResultViewTab,
    dark_mode: bool,
    ocr_lang_preset: OcrLangPreset,
    ocr_enhance_image: bool,
    use_vision_api: bool,
    vision_config: VisionApiConfig,
    show_api_key: bool,
    overlay_session: OverlaySession,
    pin_manager: PinManager,
    pending_cjk_font: fonts::PendingCjkFont,
    cjk_font_loaded: bool,
    status_line: String,
    status_tone: StatusTone,
    process_start: std::time::Instant,
    frames_rendered: u32,
    bench_startup: bool,
    bench_capture: bool,
    bench_capture_dispatched: bool,
}

impl SnapGridApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        process_start: std::time::Instant,
        mut pending_cjk_font: fonts::PendingCjkFont,
    ) -> Self {
        let wgpu_ready_ms = process_start.elapsed().as_millis();

        let t_cfg = std::time::Instant::now();
        let saved = AppConfig::load();
        let cfg_ms = t_cfg.elapsed().as_millis();

        apply_apple_theme(&cc.egui_ctx, saved.dark_mode);

        // CJK font bytes were prefetched in parallel with winit/wgpu init; install immediately
        // if ready (with a brief 25 ms grace window so Frame 1 renders Chinese without flicker).
        let t_font = std::time::Instant::now();
        let cjk_font_loaded = pending_cjk_font.poll_install(&cc.egui_ctx, 25);
        let font_ms = t_font.elapsed().as_millis();

        let t_worker = std::time::Instant::now();
        let worker = BackgroundWorker::spawn(cc.egui_ctx.clone());
        let capture_trigger = worker.capture_trigger();
        let worker_ms = t_worker.elapsed().as_millis();

        let t_tray = std::time::Instant::now();
        let tray = create_platform_tray(cc.egui_ctx.clone(), capture_trigger.clone());
        let tray_ms = t_tray.elapsed().as_millis();

        let t_hk = std::time::Instant::now();
        let hotkeys = create_platform_hotkeys(cc.egui_ctx.clone(), capture_trigger);
        let hotkey_ms = t_hk.elapsed().as_millis();

        info!(
            wgpu_ready_ms,
            font_ms,
            cjk_font_loaded,
            cfg_ms,
            worker_ms,
            tray_ms,
            hotkey_ms,
            total_init_ms = process_start.elapsed().as_millis(),
            "Startup breakdown before frame 1"
        );

        let bench_startup = std::env::var_os("SNAPGRID_BENCH_STARTUP").is_some();
        let bench_capture = std::env::var_os("SNAPGRID_BENCH_CAPTURE").is_some();

        Self {
            worker,
            tray,
            hotkeys,
            monitors: Vec::new(),
            last_capture: None,
            last_capture_texture: None,
            last_document: None,
            table_skipped_reason: None,
            last_export_format: None,
            last_export_preview: String::new(),
            active_tab: AppTab::Workspace,
            result_view_tab: ResultViewTab::Edit,
            dark_mode: saved.dark_mode,
            ocr_lang_preset: OcrLangPreset::ZhAndEn,
            ocr_enhance_image: saved.ocr_enhance_image,
            use_vision_api: saved.use_vision_api,
            vision_config: saved.vision_config,
            show_api_key: false,
            overlay_session: OverlaySession::new(),
            pin_manager: PinManager::new(),
            pending_cjk_font,
            cjk_font_loaded,
            status_line: "就绪 · 按 Ctrl+Shift+A 随时截屏，或按 Ctrl+V 粘贴剪贴板图片".to_owned(),
            status_tone: StatusTone::Ok,
            process_start,
            frames_rendered: 0,
            bench_startup,
            bench_capture,
            bench_capture_dispatched: false,
        }
    }

    fn set_status(&mut self, tone: StatusTone, msg: impl Into<String>) {
        self.status_tone = tone;
        self.status_line = msg.into();
    }

    fn save_config(&mut self, quiet: bool) {
        let cfg = AppConfig {
            use_vision_api: self.use_vision_api,
            ocr_enhance_image: self.ocr_enhance_image,
            dark_mode: self.dark_mode,
            vision_config: self.vision_config.clone(),
        };
        match cfg.save() {
            Ok(path) => {
                if !quiet {
                    self.set_status(StatusTone::Ok, format!("配置已保存至 {}", path.display()));
                }
            }
            Err(err) => {
                self.set_status(StatusTone::Error, format!("保存配置失败：{err}"));
            }
        }
    }

    fn toggle_theme(&mut self, ctx: &egui::Context, dark: bool) {
        if self.dark_mode != dark {
            self.dark_mode = dark;
            apply_apple_theme(ctx, dark);
            self.save_config(true);
        }
    }

    fn active_engine_short_label(&self) -> String {
        if self.use_vision_api {
            let model = self.vision_config.model.trim();
            if model.is_empty() {
                "通义千问 Vision".to_owned()
            } else {
                format!("通义千问 · {model}")
            }
        } else {
            "本地双语增强 OCR".to_owned()
        }
    }

    fn set_last_capture(&mut self, ctx: &egui::Context, region: ImageRegion) {
        let color_image = ColorImage::from_rgba_premultiplied(
            [region.width as usize, region.height as usize],
            &region.rgba,
        );
        self.last_capture_texture = Some(ctx.load_texture(
            "last_capture_preview",
            color_image,
            TextureOptions::LINEAR,
        ));
        self.last_capture = Some(region);
        self.table_skipped_reason = None;
    }

    fn default_save_path(subdir_preferred: &str, ext: &str) -> PathBuf {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let filename = format!("snap-grid-{ts}.{ext}");
        let base_dir = std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from)
            .map(|home| {
                let preferred = home.join(subdir_preferred);
                if preferred.is_dir() {
                    preferred
                } else {
                    let desktop = home.join("Desktop");
                    if desktop.is_dir() { desktop } else { home }
                }
            })
            .unwrap_or_else(|| PathBuf::from("."));
        base_dir.join(filename)
    }

    fn drain_events(&mut self, ctx: &egui::Context) {
        while let Some(event) = self.worker.try_recv() {
            match event {
                WorkerEvent::MonitorsListed(monitors) => {
                    self.monitors = monitors;
                }
                WorkerEvent::Captured(region) => {
                    self.set_status(
                        StatusTone::Ok,
                        format!(
                            "已获取 {} × {} px 截图（DPI {:.0}%）",
                            region.width,
                            region.height,
                            region.scale_factor * 100.0
                        ),
                    );
                    self.set_last_capture(ctx, region);
                    self.active_tab = AppTab::Workspace;
                }
                WorkerEvent::OverlaySnapshotReady(prepared) => {
                    let count = prepared.monitors.len();
                    let capture_ms = prepared.capture_ms;
                    self.overlay_session
                        .open_with_prepared_snapshot(ctx, prepared);
                    self.set_status(
                        StatusTone::Ok,
                        format!("已冻结 {count} 台显示器（抓帧 {capture_ms}ms）"),
                    );
                }
                WorkerEvent::ClipboardCopied(msg) => {
                    self.set_status(StatusTone::Ok, msg);
                }
                WorkerEvent::PngSaved(path) => {
                    self.set_status(StatusTone::Ok, format!("图片已保存至 {}", path.display()));
                }
                WorkerEvent::XlsxSaved(path) => {
                    self.set_status(
                        StatusTone::Ok,
                        format!("Excel (.xlsx) 已导出至 {}", path.display()),
                    );
                }
                WorkerEvent::OcrCompleted {
                    engine_name,
                    document,
                } => {
                    let default_fmt = match &document {
                        RecognizedDocument::Formula(_) => ExportFormat::Latex,
                        _ => ExportFormat::Markdown,
                    };
                    self.worker.send(WorkerCommand::ExportDocument {
                        document: document.clone(),
                        format: default_fmt,
                    });
                    self.table_skipped_reason = None;
                    self.last_document = Some(document);
                    self.result_view_tab = ResultViewTab::Edit;
                    self.active_tab = AppTab::Workspace;
                    self.set_status(StatusTone::Ok, format!("识别完成（{engine_name}）"));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
                WorkerEvent::OcrTableSkipped {
                    engine_name,
                    reason,
                } => {
                    self.table_skipped_reason = Some(reason.clone());
                    self.last_document = None;
                    self.last_export_preview.clear();
                    self.active_tab = AppTab::Workspace;
                    self.set_status(
                        StatusTone::Notice,
                        format!("已跳过表格识别（{engine_name}）：{reason}"),
                    );
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
                WorkerEvent::ExportCompleted { format, payload } => {
                    self.last_export_format = Some(format);
                    self.last_export_preview = match payload {
                        ExportPayload::Text(text) => text,
                        ExportPayload::Binary(bytes) => {
                            format!("[{} 二进制数据：{} 字节]", export_format_label(format), bytes.len())
                        }
                    };
                    self.set_status(
                        StatusTone::Ok,
                        format!("已生成 {} 导出内容", export_format_label(format)),
                    );
                }
                WorkerEvent::Error(err) => {
                    self.set_status(StatusTone::Error, err);
                }
            }
        }

        while let Ok(action) = self.tray.receiver().try_recv() {
            info!(?action, "收到系统托盘动作");
            match action {
                TrayAction::StartRegionCapture => {
                    self.worker.send(WorkerCommand::CaptureAllForOverlay);
                }
                TrayAction::ToggleMainWindow => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                    self.set_status(StatusTone::Ok, "已恢复主窗口");
                }
                TrayAction::OpenSettings => {
                    self.active_tab = AppTab::Settings;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
                TrayAction::Quit => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }

        while let Ok(action) = self.hotkeys.receiver().try_recv() {
            info!(?action, "收到全局快捷键动作");
            match action {
                HotkeyAction::CaptureRegion => {
                    self.worker.send(WorkerCommand::CaptureAllForOverlay);
                }
                HotkeyAction::CaptureTableOcr => self.trigger_ocr(OcrMode::Table),
                HotkeyAction::CaptureFormulaOcr => self.trigger_ocr(OcrMode::Formula),
                HotkeyAction::ToggleLastPin => {
                    if let Some(region) = self.last_capture.clone() {
                        let id = self.pin_manager.add_pin(region);
                        self.set_status(StatusTone::Ok, format!("已置顶贴图 #{id}"));
                    } else {
                        self.set_status(StatusTone::Notice, "请先截取或粘贴图片后再贴图");
                    }
                }
            }
        }
    }

    fn handle_overlay_outcome(&mut self, ctx: &egui::Context, outcome: OverlayOutcome) {
        match outcome {
            OverlayOutcome::None => {}
            OverlayOutcome::Cancelled => {
                self.set_status(StatusTone::Ok, "已取消截屏");
            }
            OverlayOutcome::Copy(region) => {
                self.worker.send(WorkerCommand::CopyImage(region.clone()));
                self.set_last_capture(ctx, region);
            }
            OverlayOutcome::Pin(region) => {
                let id = self.pin_manager.add_pin(region.clone());
                self.set_last_capture(ctx, region);
                self.set_status(
                    StatusTone::Ok,
                    format!("已置顶贴图 #{id}（滚轮缩放，Ctrl+滚轮调透明度）"),
                );
            }
            OverlayOutcome::SavePng(region) => {
                let path = Self::default_save_path("Pictures", "png");
                self.worker.send(WorkerCommand::SavePng {
                    image: region.clone(),
                    path,
                });
                self.set_last_capture(ctx, region);
            }
            OverlayOutcome::RunOcr { image, mode } => {
                self.set_last_capture(ctx, image.clone());
                self.dispatch_ocr(image, mode);
            }
        }
    }

    fn handle_pin_actions(&mut self, actions: Vec<PinAction>) {
        for action in actions {
            match action {
                PinAction::CopyImage(region) => {
                    self.worker.send(WorkerCommand::CopyImage(region));
                }
                PinAction::SavePng(region) => {
                    let path = Self::default_save_path("Pictures", "png");
                    self.worker.send(WorkerCommand::SavePng {
                        image: region,
                        path,
                    });
                }
                PinAction::RunOcr { image, mode } => {
                    self.dispatch_ocr(image, mode);
                }
            }
        }
    }

    fn dispatch_ocr(&mut self, image: ImageRegion, mode: OcrMode) {
        let options = OcrOptions {
            mode,
            languages: self.ocr_lang_preset.tags(),
            enhance_image: self.ocr_enhance_image,
            ..OcrOptions::default()
        };
        let vision_config = if self.use_vision_api {
            Some(self.vision_config.clone())
        } else {
            None
        };
        self.table_skipped_reason = None;
        self.worker.send(WorkerCommand::RunOcr {
            image,
            options,
            vision_config,
        });
        self.set_status(StatusTone::Busy, format!("正在执行{}...", ocr_mode_label(mode)));
    }

    fn trigger_ocr(&mut self, mode: OcrMode) {
        let Some(image) = self.last_capture.clone() else {
            self.set_status(StatusTone::Notice, "请先截屏或按 Ctrl+V 粘贴图片后再识别");
            return;
        };
        self.dispatch_ocr(image, mode);
    }

    fn trigger_export(&mut self, format: ExportFormat) {
        if let Some(doc) = self.last_document.clone() {
            self.worker.send(WorkerCommand::ExportDocument {
                document: doc,
                format,
            });
        } else {
            self.set_status(StatusTone::Notice, "请先执行文字、表格或公式识别后再导出");
        }
    }

    fn render_header(&mut self, ui: &mut Ui, ctx: &egui::Context, pal: ApplePalette) {
        let frame = Frame::NONE
            .fill(pal.header_bg)
            .inner_margin(Margin::symmetric(18, 10))
            .stroke(Stroke::new(1.0, pal.border));

        egui::Panel::top("apple_header")
            .frame(frame)
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    // Left: Apple squircle app icon + brand + Segmented Control
                    paint_apple_app_icon(ui, pal);
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new("SnapGrid")
                            .size(15.5)
                            .strong()
                            .color(pal.text),
                    );
                    apple_pill_badge(ui, pal, "v0.3.5", pal.surface, pal.text_muted);

                    ui.add_space(14.0);
                    apple_segmented_control(
                        ui,
                        pal,
                        &[(AppTab::Workspace, "工作台"), (AppTab::Settings, "设置")],
                        &mut self.active_tab,
                    );

                    // Right: Primary Apple Blue CTA + subtle toolbar actions + Light/Dark toggle
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;

                        let theme_label = if self.dark_mode { "浅色" } else { "深色" };
                        if apple_secondary_button(ui, pal, theme_label, true)
                            .on_hover_text("切换浅色 / 深色外观")
                            .clicked()
                        {
                            self.toggle_theme(ctx, !self.dark_mode);
                        }

                        if self.pin_manager.count() > 0
                            && apple_secondary_button(
                                ui,
                                pal,
                                &format!("关闭贴图 ({})", self.pin_manager.count()),
                                true,
                            )
                            .clicked()
                        {
                            self.pin_manager.close_all();
                        }

                        if apple_secondary_button(ui, pal, "截主屏", true).clicked() {
                            self.worker.send(WorkerCommand::CapturePrimary);
                            self.set_status(StatusTone::Busy, "正在捕获主显示器...");
                        }

                        if apple_secondary_button(ui, pal, "粘贴  Ctrl+V", true).clicked() {
                            self.worker.send(WorkerCommand::PasteImageFromClipboard);
                            self.set_status(StatusTone::Busy, "正在从剪贴板读取图片...");
                        }

                        if apple_primary_button(ui, pal, "冻结截屏  Ctrl+Shift+A").clicked() {
                            self.worker.send(WorkerCommand::CaptureAllForOverlay);
                            self.set_status(StatusTone::Busy, "正在冻结屏幕...");
                        }
                    });
                });
            });
    }

    fn render_footer(&self, ui: &mut Ui, pal: ApplePalette) {
        let frame = Frame::NONE
            .fill(pal.header_bg)
            .inner_margin(Margin::symmetric(18, 6))
            .stroke(Stroke::new(1.0, pal.border));

        egui::Panel::bottom("apple_footer")
            .frame(frame)
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let dot_color = match self.status_tone {
                        StatusTone::Ok => pal.green,
                        StatusTone::Busy => pal.accent,
                        StatusTone::Notice => pal.orange,
                        StatusTone::Error => pal.red,
                    };
                    let (dot_rect, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                    ui.painter().circle_filled(dot_rect.center(), 3.5, dot_color);
                    ui.label(RichText::new(&self.status_line).size(12.0).color(pal.text_sub));

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 12.0;
                        let hk_text = if self.hotkeys.is_native_active() {
                            "全局热键已启用"
                        } else {
                            "热键模拟模式"
                        };
                        let tray_text = if self.tray.is_active() {
                            "托盘已就绪"
                        } else {
                            "无托盘环境"
                        };
                        ui.label(RichText::new(hk_text).size(11.5).color(pal.text_muted));
                        ui.label(RichText::new("·").size(11.5).color(pal.border_strong));
                        ui.label(RichText::new(tray_text).size(11.5).color(pal.text_muted));
                        if !self.cjk_font_loaded {
                            ui.label(RichText::new("·").size(11.5).color(pal.border_strong));
                            ui.label(RichText::new("系统默认字体").size(11.5).color(pal.text_muted));
                        }
                    });
                });
            });
    }

    fn render_workspace(&mut self, ui: &mut Ui, ctx: &egui::Context, pal: ApplePalette) {
        let avail = ui.available_size();
        let gutter = 14.0;
        let left_w = ((avail.x - gutter) * 0.45).clamp(320.0, 560.0);
        let right_w = (avail.x - gutter - left_w).max(340.0);
        let card_h = (avail.y - 4.0).max(360.0);

        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gutter;

            // Left Sheet: Capture Preview Stage
            ui.allocate_ui_with_layout(
                Vec2::new(left_w, card_h),
                Layout::top_down(Align::LEFT),
                |ui| {
                    apple_card_frame(pal, Margin::ZERO).show(ui, |ui| {
                        ui.set_min_size(Vec2::new(left_w - 2.0, card_h - 2.0));
                        self.render_capture_card(ui, ctx, pal);
                    });
                },
            );

            // Right Sheet: Recognition & Export Studio
            ui.allocate_ui_with_layout(
                Vec2::new(right_w, card_h),
                Layout::top_down(Align::LEFT),
                |ui| {
                    apple_card_frame(pal, Margin::ZERO).show(ui, |ui| {
                        ui.set_min_size(Vec2::new(right_w - 2.0, card_h - 2.0));
                        self.render_result_card(ui, pal);
                    });
                },
            );
        });
    }

    fn render_capture_card(&mut self, ui: &mut Ui, ctx: &egui::Context, pal: ApplePalette) {
        // Card Header
        Frame::NONE
            .inner_margin(Margin::symmetric(16, 12))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("截图预览").size(14.0).strong().color(pal.text));
                    if let Some(region) = &self.last_capture {
                        apple_pill_badge(
                            ui,
                            pal,
                            &format!(
                                "{} × {} · {:.0}%",
                                region.width,
                                region.height,
                                region.scale_factor * 100.0
                            ),
                            pal.surface,
                            pal.text_sub,
                        );
                    }

                    let has_capture = self.last_capture.is_some();
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        if apple_secondary_button(ui, pal, "存储", has_capture).clicked()
                            && let Some(region) = self.last_capture.clone()
                        {
                            let path = Self::default_save_path("Pictures", "png");
                            self.worker.send(WorkerCommand::SavePng { image: region, path });
                        }
                        if apple_secondary_button(ui, pal, "贴图", has_capture).clicked()
                            && let Some(region) = self.last_capture.clone()
                        {
                            let id = self.pin_manager.add_pin(region);
                            self.set_status(StatusTone::Ok, format!("已置顶贴图 #{id}"));
                        }
                        if apple_secondary_button(ui, pal, "拷贝", has_capture).clicked()
                            && let Some(region) = self.last_capture.clone()
                        {
                            self.worker.send(WorkerCommand::CopyImage(region));
                        }
                    });
                });
            });

        hairline_divider(ui, pal);

        // Preview Stage (occupies remaining height minus docked bottom OCR bar)
        let stage_h = (ui.available_height() - 56.0).max(180.0);
        Frame::NONE
            .inner_margin(Margin::same(14))
            .show(ui, |ui| {
                Frame::NONE
                    .fill(pal.surface)
                    .corner_radius(CornerRadius::same(10))
                    .stroke(Stroke::new(1.0, pal.border))
                    .inner_margin(Margin::same(14))
                    .show(ui, |ui| {
                        let inner_h = (stage_h - 56.0).max(150.0);
                        ui.set_min_size(Vec2::new(ui.available_width(), inner_h));

                        if let (Some(region), Some(tex)) =
                            (&self.last_capture, &self.last_capture_texture)
                        {
                            let max_w = ui.available_width().max(120.0);
                            let max_h = inner_h.max(140.0);
                            let aspect = region.width as f32 / region.height.max(1) as f32;
                            let mut draw_w = max_w;
                            let mut draw_h = draw_w / aspect;
                            if draw_h > max_h {
                                draw_h = max_h;
                                draw_w = draw_h * aspect;
                            }
                            ui.with_layout(
                                Layout::centered_and_justified(egui::Direction::TopDown),
                                |ui| {
                                    ui.image((tex.id(), Vec2::new(draw_w, draw_h)));
                                },
                            );
                        } else {
                            ui.vertical_centered(|ui| {
                                ui.add_space((inner_h * 0.22).max(16.0));
                                paint_empty_viewfinder_icon(ui, pal);
                                ui.add_space(10.0);
                                ui.label(
                                    RichText::new("开始你的截屏或识别")
                                        .size(15.0)
                                        .strong()
                                        .color(pal.text),
                                );
                                ui.add_space(4.0);
                                ui.label(
                                    RichText::new("按 Ctrl+Shift+A 冻结框选，或按 Ctrl+V 粘贴剪贴板图片")
                                        .size(12.5)
                                        .color(pal.text_sub),
                                );
                                ui.add_space(14.0);
                                ui.horizontal(|ui| {
                                    let btn_row_w = 210.0;
                                    let pad = ((ui.available_width() - btn_row_w) * 0.5).max(0.0);
                                    ui.add_space(pad);
                                    if apple_primary_button(ui, pal, "立即截屏").clicked() {
                                        self.worker.send(WorkerCommand::CaptureAllForOverlay);
                                        self.set_status(StatusTone::Busy, "正在冻结屏幕...");
                                    }
                                    if apple_secondary_button(ui, pal, "演示标注画布", true).clicked() {
                                        self.overlay_session.open_synthetic_demo(ctx);
                                        ctx.request_repaint();
                                        self.set_status(
                                            StatusTone::Ok,
                                            "已打开离线演示画布（可体验框选、序号与强隐私马赛克）",
                                        );
                                    }
                                });
                            });
                        }
                    });
            });

        // Bottom Docked Quick OCR Action Bar
        hairline_divider(ui, pal);
        Frame::NONE
            .fill(pal.header_bg)
            .inner_margin(Margin::symmetric(14, 10))
            .corner_radius(CornerRadius {
                nw: 0,
                ne: 0,
                sw: 12,
                se: 12,
            })
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let engine_chip = self.active_engine_short_label();
                    if apple_accent_chip_button(ui, pal, &engine_chip)
                        .on_hover_text("点击切换 OCR 引擎或配置通义千问 API")
                        .clicked()
                    {
                        self.active_tab = AppTab::Settings;
                    }

                    let has_capture = self.last_capture.is_some();
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        if apple_secondary_button(ui, pal, "公式识别", has_capture).clicked() {
                            self.trigger_ocr(OcrMode::Formula);
                        }
                        if apple_primary_button_enabled(ui, pal, "表格识别", has_capture).clicked()
                        {
                            self.trigger_ocr(OcrMode::Table);
                        }
                        if apple_secondary_button(ui, pal, "文字识别", has_capture).clicked() {
                            self.trigger_ocr(OcrMode::Text);
                        }
                    });
                });
            });
    }

    fn render_result_card(&mut self, ui: &mut Ui, pal: ApplePalette) {
        let mut save_xlsx_table = None;
        let is_table = matches!(self.last_document, Some(RecognizedDocument::Table(_)));

        // Card Header
        Frame::NONE
            .inner_margin(Margin::symmetric(16, 10))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("识别与导出").size(14.0).strong().color(pal.text));
                    ui.add_space(6.0);
                    apple_segmented_control(
                        ui,
                        pal,
                        &[
                            (ResultViewTab::Edit, "校对编辑"),
                            (ResultViewTab::Preview, "导出预览"),
                        ],
                        &mut self.result_view_tab,
                    );

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        if is_table {
                            if apple_green_button(ui, pal, "导出 .xlsx").clicked()
                                && let Some(RecognizedDocument::Table(t)) = &self.last_document
                            {
                                save_xlsx_table = Some(t.clone());
                            }
                            if apple_secondary_button(ui, pal, "+ 列", true).clicked()
                                && let Some(RecognizedDocument::Table(t)) =
                                    self.last_document.as_mut()
                            {
                                t.add_col();
                            }
                            if apple_secondary_button(ui, pal, "+ 行", true).clicked()
                                && let Some(RecognizedDocument::Table(t)) =
                                    self.last_document.as_mut()
                            {
                                t.add_row();
                            }
                        }
                    });
                });
            });

        hairline_divider(ui, pal);

        // Card Body
        let body_h = (ui.available_height() - 56.0).max(180.0);
        Frame::NONE
            .inner_margin(Margin::same(16))
            .show(ui, |ui| {
                ui.set_min_size(Vec2::new(ui.available_width(), (body_h - 32.0).max(160.0)));

                if let Some(reason) = self.table_skipped_reason.clone() {
                    // Clean Apple Orange/Amber Non-Table Skipped Callout
                    ui.add_space(28.0);
                    Frame::NONE
                        .fill(pal.orange_bg)
                        .stroke(Stroke::new(1.0, pal.orange_border))
                        .corner_radius(CornerRadius::same(12))
                        .inner_margin(Margin::same(20))
                        .show(ui, |ui| {
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    RichText::new("未检测到表格结构，已自动跳过表格识别")
                                        .size(14.5)
                                        .strong()
                                        .color(pal.orange),
                                );
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new(format!(
                                        "{reason}。普通文字、代码或单行截图不会被强行拼凑为残缺表格。"
                                    ))
                                    .size(12.5)
                                    .color(pal.text_sub),
                                );
                                ui.add_space(14.0);
                                ui.horizontal(|ui| {
                                    let pad = ((ui.available_width() - 220.0) * 0.5).max(0.0);
                                    ui.add_space(pad);
                                    if apple_primary_button(ui, pal, "改用「文字识别」").clicked() {
                                        self.trigger_ocr(OcrMode::Text);
                                    }
                                    if apple_secondary_button(ui, pal, "重新截屏", true).clicked() {
                                        self.worker.send(WorkerCommand::CaptureAllForOverlay);
                                    }
                                });
                            });
                        });
                } else if self.result_view_tab == ResultViewTab::Preview {
                    if self.last_export_preview.is_empty() {
                        ui.vertical_centered(|ui| {
                            ui.add_space(48.0);
                            ui.label(
                                RichText::new("暂无导出预览，请先完成识别或点击下方格式切换")
                                    .size(13.0)
                                    .color(pal.text_muted),
                            );
                        });
                    } else {
                        Frame::NONE
                            .fill(pal.surface)
                            .stroke(Stroke::new(1.0, pal.border))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::same(12))
                            .show(ui, |ui| {
                                egui::ScrollArea::vertical()
                                    .id_salt("apple_export_preview_scroll")
                                    .max_height((body_h - 68.0).max(140.0))
                                    .show(ui, |ui| {
                                        ui.add(
                                            egui::TextEdit::multiline(&mut self.last_export_preview)
                                                .font(FontId::monospace(12.5))
                                                .desired_width(f32::INFINITY)
                                                .frame(Frame::NONE),
                                        );
                                    });
                            });
                    }
                } else {
                    match self.last_document.as_mut() {
                        Some(RecognizedDocument::Table(table)) => {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(format!(
                                        "表格校对 · {} 行 × {} 列（点击单元格直接编辑）",
                                        table.rows, table.cols
                                    ))
                                    .size(12.5)
                                    .color(pal.text_sub),
                                );
                            });
                            ui.add_space(6.0);
                            egui::ScrollArea::both()
                                .id_salt("apple_table_proofread_scroll")
                                .max_height((body_h - 72.0).max(150.0))
                                .show(ui, |ui| {
                                    egui::Grid::new("apple_table_proofread_grid")
                                        .striped(true)
                                        .spacing([6.0, 6.0])
                                        .show(ui, |ui| {
                                            for r in 0..table.rows {
                                                for c in 0..table.cols {
                                                    let cell_text = table.cell_text_mut(r, c);
                                                    let mut edit = egui::TextEdit::singleline(cell_text)
                                                        .desired_width(116.0);
                                                    if r == 0 {
                                                        edit = edit.font(FontId::proportional(13.0));
                                                    }
                                                    ui.add(edit);
                                                }
                                                ui.end_row();
                                            }
                                        });
                                });
                        }
                        Some(RecognizedDocument::Formula(formula)) => {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new("LaTeX 公式校对")
                                        .size(13.0)
                                        .strong()
                                        .color(pal.text),
                                );
                                ui.add_space(8.0);
                                let prev = formula.display_mode;
                                apple_segmented_control(
                                    ui,
                                    pal,
                                    &[
                                        (FormulaDisplayMode::Block, "块级 ($$)"),
                                        (FormulaDisplayMode::Inline, "行内 ($)"),
                                    ],
                                    &mut formula.display_mode,
                                );
                                if formula.display_mode != prev {
                                    formula.mathml = None;
                                }
                            });
                            ui.add_space(8.0);
                            let resp = ui.add(
                                egui::TextEdit::multiline(&mut formula.latex)
                                    .desired_rows(7)
                                    .desired_width(f32::INFINITY)
                                    .code_editor(),
                            );
                            if resp.changed() {
                                formula.mathml = None;
                                formula.typst = None;
                            }
                        }
                        Some(RecognizedDocument::PlainText(text)) => {
                            ui.label(
                                RichText::new(format!("识别文本校对 · {} 字符", text.chars().count()))
                                    .size(12.5)
                                    .color(pal.text_sub),
                            );
                            ui.add_space(6.0);
                            egui::ScrollArea::vertical()
                                .id_salt("apple_text_proofread_scroll")
                                .max_height((body_h - 72.0).max(150.0))
                                .show(ui, |ui| {
                                    ui.add(
                                        egui::TextEdit::multiline(text)
                                            .desired_rows(10)
                                            .desired_width(f32::INFINITY),
                                    );
                                });
                        }
                        Some(RecognizedDocument::Mixed(blocks)) => {
                            ui.label(
                                RichText::new(format!("混合文档：包含 {} 个识别块", blocks.len()))
                                    .size(13.0)
                                    .color(pal.text_sub),
                            );
                        }
                        None => {
                            ui.add_space(12.0);
                            ui.label(
                                RichText::new("工作流指南")
                                    .size(12.0)
                                    .strong()
                                    .color(pal.text_muted),
                            );
                            ui.add_space(8.0);
                            apple_feature_row(
                                ui,
                                pal,
                                "表格",
                                "智能表格识别与 Excel 导出",
                                "自动识别是否包含表格，非表格截图自动跳过；支持单元格校对与 .xlsx 导出",
                            );
                            ui.add_space(8.0);
                            apple_feature_row(
                                ui,
                                pal,
                                "公式",
                                "数学公式一键转 LaTeX / Word MathML",
                                "识别结果可直接粘贴至 Word 公式编辑器、Markdown 或 Typst",
                            );
                            ui.add_space(8.0);
                            apple_feature_row(
                                ui,
                                pal,
                                "标注",
                                "强隐私马赛克 · 矢量序号 · 多屏贴图",
                                "截屏浮条支持实时不透明像素化马赛克，彻底遮挡底层敏感字符",
                            );
                        }
                    }
                }
            });

        if let Some(table) = save_xlsx_table {
            let path = Self::default_save_path("Documents", "xlsx");
            self.worker.send(WorkerCommand::SaveXlsx { table, path });
        }

        // Bottom Docked Export Format Strip
        hairline_divider(ui, pal);
        Frame::NONE
            .fill(pal.header_bg)
            .inner_margin(Margin::symmetric(14, 10))
            .corner_radius(CornerRadius {
                nw: 0,
                ne: 0,
                sw: 12,
                se: 12,
            })
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    for (fmt, label) in [
                        (ExportFormat::Markdown, "Markdown"),
                        (ExportFormat::Html, "HTML"),
                        (ExportFormat::Latex, "LaTeX"),
                        (ExportFormat::MathMl, "Word MathML"),
                        (ExportFormat::Typst, "Typst"),
                    ] {
                        let active = self.last_export_format == Some(fmt);
                        if apple_format_pill(ui, pal, label, active).clicked() {
                            self.result_view_tab = ResultViewTab::Preview;
                            self.trigger_export(fmt);
                        }
                    }

                    let has_text = !self.last_export_preview.is_empty();
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let copy_label = self
                            .last_export_format
                            .map(|f| format!("拷贝 {}", export_format_label(f)))
                            .unwrap_or_else(|| "拷贝结果".to_owned());
                        if apple_primary_button_enabled(ui, pal, &copy_label, has_text).clicked() {
                            if self.last_export_format == Some(ExportFormat::Html) {
                                self.worker.send(WorkerCommand::CopyHtml {
                                    html: self.last_export_preview.clone(),
                                    alt_text: self.last_export_preview.clone(),
                                });
                            } else {
                                self.worker
                                    .send(WorkerCommand::CopyText(self.last_export_preview.clone()));
                            }
                        }
                    });
                });
            });
    }

    fn render_settings(&mut self, ui: &mut Ui, ctx: &egui::Context, pal: ApplePalette) {
        egui::ScrollArea::vertical()
            .id_salt("apple_settings_scroll")
            .show(ui, |ui| {
                let max_w = 760.0_f32.min(ui.available_width());
                let side_pad = ((ui.available_width() - max_w) * 0.5).max(0.0);

                ui.horizontal(|ui| {
                    ui.add_space(side_pad);
                    ui.allocate_ui_with_layout(
                        Vec2::new(max_w, ui.available_height()),
                        Layout::top_down(Align::LEFT),
                        |ui| {
                            ui.spacing_mut().item_spacing.y = 14.0;

                            // Section 1: OCR Engine (macOS System Settings grouped sheet)
                            apple_settings_section_header(
                                ui,
                                pal,
                                "OCR 识别引擎",
                                "支持本地离线双语增强 OCR 与阿里云百炼通义千问 Qwen-VL 视觉模型",
                            );
                            apple_card_frame(pal, Margin::same(16)).show(ui, |ui| {
                                ui.set_min_width(max_w - 34.0);
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new("当前引擎").size(13.5).color(pal.text),
                                    );
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        apple_segmented_control(
                                            ui,
                                            pal,
                                            &[
                                                (false, "本地双语增强 OCR"),
                                                (true, "通义千问 Qwen-VL / API"),
                                            ],
                                            &mut self.use_vision_api,
                                        );
                                    });
                                });

                                ui.add_space(8.0);
                                hairline_divider(ui, pal);
                                ui.add_space(8.0);

                                if !self.use_vision_api {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(
                                            RichText::new("识别语言").size(13.0).color(pal.text_sub),
                                        );
                                        ui.add_space(8.0);
                                        for preset in [
                                            OcrLangPreset::ZhAndEn,
                                            OcrLangPreset::EnOnly,
                                            OcrLangPreset::ZhOnly,
                                        ] {
                                            let active = self.ocr_lang_preset == preset;
                                            if apple_format_pill(ui, pal, preset.label(), active)
                                                .clicked()
                                            {
                                                self.ocr_lang_preset = preset;
                                            }
                                        }
                                    });
                                    ui.add_space(6.0);
                                    ui.checkbox(
                                        &mut self.ocr_enhance_image,
                                        "开启图像增强预处理（3× 放大 / 深色反转 / 去色边锐化，大幅提升编号与小字准确率）",
                                    );
                                } else {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(
                                            RichText::new("快捷预设").size(13.0).color(pal.text_sub),
                                        );
                                        ui.add_space(6.0);
                                        for preset in VisionPreset::ALL {
                                            let selected = self.vision_config.model
                                                == preset.model()
                                                && self.vision_config.endpoint == preset.endpoint();
                                            if apple_format_pill(ui, pal, preset.label(), selected)
                                                .clicked()
                                            {
                                                self.vision_config.apply_preset(preset);
                                            }
                                        }
                                    });

                                    ui.add_space(10.0);
                                    egui::Grid::new("apple_vision_settings_grid")
                                        .num_columns(2)
                                        .spacing([12.0, 8.0])
                                        .show(ui, |ui| {
                                            ui.label(
                                                RichText::new("接口地址").size(13.0).color(pal.text_sub),
                                            );
                                            ui.add(
                                                egui::TextEdit::singleline(
                                                    &mut self.vision_config.endpoint,
                                                )
                                                .desired_width(540.0),
                                            );
                                            ui.end_row();

                                            ui.label(
                                                RichText::new("模型名称").size(13.0).color(pal.text_sub),
                                            );
                                            ui.add(
                                                egui::TextEdit::singleline(
                                                    &mut self.vision_config.model,
                                                )
                                                .desired_width(280.0),
                                            );
                                            ui.end_row();

                                            ui.label(
                                                RichText::new("API Key").size(13.0).color(pal.text_sub),
                                            );
                                            ui.horizontal(|ui| {
                                                ui.add(
                                                    egui::TextEdit::singleline(
                                                        &mut self.vision_config.api_key,
                                                    )
                                                    .password(!self.show_api_key)
                                                    .hint_text("支持 Ctrl+V 粘贴 DashScope sk-...（Ollama 可留空）")
                                                    .desired_width(360.0),
                                                );
                                                if apple_secondary_button(
                                                    ui,
                                                    pal,
                                                    if self.show_api_key { "隐藏" } else { "显示" },
                                                    true,
                                                )
                                                .clicked()
                                                {
                                                    self.show_api_key = !self.show_api_key;
                                                }
                                            });
                                            ui.end_row();
                                        });
                                }

                                ui.add_space(10.0);
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if apple_primary_button(ui, pal, "保存配置").clicked() {
                                        self.save_config(false);
                                    }
                                    ui.label(
                                        RichText::new(format!(
                                            "配置文件：{}",
                                            AppConfig::config_path().display()
                                        ))
                                        .size(11.5)
                                        .color(pal.text_muted),
                                    );
                                });
                            });

                            // Section 2: Appearance & Global Shortcuts (2-column macOS cards)
                            ui.columns(2, |cols| {
                                // Left: Shortcuts + Appearance
                                apple_settings_section_header(
                                    &mut cols[0],
                                    pal,
                                    "外观与全局快捷键",
                                    "随时在任意应用上触发截屏或识别",
                                );
                                apple_card_frame(pal, Margin::same(14)).show(&mut cols[0], |ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new("界面外观").size(13.0).color(pal.text));
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            let mut dark = self.dark_mode;
                                            apple_segmented_control(
                                                ui,
                                                pal,
                                                &[(false, "浅色"), (true, "深色")],
                                                &mut dark,
                                            );
                                            if dark != self.dark_mode {
                                                self.toggle_theme(ctx, dark);
                                            }
                                        });
                                    });
                                    ui.add_space(6.0);
                                    hairline_divider(ui, pal);
                                    ui.add_space(6.0);
                                    for binding in self.hotkeys.bindings() {
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new(hotkey_action_label(binding.action))
                                                    .size(13.0)
                                                    .color(pal.text),
                                            );
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    apple_keycap(ui, pal, &binding.shortcut);
                                                },
                                            );
                                        });
                                        ui.add_space(2.0);
                                    }
                                });

                                // Right: Displays & System Integration
                                apple_settings_section_header(
                                    &mut cols[1],
                                    pal,
                                    "显示器与系统集成",
                                    "多屏 HiDPI 坐标与原生抓屏状态",
                                );
                                apple_card_frame(pal, Margin::same(14)).show(&mut cols[1], |ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(format!(
                                                "已连接显示器（{}）",
                                                self.monitors.len()
                                            ))
                                            .size(13.0)
                                            .strong()
                                            .color(pal.text),
                                        );
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            if apple_secondary_button(ui, pal, "刷新", true).clicked() {
                                                self.worker.send(WorkerCommand::ListMonitors);
                                            }
                                        });
                                    });
                                    ui.add_space(6.0);
                                    if self.monitors.is_empty() {
                                        ui.label(
                                            RichText::new("暂未检测到显示器，点击「刷新」重试")
                                                .size(12.0)
                                                .color(pal.text_muted),
                                        );
                                    } else {
                                        for m in &self.monitors {
                                            Frame::NONE
                                                .fill(pal.surface)
                                                .corner_radius(CornerRadius::same(8))
                                                .inner_margin(Margin::symmetric(10, 7))
                                                .show(ui, |ui| {
                                                    ui.horizontal(|ui| {
                                                        ui.vertical(|ui| {
                                                            ui.spacing_mut().item_spacing.y = 1.0;
                                                            ui.label(
                                                                RichText::new(&m.name)
                                                                    .size(12.5)
                                                                    .strong()
                                                                    .color(pal.text),
                                                            );
                                                            ui.label(
                                                                RichText::new(format!(
                                                                    "{} × {} px · 缩放 {:.0}%",
                                                                    m.bounds.width,
                                                                    m.bounds.height,
                                                                    m.safe_scale_factor() * 100.0
                                                                ))
                                                                .size(11.5)
                                                                .color(pal.text_sub),
                                                            );
                                                        });
                                                        if m.is_primary {
                                                            ui.with_layout(
                                                                Layout::right_to_left(Align::Center),
                                                                |ui| {
                                                                    apple_pill_badge(
                                                                        ui,
                                                                        pal,
                                                                        "主屏",
                                                                        pal.accent_soft,
                                                                        pal.accent,
                                                                    );
                                                                },
                                                            );
                                                        }
                                                    });
                                                });
                                            ui.add_space(4.0);
                                        }
                                    }
                                    ui.add_space(4.0);
                                    hairline_divider(ui, pal);
                                    ui.add_space(4.0);
                                    ui.label(
                                        RichText::new(format!(
                                            "本地引擎：{}",
                                            self.worker.ocr_engine_name()
                                        ))
                                        .size(11.5)
                                        .color(pal.text_muted),
                                    );
                                });
                            });
                        },
                    );
                });
            });
    }
}

fn ocr_mode_label(mode: OcrMode) -> &'static str {
    match mode {
        OcrMode::Auto => "智能识别",
        OcrMode::Text => "文字识别",
        OcrMode::Table => "表格识别",
        OcrMode::Formula => "公式识别",
    }
}

fn export_format_label(format: ExportFormat) -> &'static str {
    match format {
        ExportFormat::Markdown => "Markdown",
        ExportFormat::Html => "HTML",
        ExportFormat::Xlsx => "Excel (.xlsx)",
        ExportFormat::Latex => "LaTeX",
        ExportFormat::MathMl => "Word MathML",
        ExportFormat::Typst => "Typst",
    }
}

fn hotkey_action_label(action: HotkeyAction) -> &'static str {
    match action {
        HotkeyAction::CaptureRegion => "冻结截屏",
        HotkeyAction::CaptureTableOcr => "表格识别",
        HotkeyAction::CaptureFormulaOcr => "公式识别",
        HotkeyAction::ToggleLastPin => "置顶贴图",
    }
}

// ============================================================================
// Apple macOS HIG Pure-Vector & Styled Widget Primitives
// ============================================================================

fn apple_card_frame(pal: ApplePalette, margin: Margin) -> Frame {
    Frame::NONE
        .fill(pal.card)
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(margin)
        .shadow(Shadow {
            offset: [0, 2],
            blur: 10,
            spread: 0,
            color: pal.card_shadow,
        })
}

fn hairline_divider(ui: &mut Ui, pal: ApplePalette) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::ZERO, pal.border);
}

fn apple_settings_section_header(ui: &mut Ui, pal: ApplePalette, title: &str, subtitle: &str) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.label(RichText::new(title).size(14.5).strong().color(pal.text));
        ui.label(RichText::new(subtitle).size(12.0).color(pal.text_sub));
    });
}

fn apple_pill_badge(ui: &mut Ui, _pal: ApplePalette, text: &str, bg: Color32, fg: Color32) {
    Frame::NONE
        .fill(bg)
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(8, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(11.0).color(fg));
        });
}

fn apple_keycap(ui: &mut Ui, pal: ApplePalette, shortcut: &str) {
    Frame::NONE
        .fill(pal.surface)
        .stroke(Stroke::new(1.0, pal.border_strong))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(8, 2))
        .show(ui, |ui| {
            ui.label(
                RichText::new(shortcut)
                    .font(FontId::monospace(11.5))
                    .color(pal.text_sub),
            );
        });
}

fn apple_segmented_control<T: Copy + PartialEq>(
    ui: &mut Ui,
    pal: ApplePalette,
    items: &[(T, &str)],
    current: &mut T,
) {
    Frame::NONE
        .fill(pal.track)
        .corner_radius(CornerRadius::same(9))
        .inner_margin(Margin::same(2))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for &(val, label) in items {
                    let active = *current == val;
                    let fill = if active { pal.card } else { Color32::TRANSPARENT };
                    let text_color = if active { pal.text } else { pal.text_sub };
                    let mut frame = Frame::NONE
                        .fill(fill)
                        .corner_radius(CornerRadius::same(7))
                        .inner_margin(Margin::symmetric(12, 4));
                    if active {
                        frame = frame.shadow(Shadow {
                            offset: [0, 1],
                            blur: 4,
                            spread: 0,
                            color: pal.thumb_shadow,
                        });
                    }
                    let resp = frame
                        .show(ui, |ui| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(label).size(12.5).color(text_color),
                                )
                                .selectable(false),
                            )
                        })
                        .response
                        .interact(Sense::click())
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    if resp.clicked() {
                        *current = val;
                    }
                }
            });
        });
}

fn apple_primary_button(ui: &mut Ui, pal: ApplePalette, label: &str) -> egui::Response {
    apple_primary_button_enabled(ui, pal, label, true)
}

fn apple_primary_button_enabled(
    ui: &mut Ui,
    pal: ApplePalette,
    label: &str,
    enabled: bool,
) -> egui::Response {
    let fill = if enabled {
        pal.accent
    } else if pal.dark {
        Color32::from_rgb(58, 58, 60)
    } else {
        Color32::from_rgb(209, 209, 214)
    };
    let fg = if enabled {
        Color32::WHITE
    } else {
        pal.text_muted
    };
    let btn = egui::Button::new(RichText::new(label).size(12.5).color(fg))
        .fill(fill)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(8));
    ui.add_enabled(enabled, btn)
        .on_hover_cursor(if enabled {
            egui::CursorIcon::PointingHand
        } else {
            egui::CursorIcon::Default
        })
}

fn apple_green_button(ui: &mut Ui, pal: ApplePalette, label: &str) -> egui::Response {
    let btn = egui::Button::new(RichText::new(label).size(12.5).color(Color32::WHITE))
        .fill(pal.green)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(8));
    ui.add(btn).on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn apple_secondary_button(
    ui: &mut Ui,
    pal: ApplePalette,
    label: &str,
    enabled: bool,
) -> egui::Response {
    let fill = if pal.dark {
        Color32::from_rgb(56, 56, 58)
    } else {
        Color32::WHITE
    };
    let fg = if enabled { pal.text } else { pal.text_muted };
    let btn = egui::Button::new(RichText::new(label).size(12.5).color(fg))
        .fill(fill)
        .stroke(Stroke::new(1.0, pal.border_strong))
        .corner_radius(CornerRadius::same(8));
    ui.add_enabled(enabled, btn)
        .on_hover_cursor(if enabled {
            egui::CursorIcon::PointingHand
        } else {
            egui::CursorIcon::Default
        })
}

fn apple_accent_chip_button(ui: &mut Ui, pal: ApplePalette, label: &str) -> egui::Response {
    let btn = egui::Button::new(RichText::new(label).size(12.0).color(pal.accent))
        .fill(pal.accent_soft)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(12));
    ui.add(btn).on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn apple_format_pill(
    ui: &mut Ui,
    pal: ApplePalette,
    label: &str,
    active: bool,
) -> egui::Response {
    let fill = if active {
        pal.accent_soft
    } else {
        Color32::TRANSPARENT
    };
    let fg = if active { pal.accent } else { pal.text_sub };
    let stroke = if active {
        Stroke::new(1.0, pal.accent)
    } else {
        Stroke::new(1.0, pal.border)
    };
    let btn = egui::Button::new(RichText::new(label).size(12.0).color(fg))
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(14));
    ui.add(btn).on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn apple_feature_row(
    ui: &mut Ui,
    pal: ApplePalette,
    badge: &str,
    title: &str,
    desc: &str,
) {
    Frame::NONE
        .fill(pal.surface)
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                apple_pill_badge(ui, pal, badge, pal.accent_soft, pal.accent);
                ui.add_space(4.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(RichText::new(title).size(13.0).strong().color(pal.text));
                    ui.label(RichText::new(desc).size(12.0).color(pal.text_sub));
                });
            });
        });
}

fn paint_apple_app_icon(ui: &mut Ui, pal: ApplePalette) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(7), pal.accent);
    let inner = rect.shrink(5.5);
    let stroke = Stroke::new(1.4, Color32::WHITE);
    p.rect_stroke(inner, CornerRadius::same(2), stroke, StrokeKind::Middle);
    let mid_x = inner.center().x;
    let mid_y = inner.center().y;
    let grid_stroke = Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 200));
    p.line_segment(
        [Pos2::new(mid_x, inner.min.y), Pos2::new(mid_x, inner.max.y)],
        grid_stroke,
    );
    p.line_segment(
        [Pos2::new(inner.min.x, mid_y), Pos2::new(inner.max.x, mid_y)],
        grid_stroke,
    );
}

fn paint_empty_viewfinder_icon(ui: &mut Ui, pal: ApplePalette) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(52.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(14), pal.accent_soft);
    let c = rect.center();
    let r = 13.0;
    let arm = 5.5;
    let s = Stroke::new(2.0, pal.accent);
    let corners = [
        (Pos2::new(c.x - r, c.y - r), Vec2::new(arm, 0.0), Vec2::new(0.0, arm)),
        (Pos2::new(c.x + r, c.y - r), Vec2::new(-arm, 0.0), Vec2::new(0.0, arm)),
        (Pos2::new(c.x - r, c.y + r), Vec2::new(arm, 0.0), Vec2::new(0.0, -arm)),
        (Pos2::new(c.x + r, c.y + r), Vec2::new(-arm, 0.0), Vec2::new(0.0, -arm)),
    ];
    for (pt, dx, dy) in corners {
        p.line_segment([pt, pt + dx], s);
        p.line_segment([pt, pt + dy], s);
    }
    p.rect_stroke(
        Rect::from_center_size(c, Vec2::splat(11.0)),
        CornerRadius::same(2),
        Stroke::new(1.6, pal.accent),
        StrokeKind::Middle,
    );
}

impl eframe::App for SnapGridApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        ApplePalette::for_mode(self.dark_mode).clear_color()
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // When the main window is minimized or hidden, eframe 0.38 skips `ui()` and calls
        // `logic()` only. Drain background/hotkey/tray events here so Ctrl+Shift+A or tray
        // capture immediately opens the frozen overlay viewport.
        self.drain_events(ctx);
        if self.overlay_session.is_active() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.request_repaint();
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.pending_cjk_font.is_pending() {
            self.cjk_font_loaded = self.pending_cjk_font.poll_install(&ctx, 0);
            if self.pending_cjk_font.is_pending() {
                ctx.request_repaint();
            }
        }
        self.drain_events(&ctx);

        // When the fullscreen frozen overlay is active, skip laying out and repainting the
        // main window on every pointer movement so selection & annotation stay silky-smooth.
        if self.overlay_session.is_active() {
            let overlay_outcome = self.overlay_session.show(&ctx);
            let closed = !matches!(overlay_outcome, OverlayOutcome::None);
            self.handle_overlay_outcome(&ctx, overlay_outcome);
            if closed {
                ctx.request_repaint();
            }

            if self.bench_capture {
                if self.overlay_session.overlay_frames() >= 2 {
                    if let Some(triggered_at) = self.overlay_session.triggered_at() {
                        info!(
                            trigger_to_overlay_frame2_ms = triggered_at.elapsed().as_millis(),
                            "Capture benchmark complete; exiting"
                        );
                    }
                    self.overlay_session.close();
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                } else {
                    ctx.request_repaint();
                }
            }
            return;
        }

        // Global Ctrl+V: when not editing a text input, paste an image directly from clipboard.
        if !ctx.egui_wants_keyboard_input()
            && ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::V))
        {
            self.worker.send(WorkerCommand::PasteImageFromClipboard);
            self.set_status(StatusTone::Busy, "正在从剪贴板读取图片...");
        }

        let pal = ApplePalette::for_mode(self.dark_mode);
        self.render_header(ui, &ctx, pal);
        self.render_footer(ui, pal);

        let central_frame = Frame::NONE
            .fill(pal.bg)
            .inner_margin(Margin::symmetric(16, 14));
        egui::CentralPanel::default()
            .frame(central_frame)
            .show(ui, |ui| match self.active_tab {
                AppTab::Workspace => self.render_workspace(ui, &ctx, pal),
                AppTab::Settings => self.render_settings(ui, &ctx, pal),
            });

        let pin_actions = self.pin_manager.show_all(&ctx);
        self.handle_pin_actions(pin_actions);

        self.frames_rendered = self.frames_rendered.saturating_add(1);
        if self.frames_rendered == 1 {
            info!(
                first_frame_ms = self.process_start.elapsed().as_millis(),
                "First UI frame rendered"
            );
            // Defer initial monitor enumeration until after Frame 1 paints.
            self.worker.send(WorkerCommand::ListMonitors);
            if self.bench_capture && !self.bench_capture_dispatched {
                self.bench_capture_dispatched = true;
                self.worker.send(WorkerCommand::CaptureAllForOverlay);
            }
            if self.bench_startup {
                ctx.request_repaint();
            }
        } else if self.bench_startup && self.frames_rendered >= 2 {
            info!(
                second_frame_ms = self.process_start.elapsed().as_millis(),
                "Benchmark complete; exiting"
            );
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}
