use core_annotate::{AnnotationCommand, AnnotationItem, AnnotationKind, AnnotationStack, StrokeStyle};
use core_export::{ExportFormat, ExportPayload};
use core_models::{ImageRegion, MonitorDescriptor, RecognizedDocument, RectI32};
use core_ocr::{OcrMode, OcrOptions};
use tracing::info;

use crate::hotkey::{HotkeyAction, HotkeyManager, PlaceholderHotkeyManager};
use crate::tray::{PlaceholderTrayHost, TrayAction, TrayHost};
use crate::viewport::{
    OverlayViewportState, PinViewportState, show_capture_overlay_viewport, show_pin_viewport,
};
use crate::worker::{BackgroundWorker, WorkerCommand, WorkerEvent};

/// Main `eframe` application state for `snap-grid`.
pub struct SnapGridApp {
    worker: BackgroundWorker,
    tray: Box<dyn TrayHost>,
    hotkeys: Box<dyn HotkeyManager>,
    monitors: Vec<MonitorDescriptor>,
    last_capture: Option<ImageRegion>,
    last_document: Option<RecognizedDocument>,
    last_export_preview: String,
    annotations: AnnotationStack,
    overlay_viewport: OverlayViewportState,
    pin_viewport: PinViewportState,
    status_line: String,
}

impl SnapGridApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let worker = BackgroundWorker::spawn(cc.egui_ctx.clone());
        let tray: Box<dyn TrayHost> = Box::new(PlaceholderTrayHost::initialize());
        let hotkeys: Box<dyn HotkeyManager> = Box::new(PlaceholderHotkeyManager::with_defaults());

        Self {
            worker,
            tray,
            hotkeys,
            monitors: Vec::new(),
            last_capture: None,
            last_document: None,
            last_export_preview: String::new(),
            annotations: AnnotationStack::new(),
            overlay_viewport: OverlayViewportState::new(),
            pin_viewport: PinViewportState::new(),
            status_line: "Ready (pure Rust egui-wgpu + crossbeam-channel)".to_owned(),
        }
    }

    fn drain_events(&mut self) {
        while let Some(event) = self.worker.try_recv() {
            match event {
                WorkerEvent::MonitorsListed(monitors) => {
                    self.status_line = format!("Detected {} monitor(s)", monitors.len());
                    self.monitors = monitors;
                }
                WorkerEvent::Captured(region) => {
                    self.status_line = format!(
                        "Captured {}x{} (scale {:.2})",
                        region.width, region.height, region.scale_factor
                    );
                    self.last_capture = Some(region);
                }
                WorkerEvent::OcrCompleted(doc) => {
                    self.status_line = "OCR completed (StubOcrEngine)".to_owned();
                    self.last_document = Some(doc);
                }
                WorkerEvent::ExportCompleted { format, payload } => {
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
                TrayAction::StartRegionCapture => self.overlay_viewport.open = true,
                TrayAction::ToggleMainWindow => {
                    self.status_line = "Tray requested ToggleMainWindow".to_owned();
                }
                TrayAction::OpenSettings => {
                    self.status_line = "Tray requested OpenSettings".to_owned();
                }
                TrayAction::Quit => {
                    self.status_line = "Tray requested Quit".to_owned();
                }
            }
        }

        while let Ok(action) = self.hotkeys.receiver().try_recv() {
            info!(?action, "Received global hotkey action");
            match action {
                HotkeyAction::CaptureRegion => self.overlay_viewport.open = true,
                HotkeyAction::CaptureTableOcr => self.trigger_ocr(OcrMode::Table),
                HotkeyAction::CaptureFormulaOcr => self.trigger_ocr(OcrMode::Formula),
                HotkeyAction::ToggleLastPin => self.pin_viewport.open = !self.pin_viewport.open,
            }
        }
    }

    fn trigger_ocr(&mut self, mode: OcrMode) {
        let image = self.last_capture.clone().unwrap_or_else(|| {
            // Fallback synthetic 64x64 buffer so OCR/export can be tested without a live capture.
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
        self.drain_events();

        let ctx = ui.ctx().clone();

        egui::Panel::top("top_bar").show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.heading("SnapGrid");
                ui.separator();
                if ui.button("List Monitors").clicked() {
                    self.worker.send(WorkerCommand::ListMonitors);
                }
                if ui.button("Capture Primary").clicked() {
                    self.worker.send(WorkerCommand::CapturePrimary);
                }
                if ui.button("Toggle Capture Overlay").clicked() {
                    self.overlay_viewport.open = !self.overlay_viewport.open;
                }
                if ui.button("Toggle Pin Viewport").clicked() {
                    self.pin_viewport.open = !self.pin_viewport.open;
                }
            });
        });

        egui::Panel::bottom("status_bar").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(format!("Status: {}", self.status_line));
                ui.separator();
                ui.label(format!("Tray active: {}", self.tray.is_active()));
            });
        });

        egui::CentralPanel::default().show(ui, |ui| {
            ui.columns(2, |columns| {
                columns[0].group(|ui| {
                    ui.strong("Global Hotkeys (Placeholder)");
                    for binding in self.hotkeys.bindings() {
                        ui.label(format!("{:?}: {}", binding.action, binding.shortcut));
                    }
                    ui.horizontal(|ui| {
                        if ui.button("Simulate Capture Hotkey").clicked() {
                            self.hotkeys.simulate(HotkeyAction::CaptureRegion);
                        }
                        if ui.button("Simulate Tray Capture").clicked() {
                            self.tray.trigger_for_test(TrayAction::StartRegionCapture);
                        }
                    });
                });

                columns[0].add_space(8.0);

                columns[0].group(|ui| {
                    ui.strong("Vector Annotation Stack");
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
                    });
                });

                columns[0].add_space(8.0);

                columns[0].group(|ui| {
                    ui.strong("Detected Monitors");
                    if self.monitors.is_empty() {
                        ui.label("Click 'List Monitors' to query xcap.");
                    } else {
                        for m in &self.monitors {
                            ui.label(format!(
                                "#{} {} ({}x{} @ {},{}, scale {:.2}{})",
                                m.id,
                                m.name,
                                m.bounds.width,
                                m.bounds.height,
                                m.bounds.x,
                                m.bounds.y,
                                m.scale_factor,
                                if m.is_primary { ", primary" } else { "" }
                            ));
                        }
                    }
                });

                columns[1].group(|ui| {
                    ui.strong("OCR & Export Pipeline");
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
                    });
                    ui.separator();
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        ui.monospace(&self.last_export_preview);
                    });
                });
            });
        });

        show_capture_overlay_viewport(&ctx, &mut self.overlay_viewport);
        show_pin_viewport(&ctx, &mut self.pin_viewport);
    }
}
