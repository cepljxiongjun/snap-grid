use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use core_annotate::{
    AnnotationCommand, AnnotationItem, AnnotationKind, AnnotationStack, StrokeStyle,
};
use core_export::{ExportFormat, ExportPayload};
use core_models::{
    FormulaDisplayMode, ImageRegion, MonitorDescriptor, RecognizedDocument, RectI32,
};
use core_ocr::{OcrMode, OcrOptions, VisionApiConfig, VisionPreset};
use egui::{ColorImage, TextureHandle, TextureOptions, Vec2};
use tracing::info;

use crate::config::AppConfig;
use crate::fonts;
use crate::hotkey::{HotkeyAction, HotkeyManager, create_platform_hotkeys};
use crate::overlay::{OverlayOutcome, OverlaySession};
use crate::pin::{PinAction, PinManager};
use crate::tray::{TrayAction, TrayHost, create_platform_tray};
use crate::worker::{BackgroundWorker, WorkerCommand, WorkerEvent};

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
            Self::EnOnly => "仅英文/编码数字 (en-US)",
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

/// Main `eframe` application state for `snap-grid`.
pub struct SnapGridApp {
    worker: BackgroundWorker,
    tray: Box<dyn TrayHost>,
    hotkeys: Box<dyn HotkeyManager>,
    monitors: Vec<MonitorDescriptor>,
    last_capture: Option<ImageRegion>,
    last_capture_texture: Option<TextureHandle>,
    last_document: Option<RecognizedDocument>,
    last_export_format: Option<ExportFormat>,
    last_export_preview: String,
    ocr_lang_preset: OcrLangPreset,
    ocr_enhance_image: bool,
    use_vision_api: bool,
    vision_config: VisionApiConfig,
    show_api_key: bool,
    annotations: AnnotationStack,
    overlay_session: OverlaySession,
    pin_manager: PinManager,
    pending_cjk_font: fonts::PendingCjkFont,
    cjk_font_loaded: bool,
    status_line: String,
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
        cc.egui_ctx.set_visuals(egui::Visuals::dark());

        // CJK font bytes were prefetched in parallel with winit/wgpu init; install immediately
        // if ready (with a brief 25 ms grace window so Frame 1 renders Chinese without flicker).
        let t_font = std::time::Instant::now();
        let cjk_font_loaded = pending_cjk_font.poll_install(&cc.egui_ctx, 25);
        let font_ms = t_font.elapsed().as_millis();

        let t_cfg = std::time::Instant::now();
        let saved = AppConfig::load();
        let cfg_ms = t_cfg.elapsed().as_millis();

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

        let status_line = format!(
            "就绪 | OCR: {} | 托盘: {} | 热键: {}",
            if saved.use_vision_api {
                "通义千问 Qwen-VL"
            } else {
                worker.ocr_engine_name()
            },
            tray.backend_name(),
            hotkeys.backend_name()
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
            last_export_format: None,
            last_export_preview: String::new(),
            ocr_lang_preset: OcrLangPreset::ZhAndEn,
            ocr_enhance_image: saved.ocr_enhance_image,
            use_vision_api: saved.use_vision_api,
            vision_config: saved.vision_config,
            show_api_key: false,
            annotations: AnnotationStack::new(),
            overlay_session: OverlaySession::new(),
            pin_manager: PinManager::new(),
            pending_cjk_font,
            cjk_font_loaded,
            status_line,
            process_start,
            frames_rendered: 0,
            bench_startup,
            bench_capture,
            bench_capture_dispatched: false,
        }
    }

    fn save_config(&mut self) {
        let cfg = AppConfig {
            use_vision_api: self.use_vision_api,
            ocr_enhance_image: self.ocr_enhance_image,
            vision_config: self.vision_config.clone(),
        };
        match cfg.save() {
            Ok(path) => {
                self.status_line = format!("配置已保存至 {}", path.display());
            }
            Err(err) => {
                self.status_line = format!("保存配置失败：{err}");
            }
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
                    self.status_line = format!("检测到 {} 台显示器", monitors.len());
                    self.monitors = monitors;
                }
                WorkerEvent::Captured(region) => {
                    self.status_line = format!(
                        "已捕获 {}×{} 像素（缩放 {:.2}x）",
                        region.width, region.height, region.scale_factor
                    );
                    self.set_last_capture(ctx, region);
                }
                WorkerEvent::OverlaySnapshotReady(prepared) => {
                    let count = prepared.monitors.len();
                    let capture_ms = prepared.capture_ms;
                    self.overlay_session
                        .open_with_prepared_snapshot(ctx, prepared);
                    self.status_line = format!(
                        "已冻结 {count} 台显示器（抓帧 {capture_ms}ms）— 拖拽鼠标框选，支持标注、贴图与识别，Esc 取消"
                    );
                }
                WorkerEvent::ClipboardCopied(msg) => {
                    self.status_line = msg;
                }
                WorkerEvent::PngSaved(path) => {
                    self.status_line = format!("PNG 已保存至 {}", path.display());
                }
                WorkerEvent::XlsxSaved(path) => {
                    self.status_line = format!("Excel (.xlsx) 已保存至 {}", path.display());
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
                    self.last_document = Some(document);
                    self.status_line = format!("识别完成（{engine_name}），可在右侧二次校对");
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
                WorkerEvent::ExportCompleted { format, payload } => {
                    self.last_export_format = Some(format);
                    self.last_export_preview = match payload {
                        ExportPayload::Text(text) => text,
                        ExportPayload::Binary(bytes) => {
                            format!("[{format:?} 二进制数据：{} 字节]", bytes.len())
                        }
                    };
                    self.status_line = format!("已生成 {format:?} 导出预览");
                }
                WorkerEvent::Error(err) => {
                    self.status_line = format!("错误：{err}");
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
                    self.status_line = "已从系统托盘恢复主窗口".to_owned();
                }
                TrayAction::OpenSettings => {
                    self.status_line = "打开设置（预留入口）".to_owned();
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
                        self.status_line = format!("已置顶贴图 #{id}");
                    } else {
                        self.status_line = "请先截取区域后再贴图".to_owned();
                    }
                }
            }
        }
    }

    fn handle_overlay_outcome(&mut self, ctx: &egui::Context, outcome: OverlayOutcome) {
        match outcome {
            OverlayOutcome::None => {}
            OverlayOutcome::Cancelled => {
                self.status_line = "已取消截屏".to_owned();
            }
            OverlayOutcome::Copy(region) => {
                self.worker.send(WorkerCommand::CopyImage(region.clone()));
                self.set_last_capture(ctx, region);
            }
            OverlayOutcome::Pin(region) => {
                let id = self.pin_manager.add_pin(region.clone());
                self.set_last_capture(ctx, region);
                self.status_line =
                    format!("已贴图 #{id}（滚轮缩放，Ctrl+滚轮调透明度，拖拽移动）");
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
        self.worker.send(WorkerCommand::RunOcr {
            image,
            options,
            vision_config,
        });
        self.status_line = format!("正在后台执行 {}...", ocr_mode_label(mode));
    }

    fn trigger_ocr(&mut self, mode: OcrMode) {
        let image = self.last_capture.clone().unwrap_or_else(|| {
            ImageRegion::from_rgba(64, 64, vec![255; 64 * 64 * 4], None, 1.0)
                .expect("valid synthetic buffer")
        });
        self.dispatch_ocr(image, mode);
    }

    fn trigger_export(&mut self, format: ExportFormat) {
        if let Some(doc) = self.last_document.clone() {
            self.worker.send(WorkerCommand::ExportDocument {
                document: doc,
                format,
            });
        } else {
            self.status_line = "请先执行文字 / 表格 / 公式识别后再导出".to_owned();
        }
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

fn hotkey_action_label(action: HotkeyAction) -> &'static str {
    match action {
        HotkeyAction::CaptureRegion => "冻结截屏",
        HotkeyAction::CaptureTableOcr => "表格识别",
        HotkeyAction::CaptureFormulaOcr => "公式识别",
        HotkeyAction::ToggleLastPin => "置顶贴图",
    }
}

impl eframe::App for SnapGridApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.06, 0.09, 0.16, 1.0]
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
        // heavy main window panels on every pointer movement so selection & annotation stay
        // silky-smooth at full monitor refresh rate.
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

        // 全局 Ctrl+V：当前未聚焦文字输入框时，直接从系统剪贴板粘贴图片用于预览 / 贴图 / OCR。
        // 当聚焦输入框（如 API Key、URL、表格单元格）时，由 eframe `clipboard` 特性原生处理文字粘贴。
        if !ctx.egui_wants_keyboard_input()
            && ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::V))
        {
            self.worker.send(WorkerCommand::PasteImageFromClipboard);
            self.status_line = "正在从剪贴板读取图片...".to_owned();
        }

        egui::Panel::top("top_bar").show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.heading("SnapGrid");
                ui.separator();
                if ui.button("冻结截屏").clicked() {
                    self.worker.send(WorkerCommand::CaptureAllForOverlay);
                    self.status_line = "正在抓取全部显示器以进入冻结选区模式...".to_owned();
                }
                if ui.button("粘贴图片 (Ctrl+V)").clicked() {
                    self.worker.send(WorkerCommand::PasteImageFromClipboard);
                    self.status_line = "正在从剪贴板读取图片...".to_owned();
                }
                if ui.button("演示遮罩").clicked() {
                    self.overlay_session.open_synthetic_demo(&ctx);
                    ctx.request_repaint();
                    self.status_line = "已打开离线演示画布（可测试框选、放大镜与矢量标注）".to_owned();
                }
                if ui.button("刷新显示器").clicked() {
                    self.worker.send(WorkerCommand::ListMonitors);
                }
                if ui.button("截取主屏").clicked() {
                    self.worker.send(WorkerCommand::CapturePrimary);
                }
                ui.separator();
                let has_capture = self.last_capture.is_some();
                if ui
                    .add_enabled(has_capture, egui::Button::new("复制图片"))
                    .clicked()
                    && let Some(region) = self.last_capture.clone()
                {
                    self.worker.send(WorkerCommand::CopyImage(region));
                }
                if ui
                    .add_enabled(has_capture, egui::Button::new("贴图置顶"))
                    .clicked()
                    && let Some(region) = self.last_capture.clone()
                {
                    let id = self.pin_manager.add_pin(region);
                    self.status_line = format!("已置顶贴图 #{id}");
                }
                if ui
                    .add_enabled(has_capture, egui::Button::new("保存 PNG"))
                    .clicked()
                    && let Some(region) = self.last_capture.clone()
                {
                    let path = Self::default_save_path("Pictures", "png");
                    self.worker.send(WorkerCommand::SavePng {
                        image: region,
                        path,
                    });
                }
                if self.pin_manager.count() > 0
                    && ui
                        .button(format!("关闭全部贴图 ({})", self.pin_manager.count()))
                        .clicked()
                {
                    self.pin_manager.close_all();
                }
            });
        });

        egui::Panel::bottom("status_bar").show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("状态：{}", self.status_line));
                ui.separator();
                ui.label(format!(
                    "中文字体：{} | 贴图：{} | 托盘：{}({}) | 热键：{}({})",
                    if self.cjk_font_loaded { "已加载" } else { "默认" },
                    self.pin_manager.count(),
                    self.tray.backend_name(),
                    if self.tray.is_active() { "已启用" } else { "未启用" },
                    self.hotkeys.backend_name(),
                    if self.hotkeys.is_native_active() {
                        "已注册"
                    } else {
                        "模拟"
                    }
                ));
            });
        });

        egui::CentralPanel::default().show(ui, |ui| {
            ui.columns(2, |columns| {
                // 左侧栏：截图预览 + 多显示器信息 + 全局快捷键/标注状态
                columns[0].group(|ui| {
                    ui.strong("最新截图预览");
                    if let (Some(region), Some(tex)) =
                        (&self.last_capture, &self.last_capture_texture)
                    {
                        ui.label(format!(
                            "尺寸：{} × {} px | DPI 缩放：{:.2}x",
                            region.width, region.height, region.scale_factor
                        ));
                        let max_w = ui.available_width().max(120.0);
                        let max_h = 220.0;
                        let aspect = region.width as f32 / region.height.max(1) as f32;
                        let mut draw_w = max_w;
                        let mut draw_h = draw_w / aspect;
                        if draw_h > max_h {
                            draw_h = max_h;
                            draw_w = draw_h * aspect;
                        }
                        ui.image((tex.id(), Vec2::new(draw_w, draw_h)));
                    } else {
                        ui.label("暂无截图。点击顶部「冻结截屏」或「演示遮罩」，也可按 Ctrl+Shift+A 开始框选。");
                    }
                });

                columns[0].add_space(8.0);

                columns[0].group(|ui| {
                    ui.strong("已检测显示器（多屏 / HiDPI）");
                    if self.monitors.is_empty() {
                        ui.label("尚未获取显示器列表，点击「刷新显示器」查询。");
                    } else {
                        for m in &self.monitors {
                            let (lw, lh) = m.logical_size();
                            ui.label(format!(
                                "#{} {} — {}×{} px（逻辑 {:.0}×{:.0} @ {},{}, {:.0}%{}）",
                                m.id,
                                m.name,
                                m.bounds.width,
                                m.bounds.height,
                                lw,
                                lh,
                                m.bounds.x,
                                m.bounds.y,
                                m.safe_scale_factor() * 100.0,
                                if m.is_primary { "，主屏" } else { "" }
                            ));
                        }
                    }
                });

                columns[0].add_space(8.0);

                columns[0].group(|ui| {
                    ui.strong("全局快捷键与标注栈自检");
                    ui.label(format!(
                        "标注项：{} | 可撤销：{} | 可重做：{}",
                        self.annotations.items().len(),
                        self.annotations.undo_len(),
                        self.annotations.redo_len()
                    ));
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("添加示例矩形").clicked() {
                            let id = self.annotations.allocate_id();
                            self.annotations.execute(AnnotationCommand::Add(
                                AnnotationItem::new(
                                    id,
                                    AnnotationKind::Rectangle {
                                        bounds: RectI32::new(16, 16, 120, 80),
                                        stroke: StrokeStyle::default(),
                                    },
                                ),
                            ));
                        }
                        if ui
                            .add_enabled(self.annotations.can_undo(), egui::Button::new("撤销"))
                            .clicked()
                        {
                            self.annotations.undo();
                        }
                        if ui
                            .add_enabled(self.annotations.can_redo(), egui::Button::new("重做"))
                            .clicked()
                        {
                            self.annotations.redo();
                        }
                        if ui.button("模拟热键截屏").clicked() {
                            self.hotkeys.simulate(HotkeyAction::CaptureRegion);
                        }
                        if ui.button("模拟托盘截屏").clicked() {
                            self.tray.trigger_for_test(TrayAction::StartRegionCapture);
                        }
                    });
                    for binding in self.hotkeys.bindings() {
                        ui.small(format!(
                            "{}：{}",
                            hotkey_action_label(binding.action),
                            binding.shortcut
                        ));
                    }
                });

                // 右侧栏：OCR 识别 + 表格/公式二次校对编辑器 + 多格式导出
                columns[1].group(|ui| {
                    ui.strong(format!(
                        "OCR 识别与二次校对（{}）",
                        if self.use_vision_api {
                            "通义千问 Qwen-VL 视觉 OCR"
                        } else {
                            self.worker.ocr_engine_name()
                        }
                    ));
                    ui.horizontal_wrapped(|ui| {
                        ui.label("引擎：");
                        ui.selectable_value(&mut self.use_vision_api, false, "本地增强 OCR");
                        ui.selectable_value(
                            &mut self.use_vision_api,
                            true,
                            "通义千问 Qwen-VL / 视觉 API",
                        );
                    });
                    if !self.use_vision_api {
                        ui.horizontal_wrapped(|ui| {
                            ui.label("识别语言：");
                            for preset in [
                                OcrLangPreset::ZhAndEn,
                                OcrLangPreset::EnOnly,
                                OcrLangPreset::ZhOnly,
                            ] {
                                ui.selectable_value(
                                    &mut self.ocr_lang_preset,
                                    preset,
                                    preset.label(),
                                );
                            }
                        });
                        ui.checkbox(
                            &mut self.ocr_enhance_image,
                            "图像增强预处理（3×放大 / 深色反转 / 去色边锐化，大幅提升编号与小字准确率）",
                        );
                    } else {
                        ui.horizontal_wrapped(|ui| {
                            ui.label("千问预设：");
                            for preset in VisionPreset::ALL {
                                let selected = self.vision_config.model == preset.model()
                                    && self.vision_config.endpoint == preset.endpoint();
                                if ui.selectable_label(selected, preset.label()).clicked() {
                                    self.vision_config.apply_preset(preset);
                                }
                            }
                        });
                        egui::Grid::new("vision_api_grid")
                            .num_columns(2)
                            .spacing([6.0, 4.0])
                            .show(ui, |ui| {
                                ui.label("接口 URL：");
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.vision_config.endpoint)
                                        .desired_width(f32::INFINITY),
                                );
                                ui.end_row();
                                ui.label("模型名称：");
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.vision_config.model)
                                        .desired_width(f32::INFINITY),
                                );
                                ui.end_row();
                                ui.label("API Key：");
                                ui.horizontal(|ui| {
                                    ui.add(
                                        egui::TextEdit::singleline(
                                            &mut self.vision_config.api_key,
                                        )
                                        .password(!self.show_api_key)
                                        .hint_text("支持 Ctrl+V 粘贴 DashScope sk-...（本地 Ollama 可留空）")
                                        .desired_width(220.0),
                                    );
                                    if ui
                                        .small_button(if self.show_api_key { "隐藏" } else { "显示" })
                                        .clicked()
                                    {
                                        self.show_api_key = !self.show_api_key;
                                    }
                                    if ui.small_button("保存配置").clicked() {
                                        self.save_config();
                                    }
                                });
                                ui.end_row();
                            });
                    }
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("文字识别").clicked() {
                            self.trigger_ocr(OcrMode::Text);
                        }
                        if ui.button("表格识别").clicked() {
                            self.trigger_ocr(OcrMode::Table);
                        }
                        if ui.button("公式识别").clicked() {
                            self.trigger_ocr(OcrMode::Formula);
                        }
                    });

                    ui.separator();

                    // 二次校对编辑区（支持直接修改表格单元格 / LaTeX 公式 / 纯文本）
                    let mut save_xlsx_table = None;
                    match self.last_document.as_mut() {
                        Some(RecognizedDocument::Table(table)) => {
                            ui.horizontal(|ui| {
                                ui.strong(format!("可编辑表格（{} 行 × {} 列）", table.rows, table.cols));
                                if ui.small_button("+ 加行").clicked() {
                                    table.add_row();
                                }
                                if ui.small_button("+ 加列").clicked() {
                                    table.add_col();
                                }
                                if ui.small_button("保存 .xlsx").clicked() {
                                    save_xlsx_table = Some(table.clone());
                                }
                            });
                            egui::ScrollArea::both()
                                .id_salt("table_proofread_scroll")
                                .max_height(190.0)
                                .show(ui, |ui| {
                                    egui::Grid::new("table_proofread_grid")
                                        .striped(true)
                                        .spacing([4.0, 4.0])
                                        .show(ui, |ui| {
                                            for r in 0..table.rows {
                                                for c in 0..table.cols {
                                                    let cell_text = table.cell_text_mut(r, c);
                                                    ui.add(
                                                        egui::TextEdit::singleline(cell_text)
                                                            .desired_width(110.0),
                                                    );
                                                }
                                                ui.end_row();
                                            }
                                        });
                                });
                        }
                        Some(RecognizedDocument::Formula(formula)) => {
                            ui.horizontal(|ui| {
                                ui.strong("公式 LaTeX 校对");
                                if ui
                                    .selectable_label(
                                        formula.display_mode == FormulaDisplayMode::Block,
                                        "块级 ($$)",
                                    )
                                    .clicked()
                                {
                                    formula.display_mode = FormulaDisplayMode::Block;
                                    formula.mathml = None;
                                }
                                if ui
                                    .selectable_label(
                                        formula.display_mode == FormulaDisplayMode::Inline,
                                        "行内 ($)",
                                    )
                                    .clicked()
                                {
                                    formula.display_mode = FormulaDisplayMode::Inline;
                                    formula.mathml = None;
                                }
                            });
                            let resp = ui.add(
                                egui::TextEdit::multiline(&mut formula.latex)
                                    .desired_rows(4)
                                    .desired_width(f32::INFINITY)
                                    .code_editor(),
                            );
                            if resp.changed() {
                                formula.mathml = None;
                                formula.typst = None;
                            }
                        }
                        Some(RecognizedDocument::PlainText(text)) => {
                            ui.strong("识别文本校对");
                            egui::ScrollArea::vertical()
                                .id_salt("text_proofread_scroll")
                                .max_height(150.0)
                                .show(ui, |ui| {
                                    ui.add(
                                        egui::TextEdit::multiline(text)
                                            .desired_rows(6)
                                            .desired_width(f32::INFINITY),
                                    );
                                });
                        }
                        Some(RecognizedDocument::Mixed(blocks)) => {
                            ui.label(format!("混合文档：包含 {} 个识别块", blocks.len()));
                        }
                        None => {
                            ui.label("尚无识别结果。请先点击上方「文字识别 / 表格识别 / 公式识别」，或在截屏浮动栏直接识别。");
                        }
                    }

                    if let Some(table) = save_xlsx_table {
                        let path = Self::default_save_path("Documents", "xlsx");
                        self.worker.send(WorkerCommand::SaveXlsx { table, path });
                    }

                    ui.separator();
                    ui.strong("多格式导出与剪贴板");
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Markdown").clicked() {
                            self.trigger_export(ExportFormat::Markdown);
                        }
                        if ui.button("HTML").clicked() {
                            self.trigger_export(ExportFormat::Html);
                        }
                        if ui.button("XLSX 预览").clicked() {
                            self.trigger_export(ExportFormat::Xlsx);
                        }
                        if ui.button("LaTeX").clicked() {
                            self.trigger_export(ExportFormat::Latex);
                        }
                        if ui.button("MathML (Word)").clicked() {
                            self.trigger_export(ExportFormat::MathMl);
                        }
                        if ui.button("Typst").clicked() {
                            self.trigger_export(ExportFormat::Typst);
                        }
                        let has_text = !self.last_export_preview.is_empty();
                        if ui
                            .add_enabled(has_text, egui::Button::new("复制导出结果"))
                            .clicked()
                        {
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
                    ui.separator();
                    egui::ScrollArea::vertical()
                        .id_salt("export_preview_scroll")
                        .show(ui, |ui| {
                            ui.monospace(&self.last_export_preview);
                        });
                });
            });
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
