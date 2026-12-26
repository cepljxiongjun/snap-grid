//! Zero-LGPL native global hotkey integration.
//!
//! - **Windows**: Native Win32 `RegisterHotKey` / `WM_HOTKEY` on a dedicated message-loop thread.
//! - **Linux**: Pure-Rust X11 `XGrabKey` via `x11rb` (MIT / Apache-2.0) on a background thread
//!   (handling CapsLock/NumLock masks cleanly), with graceful fallback under headless or pure Wayland.
//! - **macOS / fallback**: Clean trait fallback ready for `CGEventTap` / Carbon shortcuts.

use crossbeam_channel::{Receiver, Sender, unbounded};
use tracing::info;

use crate::worker::CaptureTrigger;

/// High-level actions triggered by system-wide keyboard shortcuts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HotkeyAction {
    CaptureRegion,
    CaptureTableOcr,
    CaptureFormulaOcr,
    ToggleLastPin,
}

/// Declarative shortcut descriptor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HotkeyBinding {
    pub action: HotkeyAction,
    pub shortcut: String,
}

/// Normalized platform-independent shortcut parsed from strings like `"Ctrl+Shift+A"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParsedShortcut {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub super_key: bool,
    pub key: ShortcutKey,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShortcutKey {
    Char(char),
    Function(u8), // F1..=F12
}

/// Parses a human-readable shortcut string such as `"Ctrl+Shift+A"` or `"Alt+F1"`.
pub fn parse_shortcut(spec: &str) -> Option<ParsedShortcut> {
    let mut ctrl = false;
    let mut shift = false;
    let mut alt = false;
    let mut super_key = false;
    let mut key = None;

    for raw in spec.split('+').map(str::trim).filter(|s| !s.is_empty()) {
        let upper = raw.to_ascii_uppercase();
        match upper.as_str() {
            "CTRL" | "CONTROL" => ctrl = true,
            "SHIFT" => shift = true,
            "ALT" | "OPTION" => alt = true,
            "SUPER" | "WIN" | "META" | "CMD" | "COMMAND" => super_key = true,
            _ => {
                if let Some(rest) = upper.strip_prefix('F')
                    && let Ok(num) = rest.parse::<u8>()
                    && (1..=12).contains(&num)
                {
                    key = Some(ShortcutKey::Function(num));
                } else if upper.len() == 1 {
                    let ch = upper.chars().next()?;
                    if ch.is_ascii_alphanumeric() {
                        key = Some(ShortcutKey::Char(ch));
                    } else {
                        return None;
                    }
                } else {
                    return None;
                }
            }
        }
    }

    Some(ParsedShortcut {
        ctrl,
        shift,
        alt,
        super_key,
        key: key?,
    })
}

/// Default system-wide SnapGrid shortcuts.
pub fn default_bindings() -> Vec<HotkeyBinding> {
    vec![
        HotkeyBinding {
            action: HotkeyAction::CaptureRegion,
            shortcut: "Ctrl+Shift+A".to_owned(),
        },
        HotkeyBinding {
            action: HotkeyAction::CaptureTableOcr,
            shortcut: "Ctrl+Shift+T".to_owned(),
        },
        HotkeyBinding {
            action: HotkeyAction::CaptureFormulaOcr,
            shortcut: "Ctrl+Shift+F".to_owned(),
        },
        HotkeyBinding {
            action: HotkeyAction::ToggleLastPin,
            shortcut: "Ctrl+Shift+P".to_owned(),
        },
    ]
}

/// Platform-agnostic global shortcut manager.
pub trait HotkeyManager: Send {
    #[allow(dead_code)]
    fn backend_name(&self) -> &'static str;
    fn is_native_active(&self) -> bool;
    fn bindings(&self) -> &[HotkeyBinding];
    #[allow(dead_code)]
    fn register(&mut self, binding: HotkeyBinding);
    fn receiver(&self) -> &Receiver<HotkeyAction>;
    #[allow(dead_code)]
    fn simulate(&self, action: HotkeyAction);
}

/// Instantiates the best available native global hotkey manager for the current OS.
///
/// Registration runs asynchronously on the hotkey event thread so startup is never blocked
/// by Win32 `RegisterHotKey` or X11 keyboard mapping roundtrips.
pub fn create_platform_hotkeys(
    egui_ctx: egui::Context,
    capture_trigger: CaptureTrigger,
) -> Box<dyn HotkeyManager> {
    let defaults = default_bindings();

    #[cfg(target_os = "windows")]
    {
        match win32_hotkey::Win32HotkeyManager::start(
            defaults.clone(),
            egui_ctx.clone(),
            capture_trigger.clone(),
        ) {
            Ok(mgr) => return Box::new(mgr),
            Err(err) => {
                tracing::warn!(error = %err, "Win32 RegisterHotKey thread failed to spawn; using fallback");
            }
        }
    }

    #[cfg(target_os = "linux")]
    {
        match linux_x11_hotkey::LinuxX11HotkeyManager::start(
            defaults.clone(),
            egui_ctx.clone(),
            capture_trigger.clone(),
        ) {
            Ok(mgr) => return Box::new(mgr),
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    "Linux X11 XGrabKey thread failed to spawn; using fallback"
                );
            }
        }
    }

    let _ = (egui_ctx, capture_trigger);
    Box::new(PlaceholderHotkeyManager::new(defaults))
}

/// Fallback global hotkey manager delivering simulated events via `crossbeam-channel`.
pub struct PlaceholderHotkeyManager {
    bindings: Vec<HotkeyBinding>,
    #[allow(dead_code)]
    tx: Sender<HotkeyAction>,
    rx: Receiver<HotkeyAction>,
}

impl PlaceholderHotkeyManager {
    pub fn new(bindings: Vec<HotkeyBinding>) -> Self {
        let (tx, rx) = unbounded();
        info!(count = bindings.len(), "Initialized fallback hotkey manager");
        Self { bindings, tx, rx }
    }
}

impl HotkeyManager for PlaceholderHotkeyManager {
    fn backend_name(&self) -> &'static str {
        "Fallback (in-app simulation)"
    }

    fn is_native_active(&self) -> bool {
        false
    }

    fn bindings(&self) -> &[HotkeyBinding] {
        &self.bindings
    }

    fn register(&mut self, binding: HotkeyBinding) {
        self.bindings.push(binding);
    }

    fn receiver(&self) -> &Receiver<HotkeyAction> {
        &self.rx
    }

    fn simulate(&self, action: HotkeyAction) {
        let _ = self.tx.send(action);
    }
}

// ============================================================================
// Windows native Win32 RegisterHotKey implementation (MIT/Apache-2.0)
// ============================================================================
#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
mod win32_hotkey {
    use std::collections::HashMap;
    use std::ptr::null_mut;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::thread::{self, JoinHandle};

    use crossbeam_channel::{Receiver, Sender, unbounded};
    use tracing::{info, warn};
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey, UnregisterHotKey,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetMessageW, MSG, PostThreadMessageW, WM_HOTKEY, WM_QUIT,
    };

    use super::{HotkeyAction, HotkeyBinding, HotkeyManager, ShortcutKey, parse_shortcut};
    use crate::worker::CaptureTrigger;

    pub struct Win32HotkeyManager {
        bindings: Vec<HotkeyBinding>,
        #[allow(dead_code)]
    tx: Sender<HotkeyAction>,
        rx: Receiver<HotkeyAction>,
        thread_id: Arc<AtomicU32>,
        active: Arc<AtomicBool>,
        handle: Option<JoinHandle<()>>,
    }

    impl Win32HotkeyManager {
        pub fn start(
            bindings: Vec<HotkeyBinding>,
            egui_ctx: egui::Context,
            capture_trigger: CaptureTrigger,
        ) -> Result<Self, String> {
            let (tx, rx) = unbounded();
            let thread_id = Arc::new(AtomicU32::new(0));
            let active = Arc::new(AtomicBool::new(false));

            let bg_bindings = bindings.clone();
            let bg_tx = tx.clone();
            let bg_tid = Arc::clone(&thread_id);
            let bg_active = Arc::clone(&active);

            let handle = thread::Builder::new()
                .name("snap-grid-win32-hotkey".to_owned())
                .spawn(move || unsafe {
                    let tid = GetCurrentThreadId();
                    bg_tid.store(tid, Ordering::SeqCst);

                    let mut id_map: HashMap<i32, HotkeyAction> = HashMap::new();
                    let mut registered_ids = Vec::new();

                    for (idx, binding) in bg_bindings.iter().enumerate() {
                        let id = (idx as i32) + 1;
                        let Some(parsed) = parse_shortcut(&binding.shortcut) else {
                            warn!(shortcut = %binding.shortcut, "Skipping invalid hotkey syntax");
                            continue;
                        };
                        let mut mods = MOD_NOREPEAT;
                        if parsed.ctrl {
                            mods |= MOD_CONTROL;
                        }
                        if parsed.shift {
                            mods |= MOD_SHIFT;
                        }
                        if parsed.alt {
                            mods |= MOD_ALT;
                        }
                        if parsed.super_key {
                            mods |= MOD_WIN;
                        }
                        let vk = match parsed.key {
                            ShortcutKey::Char(ch) => ch as u32,
                            ShortcutKey::Function(n) => 0x70 + u32::from(n - 1), // VK_F1 = 0x70
                        };

                        if RegisterHotKey(null_mut(), id, mods, vk) != 0 {
                            id_map.insert(id, binding.action);
                            registered_ids.push(id);
                        } else {
                            warn!(
                                shortcut = %binding.shortcut,
                                action = ?binding.action,
                                "RegisterHotKey failed (already claimed by another app?)"
                            );
                        }
                    }

                    if registered_ids.is_empty() {
                        warn!("No Win32 hotkeys could be registered");
                        return;
                    }

                    bg_active.store(true, Ordering::SeqCst);
                    info!(
                        count = registered_ids.len(),
                        "Registered Win32 global hotkeys via RegisterHotKey"
                    );
                    egui_ctx.request_repaint();

                    let mut msg: MSG = std::mem::zeroed();
                    while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                        if msg.message == WM_HOTKEY {
                            let id = msg.wParam as i32;
                            if let Some(&action) = id_map.get(&id) {
                                if action == HotkeyAction::CaptureRegion {
                                    // Trigger capture directly from the Win32 hotkey thread for
                                    // minimal latency (skips extra UI-thread wakeup roundtrip).
                                    capture_trigger.trigger_overlay_capture();
                                } else {
                                    let _ = bg_tx.send(action);
                                    egui_ctx.request_repaint();
                                }
                            }
                        }
                    }

                    for id in registered_ids {
                        UnregisterHotKey(null_mut(), id);
                    }
                    bg_active.store(false, Ordering::SeqCst);
                })
                .map_err(|e| e.to_string())?;

            Ok(Self {
                bindings,
                tx,
                rx,
                thread_id,
                active,
                handle: Some(handle),
            })
        }
    }

    impl HotkeyManager for Win32HotkeyManager {
        fn backend_name(&self) -> &'static str {
            "Win32 RegisterHotKey"
        }

        fn is_native_active(&self) -> bool {
            self.active.load(Ordering::Relaxed)
        }

        fn bindings(&self) -> &[HotkeyBinding] {
            &self.bindings
        }

        fn register(&mut self, binding: HotkeyBinding) {
            self.bindings.push(binding);
        }

        fn receiver(&self) -> &Receiver<HotkeyAction> {
            &self.rx
        }

        fn simulate(&self, action: HotkeyAction) {
            let _ = self.tx.send(action);
        }
    }

    impl Drop for Win32HotkeyManager {
        fn drop(&mut self) {
            let tid = self.thread_id.load(Ordering::SeqCst);
            if tid != 0 {
                unsafe {
                    PostThreadMessageW(tid, WM_QUIT, 0, 0);
                }
            }
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }
}

// ============================================================================
// Linux pure-Rust X11 XGrabKey implementation (x11rb, MIT/Apache-2.0)
// ============================================================================
#[cfg(target_os = "linux")]
mod linux_x11_hotkey {
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;

    use crossbeam_channel::{Receiver, Sender, unbounded};
    use tracing::{debug, info, warn};
    use x11rb::connection::Connection;
    use x11rb::protocol::Event;
    use x11rb::protocol::xproto::{ConnectionExt, GrabMode, KeyButMask, ModMask};

    use super::{HotkeyAction, HotkeyBinding, HotkeyManager, ShortcutKey, parse_shortcut};
    use crate::worker::CaptureTrigger;

    pub struct LinuxX11HotkeyManager {
        bindings: Vec<HotkeyBinding>,
        #[allow(dead_code)]
    tx: Sender<HotkeyAction>,
        rx: Receiver<HotkeyAction>,
        active: Arc<AtomicBool>,
    }

    impl LinuxX11HotkeyManager {
        pub fn start(
            bindings: Vec<HotkeyBinding>,
            egui_ctx: egui::Context,
            capture_trigger: CaptureTrigger,
        ) -> Result<Self, String> {
            let (tx, rx) = unbounded();
            let active = Arc::new(AtomicBool::new(false));
            let bg_bindings = bindings.clone();
            let bg_tx = tx.clone();
            let bg_active = Arc::clone(&active);

            thread::Builder::new()
                .name("snap-grid-x11-hotkey".to_owned())
                .spawn(move || {
                    let Ok((conn, screen_num)) = x11rb::connect(None) else {
                        debug!("Linux X11 XGrabKey unavailable (headless or pure Wayland)");
                        return;
                    };
                    let root = conn.setup().roots[screen_num].root;
                    let min_kc = conn.setup().min_keycode;
                    let max_kc = conn.setup().max_keycode;

                    let Ok(cookie) = conn.get_keyboard_mapping(
                        min_kc,
                        max_kc.saturating_sub(min_kc).saturating_add(1),
                    ) else {
                        return;
                    };
                    let Ok(mapping) = cookie.reply() else {
                        return;
                    };

                    let syms_per_code = mapping.keysyms_per_keycode as usize;
                    let mut registered: HashMap<(u8, u16), HotkeyAction> = HashMap::new();

                    // Grab across all combinations of CapsLock (LOCK) and NumLock (M2).
                    let lock_variants = [
                        ModMask::from(0u16),
                        ModMask::LOCK,
                        ModMask::M2,
                        ModMask::LOCK | ModMask::M2,
                    ];

                    for binding in &bg_bindings {
                        let Some(parsed) = parse_shortcut(&binding.shortcut) else {
                            continue;
                        };
                        let target_sym = shortcut_key_to_x11_keysym(parsed.key);
                        let Some(keycode) =
                            find_keycode(&mapping.keysyms, syms_per_code, min_kc, target_sym)
                        else {
                            warn!(shortcut = %binding.shortcut, "Could not resolve X11 keycode");
                            continue;
                        };

                        let mut base_mask = ModMask::from(0u16);
                        if parsed.ctrl {
                            base_mask |= ModMask::CONTROL;
                        }
                        if parsed.shift {
                            base_mask |= ModMask::SHIFT;
                        }
                        if parsed.alt {
                            base_mask |= ModMask::M1;
                        }
                        if parsed.super_key {
                            base_mask |= ModMask::M4;
                        }

                        for lock_mask in lock_variants {
                            let _ = conn.grab_key(
                                false,
                                root,
                                base_mask | lock_mask,
                                keycode,
                                GrabMode::ASYNC,
                                GrabMode::ASYNC,
                            );
                        }
                        registered.insert((keycode, u16::from(base_mask)), binding.action);
                    }

                    if conn.flush().is_err() || registered.is_empty() {
                        return;
                    }

                    bg_active.store(true, Ordering::SeqCst);
                    info!(
                        count = registered.len(),
                        "Registered Linux X11 global hotkeys via x11rb XGrabKey"
                    );
                    egui_ctx.request_repaint();

                    let clean_mask = u16::from(
                        KeyButMask::CONTROL
                            | KeyButMask::SHIFT
                            | KeyButMask::MOD1
                            | KeyButMask::MOD4,
                    );
                    while let Ok(event) = conn.wait_for_event() {
                        if let Event::KeyPress(kp) = event {
                            let mods = u16::from(kp.state) & clean_mask;
                            if let Some(&action) = registered.get(&(kp.detail, mods)) {
                                if action == HotkeyAction::CaptureRegion {
                                    capture_trigger.trigger_overlay_capture();
                                } else {
                                    let _ = bg_tx.send(action);
                                    egui_ctx.request_repaint();
                                }
                            }
                        }
                    }
                    debug!("Linux X11 hotkey event loop ended");
                    bg_active.store(false, Ordering::SeqCst);
                })
                .map_err(|e| e.to_string())?;

            Ok(Self {
                bindings,
                tx,
                rx,
                active,
            })
        }
    }

    fn shortcut_key_to_x11_keysym(key: ShortcutKey) -> u32 {
        match key {
            ShortcutKey::Char(ch) => ch.to_ascii_lowercase() as u32,
            ShortcutKey::Function(n) => 0xFFBE + u32::from(n - 1), // XK_F1 = 0xFFBE
        }
    }

    fn find_keycode(keysyms: &[u32], syms_per_code: usize, min_kc: u8, target: u32) -> Option<u8> {
        if syms_per_code == 0 {
            return None;
        }
        for (idx, chunk) in keysyms.chunks_exact(syms_per_code).enumerate() {
            if chunk.iter().take(2).any(|&sym| sym == target) {
                return u8::try_from(usize::from(min_kc) + idx).ok();
            }
        }
        None
    }

    impl HotkeyManager for LinuxX11HotkeyManager {
        fn backend_name(&self) -> &'static str {
            "Linux X11 XGrabKey (x11rb)"
        }

        fn is_native_active(&self) -> bool {
            self.active.load(Ordering::Relaxed)
        }

        fn bindings(&self) -> &[HotkeyBinding] {
            &self.bindings
        }

        fn register(&mut self, binding: HotkeyBinding) {
            self.bindings.push(binding);
        }

        fn receiver(&self) -> &Receiver<HotkeyAction> {
            &self.rx
        }

        fn simulate(&self, action: HotkeyAction) {
            let _ = self.tx.send(action);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_shortcuts() {
        let parsed = parse_shortcut("Ctrl+Shift+A").expect("valid shortcut");
        assert!(parsed.ctrl && parsed.shift && !parsed.alt && !parsed.super_key);
        assert_eq!(parsed.key, ShortcutKey::Char('A'));

        let fn_key = parse_shortcut("Alt+F12").expect("valid function shortcut");
        assert!(fn_key.alt && !fn_key.ctrl);
        assert_eq!(fn_key.key, ShortcutKey::Function(12));

        assert!(parse_shortcut("Ctrl+Shift+").is_none());
    }
}
