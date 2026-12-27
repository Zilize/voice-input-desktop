#[cfg(target_os = "windows")]
pub mod windows;

#[cfg(not(target_os = "windows"))]
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
#[cfg(not(target_os = "windows"))]
use tokio::sync::mpsc;
#[cfg(not(target_os = "windows"))]
use voice_input_core::config::HotkeyPreset;
use voice_input_core::injector::{TextInjector, WindowHandle};

#[derive(Debug, Clone, Copy)]
pub enum HotkeyEvent {
    Activate(WindowHandle),
    ConfirmEnter,
    CancelEsc,
}

#[cfg(target_os = "windows")]
pub use self::windows::focus::get_foreground_window;
#[cfg(target_os = "windows")]
pub use self::windows::hotkey::{start_hotkey_hook, HotkeyHandle};
#[cfg(target_os = "windows")]
pub use self::windows::injector::WindowsTextInjector;
#[cfg(target_os = "windows")]
pub use self::windows::overlay::{configure_orb_window, hide_orb_window, show_orb_no_activate};

#[cfg(not(target_os = "windows"))]
pub struct HotkeyHandle;

#[cfg(not(target_os = "windows"))]
impl HotkeyHandle {
    pub fn set_preset(&self, _preset: HotkeyPreset) {}
}

#[cfg(not(target_os = "windows"))]
pub fn start_hotkey_hook(
    _preset: HotkeyPreset,
    _listening_flag: Arc<AtomicBool>,
    _tx: mpsc::UnboundedSender<HotkeyEvent>,
) -> HotkeyHandle {
    HotkeyHandle
}

#[cfg(not(target_os = "windows"))]
pub fn get_foreground_window() -> WindowHandle {
    WindowHandle(0)
}

#[cfg(not(target_os = "windows"))]
pub fn configure_orb_window(_window: &tauri::WebviewWindow) {}

#[cfg(not(target_os = "windows"))]
pub fn show_orb_no_activate(window: &tauri::WebviewWindow) {
    let _ = window.show();
}

#[cfg(not(target_os = "windows"))]
pub fn hide_orb_window(window: &tauri::WebviewWindow) {
    let _ = window.hide();
}

#[cfg(not(target_os = "windows"))]
pub struct WindowsTextInjector;

#[cfg(not(target_os = "windows"))]
#[async_trait::async_trait]
impl TextInjector for WindowsTextInjector {
    async fn inject(
        &self,
        _target_hwnd: WindowHandle,
        _text: &str,
    ) -> Result<voice_input_core::injector::InjectOutcome, voice_input_core::injector::InjectError>
    {
        Ok(voice_input_core::injector::InjectOutcome::CopiedFallback {
            reason: "非 Windows 环境不支持模拟上屏".into(),
        })
    }

    async fn copy_to_clipboard(
        &self,
        _text: &str,
    ) -> Result<(), voice_input_core::injector::InjectError> {
        Ok(())
    }
}

pub fn create_platform_injector() -> Arc<dyn TextInjector> {
    Arc::new(WindowsTextInjector)
}
