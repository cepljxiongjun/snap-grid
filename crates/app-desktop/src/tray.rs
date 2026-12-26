//! Zero-LGPL native system tray integration.
//!
//! - **Windows**: Native Win32 `Shell_NotifyIconW` on a dedicated hidden message-window thread
//!   with an in-memory 16x16 icon, left-click capture, and native popup context menu.
//! - **Linux**: Pure-Rust D-Bus `org.kde.StatusNotifierItem` via `zbus` (MIT, zero GTK/LGPL),
//!   with automatic fallback when no session D-Bus / StatusNotifierWatcher is running.
//! - **macOS / fallback**: Clean trait fallback ready for `NSStatusBar`.

use crossbeam_channel::{Receiver, Sender, unbounded};
use tracing::info;

use crate::worker::CaptureTrigger;

/// Actions emitted when the user interacts with the system tray icon or menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum TrayAction {
    StartRegionCapture,
    ToggleMainWindow,
    OpenSettings,
    Quit,
}

/// Platform-agnostic system tray controller.
pub trait TrayHost: Send {
    #[allow(dead_code)]
    fn backend_name(&self) -> &'static str;
    fn is_active(&self) -> bool;
    fn receiver(&self) -> &Receiver<TrayAction>;
    #[allow(dead_code)]
    fn trigger_for_test(&self, action: TrayAction);
}

/// Instantiates the best available native zero-LGPL system tray host for the current OS.
///
/// Registration runs asynchronously on the tray background thread so app startup is never
/// blocked by `Shell_NotifyIconW` / `explorer.exe` IPC or D-Bus roundtrips.
pub fn create_platform_tray(
    egui_ctx: egui::Context,
    capture_trigger: CaptureTrigger,
) -> Box<dyn TrayHost> {
    #[cfg(target_os = "windows")]
    {
        match win32_tray::Win32TrayHost::start(egui_ctx.clone(), capture_trigger.clone()) {
            Ok(host) => return Box::new(host),
            Err(err) => {
                tracing::warn!(error = %err, "Win32 system tray thread failed to spawn; using fallback");
            }
        }
    }

    #[cfg(target_os = "linux")]
    {
        match linux_sni_tray::LinuxSniTrayHost::start(egui_ctx.clone(), capture_trigger.clone()) {
            Ok(host) => return Box::new(host),
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    "Linux D-Bus StatusNotifierItem thread failed to spawn; using fallback tray host"
                );
            }
        }
    }

    let _ = (egui_ctx, capture_trigger);
    Box::new(PlaceholderTrayHost::initialize())
}

/// Fallback system tray host wired over `crossbeam-channel`.
pub struct PlaceholderTrayHost {
    #[allow(dead_code)]
    tx: Sender<TrayAction>,
    rx: Receiver<TrayAction>,
    active: bool,
}

impl PlaceholderTrayHost {
    pub fn initialize() -> Self {
        let (tx, rx) = unbounded();
        info!("Initialized fallback system tray host");
        Self {
            tx,
            rx,
            active: false,
        }
    }
}

impl TrayHost for PlaceholderTrayHost {
    fn backend_name(&self) -> &'static str {
        "Fallback (inactive)"
    }

    fn is_active(&self) -> bool {
        self.active
    }

    fn receiver(&self) -> &Receiver<TrayAction> {
        &self.rx
    }

    fn trigger_for_test(&self, action: TrayAction) {
        let _ = self.tx.send(action);
    }
}

// ============================================================================
// Windows native Win32 Shell_NotifyIconW implementation (MIT/Apache-2.0)
// ============================================================================
#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
mod win32_tray {
    use std::ptr::{null, null_mut};
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
    use std::sync::Arc;
    use std::thread::{self, JoinHandle};

    use crossbeam_channel::{Receiver, Sender, unbounded};
    use tracing::info;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Shell::{
        NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreateIcon, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon,
        DestroyMenu, DispatchMessageW, GetCursorPos, GetMessageW, HICON, MF_SEPARATOR, MF_STRING,
        MSG, PostMessageW, PostQuitMessage, RegisterClassW, SetForegroundWindow, TPM_BOTTOMALIGN,
        TPM_LEFTALIGN, TrackPopupMenu, TranslateMessage, WM_CLOSE, WM_COMMAND, WM_DESTROY,
        WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_RBUTTONUP, WM_USER, WNDCLASSW,
    };

    use super::{TrayAction, TrayHost};
    use crate::worker::CaptureTrigger;

    const WM_TRAY_ICON: u32 = WM_USER + 101;
    const TRAY_UID: u32 = 1;
    const CMD_CAPTURE: usize = 1001;
    const CMD_SHOW: usize = 1002;
    const CMD_QUIT: usize = 1003;

    struct CallbackState {
        #[allow(dead_code)]
    tx: Sender<TrayAction>,
        egui_ctx: egui::Context,
        capture_trigger: CaptureTrigger,
    }

    static CALLBACK_STATE: OnceLock<CallbackState> = OnceLock::new();

    pub struct Win32TrayHost {
        #[allow(dead_code)]
    tx: Sender<TrayAction>,
        rx: Receiver<TrayAction>,
        hwnd: Arc<AtomicIsize>,
        active: Arc<AtomicBool>,
        handle: Option<JoinHandle<()>>,
    }

    impl Win32TrayHost {
        pub fn start(
            egui_ctx: egui::Context,
            capture_trigger: CaptureTrigger,
        ) -> Result<Self, String> {
            let (tx, rx) = unbounded();
            let _ = CALLBACK_STATE.set(CallbackState {
                tx: tx.clone(),
                egui_ctx: egui_ctx.clone(),
                capture_trigger,
            });

            let hwnd_cell = Arc::new(AtomicIsize::new(0));
            let active = Arc::new(AtomicBool::new(false));

            let hwnd_bg = Arc::clone(&hwnd_cell);
            let active_bg = Arc::clone(&active);
            let repaint_ctx = egui_ctx;

            let handle = thread::Builder::new()
                .name("snap-grid-win32-tray".to_owned())
                .spawn(move || unsafe {
                    let hinstance = GetModuleHandleW(null());
                    let class_name = wide_null("SnapGridTrayWindowClass");
                    let wc = WNDCLASSW {
                        lpfnWndProc: Some(tray_wnd_proc),
                        hInstance: hinstance,
                        lpszClassName: class_name.as_ptr(),
                        ..std::mem::zeroed()
                    };
                    RegisterClassW(&wc);

                    let hwnd = CreateWindowExW(
                        0,
                        class_name.as_ptr(),
                        wide_null("SnapGridTray").as_ptr(),
                        0,
                        0,
                        0,
                        0,
                        0,
                        null_mut(),
                        null_mut(),
                        hinstance,
                        null(),
                    );
                    if hwnd.is_null() {
                        tracing::warn!("Win32 tray CreateWindowExW failed");
                        return;
                    }

                    hwnd_bg.store(hwnd as isize, Ordering::SeqCst);

                    let hicon = create_snapgrid_icon();
                    let mut nid = NOTIFYICONDATAW {
                        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                        hWnd: hwnd,
                        uID: TRAY_UID,
                        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
                        uCallbackMessage: WM_TRAY_ICON,
                        hIcon: hicon,
                        ..Default::default()
                    };
                    let tip = wide_null("SnapGrid — 跨平台截图与 OCR");
                    let copy_len = tip.len().min(nid.szTip.len());
                    nid.szTip[..copy_len].copy_from_slice(&tip[..copy_len]);

                    let added = Shell_NotifyIconW(NIM_ADD, &nid) != 0;
                    if !added {
                        if !hicon.is_null() {
                            DestroyIcon(hicon);
                        }
                        tracing::warn!("Win32 Shell_NotifyIconW(NIM_ADD) failed");
                        return;
                    }

                    active_bg.store(true, Ordering::SeqCst);
                    info!("Win32 native system tray icon registered");
                    repaint_ctx.request_repaint();

                    let mut msg: MSG = std::mem::zeroed();
                    while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                        TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }

                    Shell_NotifyIconW(NIM_DELETE, &nid);
                    if !hicon.is_null() {
                        DestroyIcon(hicon);
                    }
                    active_bg.store(false, Ordering::SeqCst);
                })
                .map_err(|e| e.to_string())?;

            Ok(Self {
                tx,
                rx,
                hwnd: hwnd_cell,
                active,
                handle: Some(handle),
            })
        }
    }

    impl TrayHost for Win32TrayHost {
        fn backend_name(&self) -> &'static str {
            "Win32 Shell_NotifyIconW"
        }

        fn is_active(&self) -> bool {
            self.active.load(Ordering::Relaxed)
        }

        fn receiver(&self) -> &Receiver<TrayAction> {
            &self.rx
        }

        fn trigger_for_test(&self, action: TrayAction) {
            let _ = self.tx.send(action);
        }
    }

    impl Drop for Win32TrayHost {
        fn drop(&mut self) {
            let raw = self.hwnd.load(Ordering::SeqCst);
            if raw != 0 {
                unsafe {
                    PostMessageW(raw as HWND, WM_CLOSE, 0, 0);
                }
            }
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }

    unsafe extern "system" fn tray_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_TRAY_ICON => {
                let event = (lparam & 0xFFFF) as u32;
                match event {
                    WM_LBUTTONUP => emit_action(TrayAction::StartRegionCapture),
                    WM_LBUTTONDBLCLK => emit_action(TrayAction::ToggleMainWindow),
                    WM_RBUTTONUP => unsafe { show_context_menu(hwnd) },
                    _ => {}
                }
                0
            }
            WM_COMMAND => {
                let cmd = wparam & 0xFFFF;
                match cmd {
                    CMD_CAPTURE => emit_action(TrayAction::StartRegionCapture),
                    CMD_SHOW => emit_action(TrayAction::ToggleMainWindow),
                    CMD_QUIT => emit_action(TrayAction::Quit),
                    _ => {}
                }
                0
            }
            WM_CLOSE | WM_DESTROY => unsafe {
                PostQuitMessage(0);
                0
            },
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    fn emit_action(action: TrayAction) {
        if let Some(state) = CALLBACK_STATE.get() {
            if action == TrayAction::StartRegionCapture {
                state.capture_trigger.trigger_overlay_capture();
                return;
            }
            let _ = state.tx.send(action);
            state.egui_ctx.request_repaint();
        }
    }

    unsafe fn show_context_menu(hwnd: HWND) {
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            AppendMenuW(menu, MF_STRING, CMD_CAPTURE, wide_null("冻结截屏 (Ctrl+Shift+A)").as_ptr());
            AppendMenuW(menu, MF_STRING, CMD_SHOW, wide_null("显示 SnapGrid 主窗口").as_ptr());
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            AppendMenuW(menu, MF_STRING, CMD_QUIT, wide_null("退出").as_ptr());

            let mut pt = POINT { x: 0, y: 0 };
            GetCursorPos(&mut pt);
            SetForegroundWindow(hwnd);
            TrackPopupMenu(
                menu,
                TPM_LEFTALIGN | TPM_BOTTOMALIGN,
                pt.x,
                pt.y,
                0,
                hwnd,
                null(),
            );
            DestroyMenu(menu);
        }
    }

    /// Generates an in-memory 16x16 BGRA SnapGrid tray icon (no external .ico asset needed).
    unsafe fn create_snapgrid_icon() -> HICON {
        const W: usize = 16;
        const H: usize = 16;
        let mut color_bgra = vec![0u8; W * H * 4];
        let and_mask = vec![0u8; (W / 8) * H];

        for y in 0..H {
            for x in 0..W {
                let border = x == 0 || x == W - 1 || y == 0 || y == H - 1;
                let grid = x == 5 || x == 10 || y == 5 || y == 10;
                let (r, g, b, a) = if border {
                    (56, 189, 248, 255) // sky-400 border
                } else if grid {
                    (224, 242, 254, 255) // crisp inner grid
                } else {
                    (15, 23, 42, 255) // slate-900 background
                };
                let off = (y * W + x) * 4;
                color_bgra[off] = b;
                color_bgra[off + 1] = g;
                color_bgra[off + 2] = r;
                color_bgra[off + 3] = a;
            }
        }

        unsafe {
            CreateIcon(
                null_mut(),
                W as i32,
                H as i32,
                1,
                32,
                and_mask.as_ptr(),
                color_bgra.as_ptr(),
            )
        }
    }

    fn wide_null(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }
}

// ============================================================================
// Linux pure-Rust D-Bus StatusNotifierItem implementation (zbus, MIT, zero GTK)
// ============================================================================
#[cfg(target_os = "linux")]
mod linux_sni_tray {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;

    use crossbeam_channel::{Receiver, Sender, unbounded};
    use tracing::{debug, info};
    use zbus::interface;

    use super::{TrayAction, TrayHost};
    use crate::worker::CaptureTrigger;

    struct SnapGridStatusNotifier {
        #[allow(dead_code)]
    tx: Sender<TrayAction>,
        egui_ctx: egui::Context,
        capture_trigger: CaptureTrigger,
    }

    #[interface(name = "org.kde.StatusNotifierItem")]
    impl SnapGridStatusNotifier {
        #[zbus(property)]
        fn category(&self) -> &str {
            "ApplicationStatus"
        }

        #[zbus(property)]
        fn id(&self) -> &str {
            "snap-grid"
        }

        #[zbus(property)]
        fn title(&self) -> &str {
            "SnapGrid"
        }

        #[zbus(property)]
        fn status(&self) -> &str {
            "Active"
        }

        #[zbus(property)]
        fn icon_name(&self) -> &str {
            "camera-photo"
        }

        #[zbus(property)]
        fn item_is_menu(&self) -> bool {
            false
        }

        fn activate(&self, _x: i32, _y: i32) {
            self.capture_trigger.trigger_overlay_capture();
        }

        fn secondary_activate(&self, _x: i32, _y: i32) {
            let _ = self.tx.send(TrayAction::ToggleMainWindow);
            self.egui_ctx.request_repaint();
        }
    }

    pub struct LinuxSniTrayHost {
        #[allow(dead_code)]
    tx: Sender<TrayAction>,
        rx: Receiver<TrayAction>,
        active: Arc<AtomicBool>,
    }

    impl LinuxSniTrayHost {
        pub fn start(
            egui_ctx: egui::Context,
            capture_trigger: CaptureTrigger,
        ) -> Result<Self, String> {
            let (tx, rx) = unbounded();
            let active = Arc::new(AtomicBool::new(false));

            let tx_bg = tx.clone();
            let active_bg = Arc::clone(&active);

            thread::Builder::new()
                .name("snap-grid-sni-tray".to_owned())
                .spawn(move || {
                    let repaint_ctx = egui_ctx.clone();
                    let result = pollster::block_on(async move {
                        let service_name =
                            format!("org.kde.StatusNotifierItem-{}-1", std::process::id());
                        let item = SnapGridStatusNotifier {
                            tx: tx_bg,
                            egui_ctx,
                            capture_trigger,
                        };
                        let conn = zbus::conn::Builder::session()
                            .name(service_name.as_str())
                            .serve_at("/StatusNotifierItem", item)
                            .build()
                            .await
                            .map_err(|e| e.to_string())?;

                        // Register with StatusNotifierWatcher if desktop shell provides one.
                        let watcher = zbus::Proxy::new(
                            &conn,
                            "org.kde.StatusNotifierWatcher",
                            "/StatusNotifierWatcher",
                            "org.kde.StatusNotifierWatcher",
                        )
                        .await
                        .map_err(|e| e.to_string())?;

                        watcher
                            .call_method("RegisterStatusNotifierItem", &(service_name.as_str(),))
                            .await
                            .map_err(|e| e.to_string())?;

                        active_bg.store(true, Ordering::SeqCst);
                        info!(%service_name, "Registered pure-Rust Linux D-Bus StatusNotifierItem");
                        repaint_ctx.request_repaint();

                        // Keep the D-Bus connection alive for the lifetime of the process.
                        std::future::pending::<()>().await;
                        Ok::<(), String>(())
                    });

                    if let Err(err) = result {
                        debug!(error = %err, "Linux D-Bus StatusNotifierItem unavailable");
                    }
                })
                .map_err(|e| e.to_string())?;

            Ok(Self { tx, rx, active })
        }
    }

    impl TrayHost for LinuxSniTrayHost {
        fn backend_name(&self) -> &'static str {
            "Linux D-Bus StatusNotifierItem (zbus)"
        }

        fn is_active(&self) -> bool {
            self.active.load(Ordering::Relaxed)
        }

        fn receiver(&self) -> &Receiver<TrayAction> {
            &self.rx
        }

        fn trigger_for_test(&self, action: TrayAction) {
            let _ = self.tx.send(action);
        }
    }
}
