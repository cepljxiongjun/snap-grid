//! System tray placeholder abstraction.
//!
//! Designed to stay free of LGPL GUI toolkits (such as GTK on Linux):
//! - Windows: native Win32 `Shell_NotifyIconW`
//! - macOS: native `NSStatusBar` / `NSStatusItem`
//! - Linux: pure-Rust D-Bus StatusNotifierItem (`ksni` / `zbus`)

use crossbeam_channel::{Receiver, Sender, unbounded};
use tracing::info;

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
    fn is_active(&self) -> bool;
    fn receiver(&self) -> &Receiver<TrayAction>;
    fn trigger_for_test(&self, action: TrayAction);
}

/// Placeholder system tray host wired over `crossbeam-channel`.
pub struct PlaceholderTrayHost {
    tx: Sender<TrayAction>,
    rx: Receiver<TrayAction>,
    active: bool,
}

impl PlaceholderTrayHost {
    pub fn initialize() -> Self {
        let (tx, rx) = unbounded();
        info!("Initialized placeholder system tray host (platform backend TBD)");
        Self {
            tx,
            rx,
            active: true,
        }
    }
}

impl TrayHost for PlaceholderTrayHost {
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
