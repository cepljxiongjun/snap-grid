use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use core_annotate::{
    AnnotationCommand, AnnotationItem, AnnotationKind, AnnotationStack, StrokeStyle,
};
use core_export::{ExportFormat, ExportPayload};
use core_models::{ImageRegion, MonitorDescriptor, RecognizedDocument, RectI32};
use core_ocr::{OcrMode, OcrOptions};
use egui::{ColorImage, TextureHandle, TextureOptions, Vec2};
use tracing::info;

use crate::hotkey::{HotkeyAction, HotkeyManager, create_platform_hotkeys};
use crate::overlay::{OverlayOutcome, OverlaySession};
use crate::pin::{PinAction, PinManager};
use crate::tray::{TrayAction, TrayHost, create_platform_tray};
use crate::worker::{BackgroundWorker, WorkerCommand, WorkerEvent};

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
    annotations: AnnotationStack,
    overlay_session: OverlaySession,
    pin_manager: PinManager,
    status_line: String,
}

impl SnapGridApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let worker = BackgroundWorker::spawn(cc.egui_ctx.clone());
        let tray = create_platform_tray(cc.egui_ctx.clone());
        let hotkeys = create_platform_hotkeys(cc.egui_ctx.clone());

        // Automatically query connected displays on startup.
        worker.send(WorkerCommand::ListMonitors);

        let status_line = format!(
            "Ready | Tray: {} | Hotkeys: {}",
            tray.backend_name(),
            hotkeys.backend_name()
        );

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
            annotations: AnnotationStack::new(),
            overlay_session: OverlaySession::new(),
            pin_manager: PinManager::new(),
            status_line,
        }
    }

    fn set_last_capture(&mut self, ctx: &egui::Context, region: ImageRegion) {
        let color_image = ColorImage::from_rgba_unmultiplied(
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

    fn default_png_save_path() -> PathBuf {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let filename = format!("snap-grid-{ts}.png");
        let base_dir = std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from)
            .map(|home| {
                let pictures = home.join("Pictures");
                if pictures.is_dir() {
                    pictures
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
                    self.status_line = format!("Detected {} monitor(s)", monitors.len());
                    self.monitors = monitors;
                }
                WorkerEvent::Captured(region) => {
                    self.status_line = format!(
                        "Captured {}×{} (scale {:.2}x)",
                        region.width, region.height, region.scale_factor
                    );
                    self.set_last_capture(ctx, region);
                }
                WorkerEvent::OverlaySnapshotReady(snapshot) => {
                    let count = snapshot.captures.len();
                    self.overlay_session.open_with_snapshot(snapshot);
                    self.status_line = format!(
                        "Froze {count} monitor(s) for selection — drag to capture, Esc to cancel"
                    );
                }
                WorkerEvent::ClipboardCopied(msg) => {
                    self.status_line = msg;
                }
                WorkerEvent::PngSaved(path) => {
                    self.status_line = format!("Saved PNG to {}", path.display());
                }
                WorkerEvent::OcrCompleted(doc) => {
                    self.status_line = "OCR completed (StubOcrEngine)".to_owned();
                    self.last_document = Some(doc);
                }
                WorkerEvent::ExportCompleted { format, payload } => {
                    self.last_export_format = Some(format);
                    self.last_export_preview = match payload {
                        ExportPayload::Text(text) => text,
                        ExportPayload::Binary(bytes) => {
                            format!("[{format:?} binary payload: {} bytes]", bytes.len())
                        }
                    };
                    self.status_line = format!("Exported document as {format:?}");
                }
                WorkerEvent::Error(err) => {
                    self.status_line = format!("Error: {err}");
                }
            }
        }

        while let Ok(action) = self.tray.receiver().try_recv() {
            info!(?action, "Received tray action");
            match action {
                TrayAction::StartRegionCapture => {
                    self.worker.send(WorkerCommand::CaptureAllForOverlay);
                }
                TrayAction::ToggleMainWindow => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                    self.status_line = "Restored SnapGrid main window from tray".to_owned();
                }
                TrayAction::OpenSettings => {
                    self.status_line = "Tray requested OpenSettings".to_owned();
                }
                TrayAction::Quit => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }

        while let Ok(action) = self.hotkeys.receiver().try_recv() {
            info!(?action, "Received global hotkey action");
            match action {
                HotkeyAction::CaptureRegion => {
                    self.worker.send(WorkerCommand::CaptureAllForOverlay);
                }
                HotkeyAction::CaptureTableOcr => self.trigger_ocr(OcrMode::Table),
                HotkeyAction::CaptureFormulaOcr => self.trigger_ocr(OcrMode::Formula),
                HotkeyAction::ToggleLastPin => {
                    if let Some(region) = self.last_capture.clone() {
                        let id = self.pin_manager.add_pin(region);
                        self.status_line = format!("Pinned screenshot #{id}");
                    } else {
                        self.status_line = "Capture a region before pinning".to_owned();
                    }
                }
            }
        }
    }

    fn handle_overlay_outcome(&mut self, ctx: &egui::Context, outcome: OverlayOutcome) {
        match outcome {
            OverlayOutcome::None => {}
            OverlayOutcome::Cancelled => {
                self.status_line = "Capture cancelled".to_owned();
            }
            OverlayOutcome::Copy(region) => {
                self.worker.send(WorkerCommand::CopyImage(region.clone()));
                self.set_last_capture(ctx, region);
            }
            OverlayOutcome::Pin(region) => {
                let id = self.pin_manager.add_pin(region.clone());
                self.set_last_capture(ctx, region);
                self.status_line = format!(
                    "Pinned region #{id} (Scroll: zoom, Ctrl+Scroll: opacity, Drag: move)"
                );
            }
            OverlayOutcome::SavePng(region) => {
                let path = Self::default_png_save_path();
                self.worker.send(WorkerCommand::SavePng {
                    image: region.clone(),
                    path,
                });
                self.set_last_capture(ctx, region);
            }
            OverlayOutcome::RunOcr { image, mode } => {
                self.set_last_capture(ctx, image.clone());
                self.worker.send(WorkerCommand::RunOcr {
                    image,
                    options: OcrOptions {
                        mode,
                        ..OcrOptions::default()
                    },
                });
                self.status_line = format!("Queued {mode:?} OCR on cropped selection...");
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
                    let path = Self::default_png_save_path();
                    self.worker.send(WorkerCommand::SavePng {
                        image: region,
                        path,
                    });
                }
                PinAction::RunOcr { image, mode } => {
                    self.worker.send(WorkerCommand::RunOcr {
                        image,
                        options: OcrOptions {
                            mode,
                            ..OcrOptions::default()
                        },
                    });
                    self.status_line = format!("Queued {mode:?} OCR from pinned window...");
                }
            }
        }
    }

    fn trigger_ocr(&mut self, mode: OcrMode) {
        let image = self.last_capture.clone().unwrap_or_else(|| {
            ImageRegion::from_rgba(64, 64, vec![255; 64 * 64 * 4], None, 1.0)
                .expect("valid synthetic buffer")
        });
        let options = OcrOptions {
            mode,
            ..OcrOptions::default()
        };
        self.worker.send(WorkerCommand::RunOcr { image, options });
        self.status_line = format!("Queued OCR task ({mode:?}) on background worker...");
    }

    fn trigger_export(&mut self, format: ExportFormat) {
        if let Some(doc) = self.last_document.clone() {
            self.worker.send(WorkerCommand::ExportDocument {
                document: doc,
                format,
            });
        } else {
            self.status_line = "Run OCR first before exporting".to_owned();
        }
    }
}

impl eframe::App for SnapGridApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.drain_events(&ctx);

        egui::Panel::top("top_bar").show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.heading("SnapGrid");
                ui.separator();
                if ui.button("Freeze & Capture").clicked() {
                    self.worker.send(WorkerCommand::CaptureAllForOverlay);
                    self.status_line = "Capturing all monitors for frozen overlay...".to_owned();
                }
                if ui.button("Demo Overlay").clicked() {
                    self.overlay_session.open_synthetic_demo();
                    self.status_line = "Opened demo frozen overlay canvas".to_owned();
                }
                if ui.button("List Monitors").clicked() {
                    self.worker.send(WorkerCommand::ListMonitors);
                }
                if ui.button("Capture Primary").clicked() {
                    self.worker.send(WorkerCommand::CapturePrimary);
                }
                ui.separator();
                let has_capture = self.last_capture.is_some();
                if ui
                    .add_enabled(has_capture, egui::Button::new("Copy Image"))
                    .clicked()
                    && let Some(region) = self.last_capture.clone()
                {
                    self.worker.send(WorkerCommand::CopyImage(region));
                }
                if ui
                    .add_enabled(has_capture, egui::Button::new("Pin Capture"))
                    .clicked()
                    && let Some(region) = self.last_capture.clone()
                {
                    let id = self.pin_manager.add_pin(region);
                    self.status_line = format!("Pinned screenshot #{id}");
                }
                if ui
                    .add_enabled(has_capture, egui::Button::new("Save PNG"))
                    .clicked()
                    && let Some(region) = self.last_capture.clone()
                {
                    let path = Self::default_png_save_path();
                    self.worker.send(WorkerCommand::SavePng {
                        image: region,
                        path,
                    });
                }
                if self.pin_manager.count() > 0
                    && ui
                        .button(format!("Close Pins ({})", self.pin_manager.count()))
                        .clicked()
                {
                    self.pin_manager.close_all();
                }
            });
        });

        egui::Panel::bottom("status_bar").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(format!("Status: {}", self.status_line));
                ui.separator();
                ui.label(format!(
                    "Overlay: {} | Pins: {} | Tray: {} ({}) | Hotkeys: {} ({})",
                    if self.overlay_session.is_active() {
                        "active"
                    } else {
                        "idle"
                    },
                    self.pin_manager.count(),
                    self.tray.backend_name(),
                    if self.tray.is_active() { "on" } else { "off" },
                    self.hotkeys.backend_name(),
                    if self.hotkeys.is_native_active() {
                        "on"
                    } else {
                        "sim"
                    }
                ));
            });
        });

        egui::CentralPanel::default().show(ui, |ui| {
            ui.columns(2, |columns| {
                columns[0].group(|ui| {
                    ui.strong("Latest Captured Region");
                    if let (Some(region), Some(tex)) =
                        (&self.last_capture, &self.last_capture_texture)
                    {
                        ui.label(format!(
                            "{} × {} px | DPI {:.2}x",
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
                        ui.label(
                            "No capture yet. Click 'Freeze & Capture' or 'Demo Overlay' to select a region.",
                        );
                    }
                });

                columns[0].add_space(8.0);

                columns[0].group(|ui| {
                    ui.strong("Detected Monitors (Multi-Monitor / HiDPI)");
                    if self.monitors.is_empty() {
                        ui.label("No monitors listed yet. Click 'List Monitors'.");
                    } else {
                        for m in &self.monitors {
                            let (lw, lh) = m.logical_size();
                            ui.label(format!(
                                "#{} {} — {}×{} px ({:.0}×{:.0} pt @ {},{}, {:.0}% DPI{})",
                                m.id,
                                m.name,
                                m.bounds.width,
                                m.bounds.height,
                                lw,
                                lh,
                                m.bounds.x,
                                m.bounds.y,
                                m.safe_scale_factor() * 100.0,
                                if m.is_primary { ", primary" } else { "" }
                            ));
                        }
                    }
                });

                columns[0].add_space(8.0);

                columns[0].group(|ui| {
                    ui.strong("Vector Annotation Stack & Shortcuts");
                    ui.label(format!(
                        "Items: {} | Undo: {} | Redo: {}",
                        self.annotations.items().len(),
                        self.annotations.undo_len(),
                        self.annotations.redo_len()
                    ));
                    ui.horizontal(|ui| {
                        if ui.button("Add Rect").clicked() {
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
                            .add_enabled(self.annotations.can_undo(), egui::Button::new("Undo"))
                            .clicked()
                        {
                            self.annotations.undo();
                        }
                        if ui
                            .add_enabled(self.annotations.can_redo(), egui::Button::new("Redo"))
                            .clicked()
                        {
                            self.annotations.redo();
                        }
                        if ui.button("Sim Hotkey").clicked() {
                            self.hotkeys.simulate(HotkeyAction::CaptureRegion);
                        }
                        if ui.button("Sim Tray").clicked() {
                            self.tray.trigger_for_test(TrayAction::StartRegionCapture);
                        }
                    });
                    for binding in self.hotkeys.bindings() {
                        ui.small(format!("{:?}: {}", binding.action, binding.shortcut));
                    }
                });

                columns[1].group(|ui| {
                    ui.strong("OCR & Export Pipeline + Clipboard");
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Stub Table OCR").clicked() {
                            self.trigger_ocr(OcrMode::Table);
                        }
                        if ui.button("Stub Formula OCR").clicked() {
                            self.trigger_ocr(OcrMode::Formula);
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Markdown").clicked() {
                            self.trigger_export(ExportFormat::Markdown);
                        }
                        if ui.button("HTML").clicked() {
                            self.trigger_export(ExportFormat::Html);
                        }
                        if ui.button("XLSX").clicked() {
                            self.trigger_export(ExportFormat::Xlsx);
                        }
                        if ui.button("LaTeX").clicked() {
                            self.trigger_export(ExportFormat::Latex);
                        }
                        if ui.button("MathML").clicked() {
                            self.trigger_export(ExportFormat::MathMl);
                        }
                        if ui.button("Typst").clicked() {
                            self.trigger_export(ExportFormat::Typst);
                        }
                        let has_text = !self.last_export_preview.is_empty();
                        if ui
                            .add_enabled(has_text, egui::Button::new("Copy Output"))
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
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        ui.monospace(&self.last_export_preview);
                    });
                });
            });
        });

        let overlay_outcome = self.overlay_session.show(&ctx);
        self.handle_overlay_outcome(&ctx, overlay_outcome);

        let pin_actions = self.pin_manager.show_all(&ctx);
        self.handle_pin_actions(pin_actions);
    }
}
