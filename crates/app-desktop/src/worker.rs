//! Background worker runtime communicating with the `egui` UI thread exclusively
//! through in-process [`crossbeam_channel`] queues (no IPC, no UI blocking).

use std::path::PathBuf;
use std::thread::{self, JoinHandle};

use core_capture::{DesktopSnapshot, ScreenCapturer, XcapCapturer};
use core_export::{ExportFormat, ExportPayload, export_document};
use core_models::{ImageRegion, MonitorDescriptor, RecognizedDocument};
use core_ocr::{OcrEngine, OcrOptions, StubOcrEngine};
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
    CopyText(String),
    CopyHtml {
        html: String,
        alt_text: String,
    },
    SavePng {
        image: ImageRegion,
        path: PathBuf,
    },
    RunOcr {
        image: ImageRegion,
        options: OcrOptions,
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
    OcrCompleted(RecognizedDocument),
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
    join_handle: Option<JoinHandle<()>>,
}

impl BackgroundWorker {
    /// Spawns the background worker thread and attaches an [`egui::Context`] repaint notifier.
    pub fn spawn(egui_ctx: egui::Context) -> Self {
        let (cmd_tx, cmd_rx) = unbounded::<WorkerCommand>();
        let (evt_tx, evt_rx) = unbounded::<WorkerEvent>();

        let join_handle = thread::Builder::new()
            .name("snap-grid-worker".to_owned())
            .spawn(move || {
                let capturer = XcapCapturer::new();
                let ocr_engine: Box<dyn OcrEngine> = Box::new(StubOcrEngine::new());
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
                                "Copied {}x{} image to clipboard",
                                region.width, region.height
                            )),
                            Err(err) => WorkerEvent::Error(err.to_string()),
                        },
                        WorkerCommand::CopyText(text) => match clipboard::copy_text(&text) {
                            Ok(()) => WorkerEvent::ClipboardCopied(format!(
                                "Copied {} chars to clipboard",
                                text.len()
                            )),
                            Err(err) => WorkerEvent::Error(err.to_string()),
                        },
                        WorkerCommand::CopyHtml { html, alt_text } => {
                            match clipboard::copy_html(&html, &alt_text) {
                                Ok(()) => WorkerEvent::ClipboardCopied(
                                    "Copied HTML + fallback text to clipboard".to_owned(),
                                ),
                                Err(err) => WorkerEvent::Error(err.to_string()),
                            }
                        }
                        WorkerCommand::SavePng { image, path } => match image.save_png(&path) {
                            Ok(()) => WorkerEvent::PngSaved(path),
                            Err(err) => WorkerEvent::Error(err.to_string()),
                        },
                        WorkerCommand::RunOcr { image, options } => {
                            match ocr_engine.recognize(&image, &options) {
                                Ok(doc) => WorkerEvent::OcrCompleted(doc),
                                Err(err) => WorkerEvent::Error(err.to_string()),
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
            join_handle: Some(join_handle),
        }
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
