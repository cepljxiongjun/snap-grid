//! Background worker runtime communicating with the `egui` UI thread exclusively
//! through in-process [`crossbeam_channel`] queues (no IPC, no UI blocking).

use std::path::PathBuf;
use std::thread::{self, JoinHandle};

use core_capture::{DesktopSnapshot, ScreenCapturer, XcapCapturer};
use core_export::{ExportFormat, ExportPayload, export_document, export_table_xlsx_file};
use core_models::{ImageRegion, MonitorDescriptor, RecognizedDocument, TableDocument};
use core_ocr::{
    OcrEngine, OcrOptions, OpenAiVisionOcrEngine, VisionApiConfig, default_platform_ocr_engine,
};
use crossbeam_channel::{Receiver, Sender, unbounded};
use tracing::{debug, error, info};

use crate::clipboard;

/// Commands sent from the UI main thread to the background worker thread.
#[derive(Debug)]
pub enum WorkerCommand {
    ListMonitors,
    CapturePrimary,
    CaptureAllForOverlay,
    CopyImage(ImageRegion),
    PasteImageFromClipboard,
    CopyText(String),
    CopyHtml {
        html: String,
        alt_text: String,
    },
    SavePng {
        image: ImageRegion,
        path: PathBuf,
    },
    SaveXlsx {
        table: TableDocument,
        path: PathBuf,
    },
    RunOcr {
        image: ImageRegion,
        options: OcrOptions,
        vision_config: Option<VisionApiConfig>,
    },
    ExportDocument {
        document: RecognizedDocument,
        format: ExportFormat,
    },
    Shutdown,
}

/// Events produced by the background worker and drained by the UI thread each frame.
#[derive(Debug)]
pub enum WorkerEvent {
    MonitorsListed(Vec<MonitorDescriptor>),
    Captured(ImageRegion),
    OverlaySnapshotReady(DesktopSnapshot),
    ClipboardCopied(String),
    PngSaved(PathBuf),
    XlsxSaved(PathBuf),
    OcrCompleted {
        engine_name: &'static str,
        document: RecognizedDocument,
    },
    ExportCompleted {
        format: ExportFormat,
        payload: ExportPayload,
    },
    Error(String),
}

/// Handle owned by the UI application to dispatch background jobs and poll results.
pub struct BackgroundWorker {
    cmd_tx: Sender<WorkerCommand>,
    evt_rx: Receiver<WorkerEvent>,
    ocr_engine_name: &'static str,
    join_handle: Option<JoinHandle<()>>,
}

impl BackgroundWorker {
    /// Spawns the background worker thread and attaches an [`egui::Context`] repaint notifier.
    pub fn spawn(egui_ctx: egui::Context) -> Self {
        let (cmd_tx, cmd_rx) = unbounded::<WorkerCommand>();
        let (evt_tx, evt_rx) = unbounded::<WorkerEvent>();

        let ocr_engine: Box<dyn OcrEngine> = default_platform_ocr_engine();
        let ocr_engine_name = ocr_engine.display_name();

        let join_handle = thread::Builder::new()
            .name("snap-grid-worker".to_owned())
            .spawn(move || {
                let capturer = XcapCapturer::new();
                info!(
                    ocr_engine = ocr_engine.id(),
                    "Background worker thread started"
                );

                while let Ok(cmd) = cmd_rx.recv() {
                    let event = match cmd {
                        WorkerCommand::ListMonitors => match capturer.list_monitors() {
                            Ok(monitors) => WorkerEvent::MonitorsListed(monitors),
                            Err(err) => WorkerEvent::Error(err.to_string()),
                        },
                        WorkerCommand::CapturePrimary => match capturer.capture_primary() {
                            Ok(region) => WorkerEvent::Captured(region),
                            Err(err) => WorkerEvent::Error(err.to_string()),
                        },
                        WorkerCommand::CaptureAllForOverlay => match capturer.capture_all_monitors()
                        {
                            Ok(snapshot) => WorkerEvent::OverlaySnapshotReady(snapshot),
                            Err(err) => WorkerEvent::Error(err.to_string()),
                        },
                        WorkerCommand::CopyImage(region) => match clipboard::copy_image(&region) {
                            Ok(()) => WorkerEvent::ClipboardCopied(format!(
                                "已复制 {}×{} 图像到剪贴板",
                                region.width, region.height
                            )),
                            Err(err) => WorkerEvent::Error(err.to_string()),
                        },
                        WorkerCommand::PasteImageFromClipboard => match clipboard::paste_image() {
                            Ok(region) => WorkerEvent::Captured(region),
                            Err(err) => WorkerEvent::Error(format!(
                                "剪贴板中无可用图片（{err}）；如需粘贴文字请先点击目标输入框再按 Ctrl+V"
                            )),
                        },
                        WorkerCommand::CopyText(text) => match clipboard::copy_text(&text) {
                            Ok(()) => WorkerEvent::ClipboardCopied(format!(
                                "已复制 {} 个字符到剪贴板",
                                text.chars().count()
                            )),
                            Err(err) => WorkerEvent::Error(err.to_string()),
                        },
                        WorkerCommand::CopyHtml { html, alt_text } => {
                            match clipboard::copy_html(&html, &alt_text) {
                                Ok(()) => WorkerEvent::ClipboardCopied(
                                    "已复制 HTML（含纯文本回退）到剪贴板".to_owned(),
                                ),
                                Err(err) => WorkerEvent::Error(err.to_string()),
                            }
                        }
                        WorkerCommand::SavePng { image, path } => match image.save_png(&path) {
                            Ok(()) => WorkerEvent::PngSaved(path),
                            Err(err) => WorkerEvent::Error(err.to_string()),
                        },
                        WorkerCommand::SaveXlsx { table, path } => {
                            match export_table_xlsx_file(&table, &path) {
                                Ok(()) => WorkerEvent::XlsxSaved(path),
                                Err(err) => WorkerEvent::Error(err.to_string()),
                            }
                        }
                        WorkerCommand::RunOcr {
                            image,
                            options,
                            vision_config,
                        } => {
                            if let Some(cfg) = vision_config {
                                let engine = OpenAiVisionOcrEngine::new(cfg);
                                match engine.recognize(&image, &options) {
                                    Ok(document) => WorkerEvent::OcrCompleted {
                                        engine_name: engine.display_name(),
                                        document,
                                    },
                                    Err(err) => WorkerEvent::Error(err.to_string()),
                                }
                            } else {
                                match ocr_engine.recognize(&image, &options) {
                                    Ok(document) => WorkerEvent::OcrCompleted {
                                        engine_name: ocr_engine.display_name(),
                                        document,
                                    },
                                    Err(err) => WorkerEvent::Error(err.to_string()),
                                }
                            }
                        }
                        WorkerCommand::ExportDocument { document, format } => {
                            match export_document(&document, format) {
                                Ok(payload) => WorkerEvent::ExportCompleted { format, payload },
                                Err(err) => WorkerEvent::Error(err.to_string()),
                            }
                        }
                        WorkerCommand::Shutdown => {
                            debug!("Background worker received shutdown signal");
                            break;
                        }
                    };

                    if let WorkerEvent::Error(ref msg) = event {
                        error!(error = %msg, "Worker task failed");
                    }

                    if evt_tx.send(event).is_err() {
                        break;
                    }
                    egui_ctx.request_repaint();
                }
            })
            .expect("failed to spawn snap-grid background worker thread");

        Self {
            cmd_tx,
            evt_rx,
            ocr_engine_name,
            join_handle: Some(join_handle),
        }
    }

    pub fn ocr_engine_name(&self) -> &'static str {
        self.ocr_engine_name
    }

    pub fn send(&self, cmd: WorkerCommand) {
        let _ = self.cmd_tx.send(cmd);
    }

    pub fn try_recv(&self) -> Option<WorkerEvent> {
        self.evt_rx.try_recv().ok()
    }
}

impl Drop for BackgroundWorker {
    fn drop(&mut self) {
        let _ = self.cmd_tx.send(WorkerCommand::Shutdown);
        if let Some(handle) = self.join_handle.take() {
            let _ = handle.join();
        }
    }
}
