//! Native Win32 system tray icon (dynamically rendered) and context menu.

use crate::config::AppConfig;
use crate::ui::{to_wide, WM_APP_TRAY_ICON};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateCompatibleDC, CreateDIBSection, CreateFontW, CreatePen, CreateSolidBrush,
    DeleteDC, DeleteObject, DrawTextW, RoundRect, SelectObject, SetBkMode, SetTextColor,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET,
    DEFAULT_PITCH, DIB_RGB_COLORS, DT_CENTER, DT_SINGLELINE, DT_VCENTER, FF_DONTCARE, FW_BOLD,
    OUT_DEFAULT_PRECIS, PS_SOLID, TRANSPARENT,
};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos,
    SetForegroundWindow, TrackPopupMenu, HICON, ICONINFO, MF_CHECKED, MF_POPUP, MF_SEPARATOR,
    MF_STRING, MF_UNCHECKED, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD,
};

pub const CMD_TOGGLE_ENABLED: u32 = 1001;
pub const CMD_TOGGLE_AUTOSTART: u32 = 1002;
pub const CMD_ENGINE_EDGE: u32 = 1010;
pub const CMD_ENGINE_GOOGLE: u32 = 1011;
pub const CMD_ENGINE_API: u32 = 1012;
pub const CMD_DIR_AUTO: u32 = 1020;
pub const CMD_DIR_ZH2EN: u32 = 1021;
pub const CMD_DIR_EN2ZH: u32 = 1022;
pub const CMD_OPEN_SETTINGS: u32 = 1030;
pub const CMD_QUIT: u32 = 1099;

fn create_badge_icon(enabled: bool) -> HICON {
    unsafe {
        let size = 32i32;
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size,
                biHeight: -size,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let dc = CreateCompatibleDC(None);
        let Ok(color_bmp) = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
            let _ = DeleteDC(dc);
            return HICON::default();
        };
        let old_bmp = SelectObject(dc, color_bmp);

        // Background rounded rect
        let bg = if enabled {
            COLORREF(37 | (99 << 8) | (235 << 16))
        } else {
            COLORREF(107 | (114 << 8) | (128 << 16))
        };
        let br = CreateSolidBrush(bg);
        let pen = CreatePen(PS_SOLID, 1, bg);
        let ob = SelectObject(dc, br);
        let op = SelectObject(dc, pen);
        let _ = RoundRect(dc, 1, 1, size - 1, size - 1, 8, 8);
        SelectObject(dc, ob);
        SelectObject(dc, op);
        let _ = DeleteObject(br);
        let _ = DeleteObject(pen);

        // White "译" character
        let face = to_wide("Microsoft YaHei UI");
        let font = CreateFontW(
            -20,
            0,
            0,
            0,
            FW_BOLD.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET.0 as u32,
            OUT_DEFAULT_PRECIS.0 as u32,
            CLIP_DEFAULT_PRECIS.0 as u32,
            CLEARTYPE_QUALITY.0 as u32,
            (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
            PCWSTR(face.as_ptr()),
        );
        let old_f = SelectObject(dc, font);
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, COLORREF(0x00FFFFFF));
        let mut txt = to_wide("译");
        let tlen = txt.len() - 1;
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: size,
            bottom: size,
        };
        DrawTextW(
            dc,
            &mut txt[..tlen],
            &mut rc,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
        SelectObject(dc, old_f);
        let _ = DeleteObject(font);

        // Ensure opaque alpha on painted pixels (GDI zeroes alpha channel)
        if !bits.is_null() {
            let pixels = std::slice::from_raw_parts_mut(bits as *mut u32, (size * size) as usize);
            for px in pixels.iter_mut() {
                if (*px & 0x00FFFFFF) != 0 {
                    *px |= 0xFF000000;
                }
            }
        }

        SelectObject(dc, old_bmp);
        let _ = DeleteDC(dc);

        let mask_bmp = CreateBitmap(size, size, 1, 1, None);
        let ii = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask_bmp,
            hbmColor: color_bmp,
        };
        let icon = CreateIconIndirect(&ii).unwrap_or_default();
        let _ = DeleteObject(color_bmp);
        let _ = DeleteObject(mask_bmp);
        icon
    }
}

fn fill_wide_buf(dst: &mut [u16], text: &str) {
    dst.fill(0);
    for (i, unit) in text.encode_utf16().take(dst.len().saturating_sub(1)).enumerate() {
        dst[i] = unit;
    }
}

pub struct TrayIcon {
    hwnd: HWND,
    icon_enabled: HICON,
    icon_paused: HICON,
}

impl TrayIcon {
    pub fn create(hwnd: HWND, cfg: &AppConfig) -> Self {
        let icon_enabled = create_badge_icon(true);
        let icon_paused = create_badge_icon(false);

        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_APP_TRAY_ICON,
            hIcon: if cfg.enabled { icon_enabled } else { icon_paused },
            ..Default::default()
        };
        fill_wide_buf(&mut nid.szTip, &Self::tooltip_text(cfg));

        unsafe {
            let _ = Shell_NotifyIconW(NIM_ADD, &nid);
        }

        Self {
            hwnd,
            icon_enabled,
            icon_paused,
        }
    }

    fn tooltip_text(cfg: &AppConfig) -> String {
        let status = if cfg.enabled { "运行中" } else { "已暂停" };
        let engine = if cfg.engine_mode == "api" {
            format!("API ({})", cfg.model)
        } else if cfg.free_provider == "google" {
            "Google 免费".into()
        } else {
            "Edge/Bing 免费".into()
        };
        format!("Type2translate - {status} | {engine}")
    }

    pub fn sync_from_config(&self, cfg: &AppConfig) {
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_TIP,
            hIcon: if cfg.enabled {
                self.icon_enabled
            } else {
                self.icon_paused
            },
            ..Default::default()
        };
        fill_wide_buf(&mut nid.szTip, &Self::tooltip_text(cfg));
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    pub fn show_balloon(&self, title: &str, message: &str) {
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: 1,
            uFlags: NIF_INFO,
            dwInfoFlags: NIIF_INFO,
            ..Default::default()
        };
        fill_wide_buf(&mut nid.szInfoTitle, title);
        fill_wide_buf(&mut nid.szInfo, message);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    pub fn show_context_menu(&self, cfg: &AppConfig) -> Option<u32> {
        unsafe {
            let menu = CreatePopupMenu().ok()?;
            let eng_menu = CreatePopupMenu().ok()?;
            let dir_menu = CreatePopupMenu().ok()?;

            let en_flag = if cfg.enabled { MF_CHECKED } else { MF_UNCHECKED };
            let _ = AppendMenuW(
                menu,
                MF_STRING | en_flag,
                CMD_TOGGLE_ENABLED as usize,
                PCWSTR(to_wide("启用实时翻译 (Ctrl+Alt+T)").as_ptr()),
            );
            let auto_flag = if crate::autostart::is_autostart_enabled() {
                MF_CHECKED
            } else {
                MF_UNCHECKED
            };
            let _ = AppendMenuW(
                menu,
                MF_STRING | auto_flag,
                CMD_TOGGLE_AUTOSTART as usize,
                PCWSTR(to_wide("开机自动启动").as_ptr()),
            );
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());

            // Engine submenu
            let is_api = cfg.engine_mode == "api";
            let is_google = !is_api && cfg.free_provider == "google";
            let is_edge = !is_api && !is_google;

            let _ = AppendMenuW(
                eng_menu,
                MF_STRING | if is_edge { MF_CHECKED } else { MF_UNCHECKED },
                CMD_ENGINE_EDGE as usize,
                PCWSTR(to_wide("Edge / Bing 免费（国内直连）").as_ptr()),
            );
            let _ = AppendMenuW(
                eng_menu,
                MF_STRING | if is_google { MF_CHECKED } else { MF_UNCHECKED },
                CMD_ENGINE_GOOGLE as usize,
                PCWSTR(to_wide("Google 免费").as_ptr()),
            );
            let _ = AppendMenuW(
                eng_menu,
                MF_STRING | if is_api { MF_CHECKED } else { MF_UNCHECKED },
                CMD_ENGINE_API as usize,
                PCWSTR(to_wide("大模型 API (OpenAI 兼容)").as_ptr()),
            );
            let _ = AppendMenuW(
                menu,
                MF_POPUP,
                eng_menu.0 as usize,
                PCWSTR(to_wide("翻译引擎").as_ptr()),
            );

            // Direction submenu
            let _ = AppendMenuW(
                dir_menu,
                MF_STRING | if cfg.direction == "auto" { MF_CHECKED } else { MF_UNCHECKED },
                CMD_DIR_AUTO as usize,
                PCWSTR(to_wide("自动中↔英互译").as_ptr()),
            );
            let _ = AppendMenuW(
                dir_menu,
                MF_STRING | if cfg.direction == "zh2en" { MF_CHECKED } else { MF_UNCHECKED },
                CMD_DIR_ZH2EN as usize,
                PCWSTR(to_wide("仅中 → 英").as_ptr()),
            );
            let _ = AppendMenuW(
                dir_menu,
                MF_STRING | if cfg.direction == "en2zh" { MF_CHECKED } else { MF_UNCHECKED },
                CMD_DIR_EN2ZH as usize,
                PCWSTR(to_wide("仅英 → 中").as_ptr()),
            );
            let _ = AppendMenuW(
                menu,
                MF_POPUP,
                dir_menu.0 as usize,
                PCWSTR(to_wide("翻译方向").as_ptr()),
            );

            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                CMD_OPEN_SETTINGS as usize,
                PCWSTR(to_wide("设置...").as_ptr()),
            );
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                CMD_QUIT as usize,
                PCWSTR(to_wide("退出").as_ptr()),
            );

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(self.hwnd);

            let cmd = TrackPopupMenu(
                menu,
                TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RETURNCMD,
                pt.x,
                pt.y,
                0,
                self.hwnd,
                None,
            );
            let _ = DestroyMenu(menu);

            if cmd.0 > 0 {
                Some(cmd.0 as u32)
            } else {
                None
            }
        }
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        let nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: 1,
            ..Default::default()
        };
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            let _ = DestroyIcon(self.icon_enabled);
            let _ = DestroyIcon(self.icon_paused);
        }
    }
}
