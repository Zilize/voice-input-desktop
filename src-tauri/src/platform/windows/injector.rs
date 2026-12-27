use std::time::Duration;

use async_trait::async_trait;
use voice_input_core::injector::{InjectError, InjectOutcome, TextInjector, WindowHandle};
use windows::Win32::Foundation::{HANDLE, HGLOBAL};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    SetClipboardData,
};
use windows::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VK_CONTROL, VK_V,
};

use super::focus::get_foreground_window;

const CF_UNICODETEXT: u32 = 13;

pub struct WindowsTextInjector;

fn open_clipboard_with_retry() -> Result<(), InjectError> {
    for _ in 0..6 {
        if unsafe { OpenClipboard(None) }.is_ok() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    Err(InjectError::Clipboard("剪贴板正被其他应用占用".into()))
}

fn read_clipboard_unicode() -> Option<String> {
    if unsafe { IsClipboardFormatAvailable(CF_UNICODETEXT) }.is_err() {
        return None;
    }
    open_clipboard_with_retry().ok()?;
    let result = unsafe {
        let handle = GetClipboardData(CF_UNICODETEXT).ok()?;
        let ptr = GlobalLock(HGLOBAL(handle.0)) as *const u16;
        if ptr.is_null() {
            None
        } else {
            let mut len = 0usize;
            while *ptr.add(len) != 0 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(ptr, len);
            let s = String::from_utf16_lossy(slice);
            let _ = GlobalUnlock(HGLOBAL(handle.0));
            Some(s)
        }
    };
    unsafe {
        let _ = CloseClipboard();
    }
    result
}

fn write_clipboard_unicode(text: &str) -> Result<(), InjectError> {
    open_clipboard_with_retry()?;
    let res = unsafe {
        if EmptyClipboard().is_err() {
            let _ = CloseClipboard();
            return Err(InjectError::Clipboard("清空剪贴板失败".into()));
        }

        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes = wide.len() * std::mem::size_of::<u16>();
        let hmem = GlobalAlloc(GMEM_MOVEABLE, bytes)
            .map_err(|e| InjectError::Clipboard(e.to_string()))?;
        let ptr = GlobalLock(hmem) as *mut u16;
        if ptr.is_null() {
            let _ = CloseClipboard();
            return Err(InjectError::Clipboard("锁定全局内存失败".into()));
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
        let _ = GlobalUnlock(hmem);

        SetClipboardData(CF_UNICODETEXT, HANDLE(hmem.0))
            .map_err(|e| InjectError::Clipboard(e.to_string()))?;
        Ok(())
    };
    unsafe {
        let _ = CloseClipboard();
    }
    res
}

fn send_ctrl_v() -> bool {
    let inputs = [
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VK_CONTROL,
                    ..Default::default()
                },
            },
        },
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VK_V,
                    ..Default::default()
                },
            },
        },
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VK_V,
                    dwFlags: KEYEVENTF_KEYUP,
                    ..Default::default()
                },
            },
        },
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VK_CONTROL,
                    dwFlags: KEYEVENTF_KEYUP,
                    ..Default::default()
                },
            },
        },
    ];
    let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
    sent == inputs.len() as u32
}

#[async_trait]
impl TextInjector for WindowsTextInjector {
    async fn inject(
        &self,
        target_hwnd: WindowHandle,
        text: &str,
    ) -> Result<InjectOutcome, InjectError> {
        let current = get_foreground_window();
        if target_hwnd.is_valid() && current != target_hwnd {
            write_clipboard_unicode(text)?;
            return Ok(InjectOutcome::CopiedFallback {
                reason: "目标窗口已失去焦点，已复制到剪贴板".into(),
            });
        }

        let backup = read_clipboard_unicode();
        write_clipboard_unicode(text)?;

        if !send_ctrl_v() {
            // Keep text in clipboard so user can manually paste (e.g. UIPI elevated admin app).
            return Ok(InjectOutcome::CopiedFallback {
                reason: "目标应用权限受限，已复制到剪贴板".into(),
            });
        }

        // Wait briefly for Electron/browser apps to read the clipboard before restoring.
        tokio::time::sleep(Duration::from_millis(180)).await;
        if let Some(prev) = backup {
            let _ = write_clipboard_unicode(&prev);
        }

        Ok(InjectOutcome::Injected)
    }

    async fn copy_to_clipboard(&self, text: &str) -> Result<(), InjectError> {
        write_clipboard_unicode(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Serialize real OS clipboard access across parallel Rust test threads.
    static CLIPBOARD_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    #[tokio::test]
    async fn win32_clipboard_unicode_roundtrip_preserves_cjk_and_newlines() {
        let _guard = CLIPBOARD_LOCK.lock().await;
        let sample = "明天下午四点在三楼开会，讨论 Tauri v2 & API Key。\r\n第二行测试！";
        write_clipboard_unicode(sample).expect("写入 Windows 剪贴板应成功");
        let read_back = read_clipboard_unicode().expect("读取 Windows 剪贴板应返回文本");
        assert_eq!(read_back, sample);
    }

    #[tokio::test]
    async fn inject_returns_copied_fallback_when_target_hwnd_mismatches() {
        let _guard = CLIPBOARD_LOCK.lock().await;
        let injector = WindowsTextInjector;
        // Bogus HWND guaranteed not to equal current foreground window.
        let bogus_target = WindowHandle(0x1357_2468);
        let payload = "切窗后兜底保留在剪贴板的文本。";

        let outcome = injector
            .inject(bogus_target, payload)
            .await
            .expect("兜底复制应成功");
        assert!(matches!(outcome, InjectOutcome::CopiedFallback { .. }));
        assert_eq!(read_clipboard_unicode().as_deref(), Some(payload));
    }

    #[tokio::test]
    async fn inject_restores_original_clipboard_snapshot_after_paste() {
        let _guard = CLIPBOARD_LOCK.lock().await;
        let original = "USER_ORIGINAL_CLIPBOARD_重要内容_2026";
        write_clipboard_unicode(original).expect("预设用户原剪贴板应成功");

        let injector = WindowsTextInjector;
        // WindowHandle(0) skips mismatch check so we exercise backup -> write -> SendInput -> restore.
        let outcome = injector
            .inject(WindowHandle(0), "刚识别并润色完成的书面语。")
            .await
            .expect("注入流程不应报错");

        match outcome {
            InjectOutcome::Injected => {
                assert_eq!(
                    read_clipboard_unicode().as_deref(),
                    Some(original),
                    "上屏 180ms 后必须将用户原本的剪贴板快照无损还原"
                );
            }
            InjectOutcome::CopiedFallback { .. } => {
                // On locked/headless sessions where SendInput returns 0, fallback must keep new text safely.
                assert_eq!(
                    read_clipboard_unicode().as_deref(),
                    Some("刚识别并润色完成的书面语。")
                );
            }
        }
    }
}
