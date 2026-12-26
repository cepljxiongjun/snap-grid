//! Background worker runtime communicating with the `egui` UI thread exclusively
//! through in-process [`crossbeam_channel`] queues (no IPC, no UI blocking).
//!
//! Uses **two** dedicated background lanes:
//! 1. `snap-grid-capture`: ultra-low-latency screen capture & off-thread `ColorImage`
//!    preparation — never blocked by OCR network calls, PNG encoding, or file I/O.
//! 2. `snap-grid-worker`: OCR (Windows OCR / Qwen-VL), multi-format export, PNG/XLSX
//!    saving, and clipboard operations.

use std::path::PathBuf;
use std::thread::{self, JoinHandle};
use std::time::Instant;

use core_capture::{MonitorCapture, ScreenCapturer, XcapCapturer};
use core_export::{ExportFormat, ExportPayload, export_document, export_table_xlsx_file};
use core_models::{ImageRegion, MonitorDescriptor, RecognizedDocument, TableDocument};
use core_ocr::{
    OcrEngine, OcrOptions, OpenAiVisionOcrEngine, VisionApiConfig, default_platform_ocr_engine,
};
use crossbeam_channel::{Receiver, Sender, unbounded};
use egui::ColorImage;
use tracing::{debug, error, info};

use crate::clipboard;

/// A captured monitor paired with its pre-built `egui::ColorImage` ready for zero-copy
/// GPU upload on the UI thread.
pub struct PreparedMonitorCapture {
    pub capture: MonitorCapture,
    pub color_image: ColorImage,
}

/// Complete frozen multi-monitor snapshot prepared off the UI thread with timing metrics.
pub struct PreparedOverlaySnapshot {
    pub monitors: Vec<PreparedMonitorCapture>,
    pub triggered_at: Instant,
    pub capture_ms: u128,
    pub color_image_ms: u128,
}

impl std::fmt::Debug for PreparedOverlaySnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreparedOverlaySnapshot")
            .field("monitors", &self.monitors.len())
            .field("capture_ms", &self.capture_ms)
            .field("color_image_ms", &self.color_image_ms)
            .finish()
    }
}

/// Commands processed exclusively by the high-priority `snap-grid-capture` lane.
#[derive(Debug)]
enum CaptureCommand {
    ListMonitors,
    CapturePrimary,
    CaptureAllForOverlay { triggered_at: Instant },
    Shutdown,
}

/// Lightweight cloneable handle allowing global hotkey and system tray threads to
/// start screen capture directly on the OS event thread without waiting for a UI roundtrip.
#[derive(Clone)]
pub struct CaptureTrigger {
    capture_tx: Sender<CaptureCommand>,
}

impl CaptureTrigger {
    pub fn trigger_overlay_capture(&self) {
        let _ = self.capture_tx.send(CaptureCommand::CaptureAllForOverlay {
            triggered_at: Instant::now(),
        });
    }
}

/// Commands sent from the UI main thread to the background worker runtime.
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

/// Events produced by background threads and drained by the UI thread each frame.
#[derive(Debug)]
pub enum WorkerEvent {
    MonitorsListed(Vec<MonitorDescriptor>),
    Captured(ImageRegion),
    OverlaySnapshotReady(PreparedOverlaySnapshot),
    ClipboardCopied(String),
    PngSaved(PathBuf),
    XlsxSaved(PathBuf),
    OcrCompleted {
        engine_name: &'static str,
        document: RecognizedDocument,
    },
    OcrTableSkipped {
        engine_name: &'static str,
        reason: String,
    },
    ExportCompleted {
        format: ExportFormat,
        payload: ExportPayload,
    },
    Error(String),
}

/// Handle owned by the UI application to dispatch background jobs and poll results.
pub struct BackgroundWorker {
    capture_tx: Sender<CaptureCommand>,
    cmd_tx: Sender<WorkerCommand>,
    evt_rx: Receiver<WorkerEvent>,
    ocr_engine_name: &'static str,
    capture_handle: Option<JoinHandle<()>>,
    worker_handle: Option<JoinHandle<()>>,
}

impl BackgroundWorker {
    /// Spawns both the dedicated capture thread and the general OCR/IO worker thread.
    pub fn spawn(egui_ctx: egui::Context) -> Self {
        let (capture_tx, capture_rx) = unbounded::<CaptureCommand>();
        let (cmd_tx, cmd_rx) = unbounded::<WorkerCommand>();
        let (evt_tx, evt_rx) = unbounded::<WorkerEvent>();

        let ocr_engine: Box<dyn OcrEngine> = default_platform_ocr_engine();
        let ocr_engine_name = ocr_engine.display_name();

        let cap_evt_tx = evt_tx.clone();
        let cap_ctx = egui_ctx.clone();
        let capture_handle = thread::Builder::new()
            .name("snap-grid-capture".to_owned())
            .spawn(move || {
                let capturer = XcapCapturer::new();
                info!("Dedicated high-priority screen capture thread started");

                while let Ok(cmd) = capture_rx.recv() {
                    let event = match cmd {
                        CaptureCommand::ListMonitors => match capturer.list_monitors() {
                            Ok(monitors) => WorkerEvent::MonitorsListed(monitors),
                            Err(err) => WorkerEvent::Error(err.to_string()),
                        },
                        CaptureCommand::CapturePrimary => match capturer.capture_primary() {
                            Ok(region) => WorkerEvent::Captured(region),
                            Err(err) => WorkerEvent::Error(err.to_string()),
                        },
                        CaptureCommand::CaptureAllForOverlay { triggered_at } => {
                            let t_cap = Instant::now();
                            match capturer.capture_all_monitors() {
                                Ok(snapshot) => {
                                    let capture_ms = t_cap.elapsed().as_millis();
                                    let t_img = Instant::now();
                                    let monitors = build_prepared_captures(snapshot.captures);
                                    let color_image_ms = t_img.elapsed().as_millis();
                                    info!(
                                        monitors = monitors.len(),
                                        capture_ms,
                                        color_image_ms,
                                        bg_total_ms = triggered_at.elapsed().as_millis(),
                                        "Overlay snapshot captured and prepared off UI thread"
                                    );
                                    WorkerEvent::OverlaySnapshotReady(PreparedOverlaySnapshot {
                                        monitors,
                                        triggered_at,
                                        capture_ms,
                                        color_image_ms,
                                    })
                                }
                                Err(err) => WorkerEvent::Error(err.to_string()),
                            }
                        }
                        CaptureCommand::Shutdown => {
                            debug!("Capture worker received shutdown signal");
                            break;
                        }
                    };

                    if let WorkerEvent::Error(ref msg) = event {
                        error!(error = %msg, "Capture task failed");
                    }

                    if cap_evt_tx.send(event).is_err() {
                        break;
                    }
                    cap_ctx.request_repaint();
                }
            })
            .expect("failed to spawn snap-grid capture thread");

        let worker_handle = thread::Builder::new()
            .name("snap-grid-worker".to_owned())
            .spawn(move || {
                info!(
                    ocr_engine = ocr_engine.id(),
                    "Background OCR/IO worker thread started"
                );

                while let Ok(cmd) = cmd_rx.recv() {
                    let event = match cmd {
                        WorkerCommand::ListMonitors
                        | WorkerCommand::CapturePrimary
                        | WorkerCommand::CaptureAllForOverlay => continue,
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
                                    Err(core_ocr::OcrError::NotATable(reason)) => {
                                        WorkerEvent::OcrTableSkipped {
                                            engine_name: engine.display_name(),
                                            reason,
                                        }
                                    }
                                    Err(err) => WorkerEvent::Error(err.to_string()),
                                }
                            } else {
                                match ocr_engine.recognize(&image, &options) {
                                    Ok(document) => WorkerEvent::OcrCompleted {
                                        engine_name: ocr_engine.display_name(),
                                        document,
                                    },
                                    Err(core_ocr::OcrError::NotATable(reason)) => {
                                        WorkerEvent::OcrTableSkipped {
                                            engine_name: ocr_engine.display_name(),
                                            reason,
                                        }
                                    }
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
            capture_tx,
            cmd_tx,
            evt_rx,
            ocr_engine_name,
            capture_handle: Some(capture_handle),
            worker_handle: Some(worker_handle),
        }
    }

    pub fn capture_trigger(&self) -> CaptureTrigger {
        CaptureTrigger {
            capture_tx: self.capture_tx.clone(),
        }
    }

    pub fn ocr_engine_name(&self) -> &'static str {
        self.ocr_engine_name
    }

    pub fn send(&self, cmd: WorkerCommand) {
        match cmd {
            WorkerCommand::ListMonitors => {
                let _ = self.capture_tx.send(CaptureCommand::ListMonitors);
            }
            WorkerCommand::CapturePrimary => {
                let _ = self.capture_tx.send(CaptureCommand::CapturePrimary);
            }
            WorkerCommand::CaptureAllForOverlay => {
                let _ = self.capture_tx.send(CaptureCommand::CaptureAllForOverlay {
                    triggered_at: Instant::now(),
                });
            }
            other => {
                let _ = self.cmd_tx.send(other);
            }
        }
    }

    pub fn try_recv(&self) -> Option<WorkerEvent> {
        self.evt_rx.try_recv().ok()
    }
}

impl Drop for BackgroundWorker {
    fn drop(&mut self) {
        let _ = self.capture_tx.send(CaptureCommand::Shutdown);
        let _ = self.cmd_tx.send(WorkerCommand::Shutdown);
        if let Some(handle) = self.capture_handle.take() {
            let _ = handle.join();
        }
        if let Some(handle) = self.worker_handle.take() {
            let _ = handle.join();
        }
    }
}

/// Converts opaque RGBA desktop snapshots into `egui::ColorImage` using the branchless
/// `from_rgba_premultiplied` fast path (in parallel across monitors when 2+ monitors exist).
fn build_prepared_captures(captures: Vec<MonitorCapture>) -> Vec<PreparedMonitorCapture> {
    if captures.len() <= 1 {
        return captures
            .into_iter()
            .map(|capture| {
                let color_image = ColorImage::from_rgba_premultiplied(
                    [capture.image.width as usize, capture.image.height as usize],
                    &capture.image.rgba,
                );
                PreparedMonitorCapture {
                    capture,
                    color_image,
                }
            })
            .collect();
    }

    thread::scope(|scope| {
        let jobs: Vec<_> = captures
            .into_iter()
            .map(|capture| {
                scope.spawn(move || {
                    let color_image = ColorImage::from_rgba_premultiplied(
                        [capture.image.width as usize, capture.image.height as usize],
                        &capture.image.rgba,
                    );
                    PreparedMonitorCapture {
                        capture,
                        color_image,
                    }
                })
            })
            .collect();

        jobs.into_iter().filter_map(|j| j.join().ok()).collect()
    })
}
