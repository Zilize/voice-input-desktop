use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowLongPtrW, SetWindowLongPtrW, SetWindowPos, ShowWindow, SystemParametersInfoW,
    GWL_EXSTYLE, HWND_TOPMOST, SPI_GETWORKAREA, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_SHOWWINDOW, SW_HIDE, SW_SHOWNOACTIVATE, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
};

const ORB_LOGICAL_SIZE: i32 = 160;
const ORB_LOGICAL_MARGIN: i32 = 20;

/// Extended window styles managed via `SetWindowLongPtrW(GWL_EXSTYLE)`.
/// Topmost Z-order (`HWND_TOPMOST`) is managed separately via `SetWindowPos` and Tauri's `alwaysOnTop`.
pub(crate) fn orb_exstyle_flags() -> isize {
    (WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TRANSPARENT).0 as isize
}

pub(crate) fn compute_orb_rect(work_area: RECT, dpi: u32) -> (i32, i32, i32, i32) {
    let eff_dpi = if dpi == 0 { 96 } else { dpi } as i32;
    let phys_size = (ORB_LOGICAL_SIZE * eff_dpi) / 96;
    let phys_margin = (ORB_LOGICAL_MARGIN * eff_dpi) / 96;
    let x = work_area.right - phys_size - phys_margin;
    let y = work_area.bottom - phys_size - phys_margin;
    (x, y, phys_size, phys_size)
}

pub(crate) fn apply_orb_exstyle(hwnd: HWND) -> windows::core::Result<()> {
    unsafe {
        let cur = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, cur | orb_exstyle_flags());
        // Per Win32 SetWindowLongPtrW docs, cached extended style changes and topmost Z-order
        // are applied via SetWindowPos(..., HWND_TOPMOST, SWP_FRAMECHANGED).
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        )
    }
}

pub(crate) fn position_and_show_orb_hwnd(hwnd: HWND) -> windows::core::Result<()> {
    unsafe {
        let mut work_area = RECT::default();
        let ok = SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some((&mut work_area as *mut RECT).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );

        let dpi = GetDpiForWindow(hwnd);
        let (x, y, w, h) = compute_orb_rect(work_area, dpi);

        if ok.is_ok() {
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                x,
                y,
                w,
                h,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )?;
        }
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        Ok(())
    }
}

fn window_hwnd(window: &tauri::WebviewWindow) -> Option<HWND> {
    let raw = window.hwnd().ok()?;
    Some(HWND(raw.0))
}

/// Configures the floating Orb window as non-activating, click-through, topmost, and hidden from Alt+Tab.
pub fn configure_orb_window(window: &tauri::WebviewWindow) {
    let Some(hwnd) = window_hwnd(window) else {
        return;
    };
    let _ = apply_orb_exstyle(hwnd);
}

/// Anchors the Orb window at the bottom-right work area above the Windows taskbar and displays it
/// without stealing keyboard focus from the active input box.
pub fn show_orb_no_activate(window: &tauri::WebviewWindow) {
    let Some(hwnd) = window_hwnd(window) else {
        let _ = window.show();
        return;
    };
    let _ = position_and_show_orb_hwnd(hwnd);
}

pub fn hide_orb_window(window: &tauri::WebviewWindow) {
    let Some(hwnd) = window_hwnd(window) else {
        let _ = window.hide();
        return;
    };
    unsafe {
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::w;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, GetForegroundWindow, GetWindowRect, WINDOW_EX_STYLE,
        WS_POPUP,
    };

    #[test]
    fn compute_orb_rect_scales_properly_across_dpis() {
        let work_area = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040, // 40px taskbar excluded
        };

        // 100% DPI (96)
        assert_eq!(compute_orb_rect(work_area, 96), (1740, 860, 160, 160));
        // 150% DPI (144): size 240, margin 30
        assert_eq!(compute_orb_rect(work_area, 144), (1650, 770, 240, 240));
        // 200% DPI (192): size 320, margin 40
        assert_eq!(compute_orb_rect(work_area, 192), (1560, 680, 320, 320));
        // Fallback 0 -> 96
        assert_eq!(compute_orb_rect(work_area, 0), (1740, 860, 160, 160));
    }

    #[test]
    fn real_win32_orb_window_has_noactivate_clickthrough_and_stays_in_workarea() {
        unsafe {
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!("VoiceInputOrbTest"),
                WS_POPUP,
                0,
                0,
                160,
                160,
                None,
                None,
                None,
                None,
            )
            .expect("创建原生测试 Win32 窗口应成功");

            apply_orb_exstyle(hwnd).expect("SetWindowPos(HWND_TOPMOST, SWP_FRAMECHANGED) 应成功");
            let applied = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let expected = orb_exstyle_flags();
            assert_eq!(
                applied & expected,
                expected,
                "浮窗必须包含 NOACTIVATE | TOOLWINDOW | LAYERED | TRANSPARENT"
            );

            position_and_show_orb_hwnd(hwnd)
                .expect("SetWindowPos 定位并无焦点展示悬浮窗应成功");

            // Must never steal foreground focus
            let fg = GetForegroundWindow();
            assert_ne!(fg, hwnd, "悬浮窗展示时绝对不能抢占前台窗口焦点");

            // Must be positioned inside the bottom-right work area (above taskbar)
            let mut work_area = RECT::default();
            SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                Some((&mut work_area as *mut RECT).cast()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
            .expect("SPI_GETWORKAREA 应成功");

            let mut rect = RECT::default();
            GetWindowRect(hwnd, &mut rect).expect("GetWindowRect 应成功");
            assert!(rect.right <= work_area.right, "浮窗右边界不应超出工作区");
            assert!(rect.bottom <= work_area.bottom, "浮窗底边界不应遮挡任务栏");
            assert!(rect.right - rect.left >= 160, "浮窗宽度至少 160px");
            assert!(rect.bottom - rect.top >= 160, "浮窗高度至少 160px");

            let _ = ShowWindow(hwnd, SW_HIDE);
            let _ = DestroyWindow(hwnd);
        }
    }
}
