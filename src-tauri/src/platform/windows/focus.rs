use voice_input_core::injector::WindowHandle;
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

pub fn get_foreground_window() -> WindowHandle {
    let hwnd = unsafe { GetForegroundWindow() };
    WindowHandle(hwnd.0 as isize)
}
