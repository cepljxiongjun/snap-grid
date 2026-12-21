//! Global hotkey placeholder abstraction.
//!
//! Future platform implementations:
//! - Windows: `RegisterHotKey` on a dedicated message thread
//! - macOS: Carbon `RegisterEventHotKey` / `CGEventTap`
//! - Linux: X11 `XGrabKey` / Wayland `org.freedesktop.portal.GlobalShortcuts`

use crossbeam_channel::{Receiver, Sender, unbounded};
use tracing::info;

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

/// Platform-agnostic global shortcut manager.
pub trait HotkeyManager: Send {
    fn bindings(&self) -> &[HotkeyBinding];
    #[allow(dead_code)]
    fn register(&mut self, binding: HotkeyBinding);
    fn receiver(&self) -> &Receiver<HotkeyAction>;
    fn simulate(&self, action: HotkeyAction);
}

/// Placeholder global hotkey manager delivering events via `crossbeam-channel`.
pub struct PlaceholderHotkeyManager {
    bindings: Vec<HotkeyBinding>,
    tx: Sender<HotkeyAction>,
    rx: Receiver<HotkeyAction>,
}

impl PlaceholderHotkeyManager {
    pub fn with_defaults() -> Self {
        let (tx, rx) = unbounded();
        let bindings = vec![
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
        ];
        info!(
            count = bindings.len(),
            "Initialized placeholder global hotkey manager (platform hooks TBD)"
        );
        Self { bindings, tx, rx }
    }
}

impl HotkeyManager for PlaceholderHotkeyManager {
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
