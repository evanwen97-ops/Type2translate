//! Win32 caret coordinate tracking and PID -> process name lookup.

use std::path::Path;
use windows::core::PWSTR;
use windows::Win32::Foundation::{CloseHandle, POINT};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId, GUITHREADINFO,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaretRect {
    pub left: i32,
    pub top: i32,
    pub bottom: i32,
}

impl Default for CaretRect {
    fn default() -> Self {
        Self {
            left: 500,
            top: 500,
            bottom: 520,
        }
    }
}

/// Get active system caret (left, top, bottom) in physical screen pixels.
pub fn get_win32_caret_rect() -> Option<CaretRect> {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() {
            return None;
        }
        let thread_id = GetWindowThreadProcessId(fg, None);
        if thread_id == 0 {
            return None;
        }

        let mut info = GUITHREADINFO {
            cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        if GetGUIThreadInfo(thread_id, &mut info).is_err() {
            return None;
        }
        if info.hwndCaret.0.is_null() {
            return None;
        }

        let mut pt_top = POINT {
            x: info.rcCaret.left,
            y: info.rcCaret.top,
        };
        let mut pt_bot = POINT {
            x: info.rcCaret.left,
            y: info.rcCaret.bottom,
        };
        if !ClientToScreen(info.hwndCaret, &mut pt_top).as_bool() {
            return None;
        }
        let _ = ClientToScreen(info.hwndCaret, &mut pt_bot);

        if pt_top.x == 0 && pt_top.y == 0 && pt_bot.y == 0 {
            return None;
        }
        let bottom = if pt_bot.y > pt_top.y {
            pt_bot.y
        } else {
            pt_top.y + 20
        };
        Some(CaretRect {
            left: pt_top.x,
            top: pt_top.y,
            bottom,
        })
    }
}

/// Fallback anchor at the current mouse cursor position (useful for black-box apps like WeChat 4.x).
pub fn get_cursor_caret_rect() -> CaretRect {
    unsafe {
        let mut pt = POINT::default();
        if GetCursorPos(&mut pt).is_ok() {
            return CaretRect {
                left: pt.x,
                top: pt.y,
                bottom: pt.y + 24,
            };
        }
    }
    CaretRect::default()
}

/// Resolve lowercase executable filename (e.g. "code.exe") for a Windows PID.
pub fn get_process_name_by_pid(pid: u32) -> String {
    if pid == 0 {
        return String::new();
    }
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return String::new();
        };
        let mut buf = vec![0u16; 512];
        let mut size = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut size,
        )
        .is_ok();
        let _ = CloseHandle(handle);

        if !ok || size == 0 {
            return String::new();
        }
        let full = String::from_utf16_lossy(&buf[..size as usize]);
        Path::new(&full)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_lowercase()
    }
}
