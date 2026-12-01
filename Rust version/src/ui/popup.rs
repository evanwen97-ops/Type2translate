//! Native Win32 layered, mouse-transparent, Per-Monitor DPI-aware floating popup.

use crate::config::{format_hotkey_label, AppConfig};
use crate::ui::to_wide;
use crate::watcher::PopupState;
use std::sync::{Mutex, OnceLock};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreatePen,
    CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect, GetDC,
    GetMonitorInfoW, InvalidateRect, MonitorFromPoint, ReleaseDC, RoundRect, SelectObject,
    SetBkMode, SetTextColor, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET,
    DEFAULT_PITCH, DT_CALCRECT, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_WORDBREAK, FF_DONTCARE,
    FW_BOLD, FW_NORMAL, FW_SEMIBOLD, MONITORINFO, MONITOR_DEFAULTTONEAREST, OUT_DEFAULT_PRECIS,
    PAINTSTRUCT, PS_SOLID, SRCCOPY, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassExW, SetLayeredWindowAttributes,
    SetWindowPos, ShowWindow, HWND_TOPMOST, LWA_ALPHA, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE,
    WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};

struct PopupRenderData {
    state: PopupState,
    config: AppConfig,
}

static POPUP_DATA: OnceLock<Mutex<PopupRenderData>> = OnceLock::new();

fn popup_store() -> &'static Mutex<PopupRenderData> {
    POPUP_DATA.get_or_init(|| {
        Mutex::new(PopupRenderData {
            state: PopupState::hidden(),
            config: AppConfig::default(),
        })
    })
}

fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF((r as u32) | ((g as u32) << 8) | ((b as u32) << 16))
}

unsafe fn make_font(px_height: i32, weight: i32) -> windows::Win32::Graphics::Gdi::HFONT {
    let face = to_wide("Microsoft YaHei UI");
    CreateFontW(
        -px_height,
        0,
        0,
        0,
        weight,
        0,
        0,
        0,
        DEFAULT_CHARSET.0 as u32,
        OUT_DEFAULT_PRECIS.0 as u32,
        CLIP_DEFAULT_PRECIS.0 as u32,
        CLEARTYPE_QUALITY.0 as u32,
        (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
        PCWSTR(face.as_ptr()),
    )
}

unsafe fn measure_text(
    hdc: windows::Win32::Graphics::Gdi::HDC,
    font: windows::Win32::Graphics::Gdi::HFONT,
    text: &str,
    max_width: i32,
) -> (i32, i32) {
    let old = SelectObject(hdc, font);
    let mut wide = to_wide(text);
    let wlen = wide.len() - 1;
    let mut rc = RECT {
        left: 0,
        top: 0,
        right: max_width,
        bottom: 0,
    };
    DrawTextW(
        hdc,
        &mut wide[..wlen],
        &mut rc,
        DT_CALCRECT | DT_WORDBREAK | DT_LEFT | DT_NOPREFIX,
    );
    SelectObject(hdc, old);
    (rc.right - rc.left, rc.bottom - rc.top)
}

unsafe fn draw_text_block(
    hdc: windows::Win32::Graphics::Gdi::HDC,
    font: windows::Win32::Graphics::Gdi::HFONT,
    color: COLORREF,
    text: &str,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
) {
    let old = SelectObject(hdc, font);
    SetTextColor(hdc, color);
    let mut wide = to_wide(text);
    let wlen = wide.len() - 1;
    let mut rc = RECT {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    };
    DrawTextW(
        hdc,
        &mut wide[..wlen],
        &mut rc,
        DT_WORDBREAK | DT_LEFT | DT_NOPREFIX,
    );
    SelectObject(hdc, old);
}

fn truncate_orig(orig: &str) -> String {
    let count = orig.chars().count();
    if count <= 48 {
        orig.to_string()
    } else {
        let tail: String = orig.chars().skip(count - 48).collect();
        format!("...{tail}")
    }
}

fn compute_footer(state: &PopupState, cfg: &AppConfig) -> (String, bool) {
    if !state.hint.is_empty() {
        return (state.hint.clone(), true);
    }
    let is_loading = state.translated == "翻译中..." || state.translated == "查词中...";
    if !state.translated.is_empty()
        && !is_loading
        && !state.translated.starts_with("翻译失败")
    {
        let hk = format_hotkey_label(&cfg.replace_hotkey);
        return (format!("{hk} 替换 · Alt+C 复制 · Esc 隐藏"), false);
    }
    (String::new(), false)
}

unsafe fn compute_layout_size(hwnd: HWND, state: &PopupState, cfg: &AppConfig) -> (i32, i32) {
    let dpi = GetDpiForWindow(hwnd).max(96) as f32;
    let sc = |v: i32| ((v as f32) * (dpi / 96.0)).round() as i32;

    let pad_x = sc(12);
    let pad_y = sc(9);
    let max_content_w = sc(410);
    let min_content_w = sc(180);

    let hdc = GetDC(hwnd);
    let f_orig = make_font(sc(13), FW_NORMAL.0 as i32);
    let f_word = make_font(sc(15), FW_SEMIBOLD.0 as i32);
    let f_phon = make_font(sc(13), FW_NORMAL.0 as i32);
    let f_body = make_font(sc(15), FW_BOLD.0 as i32);
    let f_def = make_font(sc(14), FW_NORMAL.0 as i32);
    let f_foot = make_font(sc(12), FW_NORMAL.0 as i32);

    let mut content_w = min_content_w;
    let mut y = pad_y;

    let display_orig = truncate_orig(&state.original);
    let (footer, _) = compute_footer(state, cfg);

    if state.is_dict && !state.definitions.is_empty() {
        let badge_w = sc(38);
        let (ow, oh) = measure_text(hdc, f_word, &display_orig, max_content_w - badge_w - sc(6));
        content_w = content_w.max(badge_w + sc(6) + ow);
        y += oh.max(sc(18)) + sc(3);

        if !state.phonetic.is_empty() {
            let (pw, ph) = measure_text(hdc, f_phon, &state.phonetic, max_content_w);
            content_w = content_w.max(pw);
            y += ph + sc(4);
        }

        for def in state.definitions.iter().take(4) {
            let (dw, dh) = measure_text(hdc, f_def, def, max_content_w);
            content_w = content_w.max(dw);
            y += dh + sc(2);
        }
    } else {
        let (ow, oh) = measure_text(hdc, f_orig, &display_orig, max_content_w);
        content_w = content_w.max(ow);
        y += oh + sc(4);

        let (tw, th) = measure_text(hdc, f_body, &state.translated, max_content_w);
        content_w = content_w.max(tw);
        y += th;
    }

    if !footer.is_empty() {
        let (fw, fh) = measure_text(hdc, f_foot, &footer, max_content_w);
        content_w = content_w.max(fw);
        y += sc(6) + fh;
    }

    let _ = DeleteObject(f_orig);
    let _ = DeleteObject(f_word);
    let _ = DeleteObject(f_phon);
    let _ = DeleteObject(f_body);
    let _ = DeleteObject(f_def);
    let _ = DeleteObject(f_foot);
    let _ = ReleaseDC(hwnd, hdc);

    let win_w = (content_w.min(max_content_w)) + pad_x * 2;
    let win_h = y + pad_y;
    (win_w, win_h)
}

unsafe fn paint_popup(hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    let hdc = BeginPaint(hwnd, &mut ps);

    let (state, cfg) = {
        let guard = popup_store().lock().unwrap();
        (guard.state.clone(), guard.config.clone())
    };

    let mut rc = RECT::default();
    let _ = windows::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut rc);
    let w = (rc.right - rc.left).max(1);
    let h = (rc.bottom - rc.top).max(1);

    // Double buffer to eliminate flicker
    let mem_dc = CreateCompatibleDC(hdc);
    let mem_bmp = CreateCompatibleBitmap(hdc, w, h);
    let old_bmp = SelectObject(mem_dc, mem_bmp);

    let bg_brush = CreateSolidBrush(rgb(26, 26, 30));
    let _ = FillRect(mem_dc, &rc, bg_brush);
    let border_pen = CreatePen(PS_SOLID, 1, rgb(70, 70, 78));
    let old_pen = SelectObject(mem_dc, border_pen);
    let old_br = SelectObject(mem_dc, bg_brush);
    let _ = RoundRect(mem_dc, 0, 0, w, h, 10, 10);
    SelectObject(mem_dc, old_br);
    SelectObject(mem_dc, old_pen);
    let _ = DeleteObject(border_pen);
    let _ = DeleteObject(bg_brush);

    SetBkMode(mem_dc, TRANSPARENT);

    let dpi = GetDpiForWindow(hwnd).max(96) as f32;
    let sc = |v: i32| ((v as f32) * (dpi / 96.0)).round() as i32;
    let pad_x = sc(12);
    let mut y = sc(9);
    let content_w = (w - pad_x * 2).max(20);

    let f_orig = make_font(sc(13), FW_NORMAL.0 as i32);
    let f_badge = make_font(sc(11), FW_BOLD.0 as i32);
    let f_word = make_font(sc(15), FW_SEMIBOLD.0 as i32);
    let f_phon = make_font(sc(13), FW_NORMAL.0 as i32);
    let f_body = make_font(sc(15), FW_BOLD.0 as i32);
    let f_def = make_font(sc(14), FW_NORMAL.0 as i32);
    let f_foot = make_font(sc(12), FW_NORMAL.0 as i32);

    let display_orig = truncate_orig(&state.original);
    let (footer, is_green_hint) = compute_footer(&state, &cfg);

    if state.is_dict && !state.definitions.is_empty() {
        // Blue "词典" pill badge
        let badge_w = sc(34);
        let badge_h = sc(18);
        let badge_br = CreateSolidBrush(rgb(37, 99, 235));
        let badge_pen = CreatePen(PS_SOLID, 1, rgb(37, 99, 235));
        let ob = SelectObject(mem_dc, badge_br);
        let op = SelectObject(mem_dc, badge_pen);
        let _ = RoundRect(mem_dc, pad_x, y + sc(1), pad_x + badge_w, y + sc(1) + badge_h, 6, 6);
        SelectObject(mem_dc, ob);
        SelectObject(mem_dc, op);
        let _ = DeleteObject(badge_br);
        let _ = DeleteObject(badge_pen);

        let old_f = SelectObject(mem_dc, f_badge);
        SetTextColor(mem_dc, rgb(255, 255, 255));
        let mut badge_txt = to_wide("词典");
        let blen = badge_txt.len() - 1;
        let mut brc = RECT {
            left: pad_x,
            top: y + sc(1),
            right: pad_x + badge_w,
            bottom: y + sc(1) + badge_h,
        };
        DrawTextW(
            mem_dc,
            &mut badge_txt[..blen],
            &mut brc,
            DT_SINGLELINE | DT_NOPREFIX | windows::Win32::Graphics::Gdi::DT_CENTER | windows::Win32::Graphics::Gdi::DT_VCENTER,
        );
        SelectObject(mem_dc, old_f);

        let text_x = pad_x + badge_w + sc(6);
        let rem_w = (content_w - badge_w - sc(6)).max(20);
        let (_, oh) = measure_text(mem_dc, f_word, &display_orig, rem_w);
        draw_text_block(mem_dc, f_word, rgb(229, 229, 234), &display_orig, text_x, y, rem_w, oh);
        y += oh.max(badge_h) + sc(3);

        if !state.phonetic.is_empty() {
            let (_, ph) = measure_text(mem_dc, f_phon, &state.phonetic, content_w);
            draw_text_block(mem_dc, f_phon, rgb(96, 165, 250), &state.phonetic, pad_x, y, content_w, ph);
            y += ph + sc(4);
        }

        for def in state.definitions.iter().take(4) {
            let (_, dh) = measure_text(mem_dc, f_def, def, content_w);
            draw_text_block(mem_dc, f_def, rgb(255, 255, 255), def, pad_x, y, content_w, dh);
            y += dh + sc(2);
        }
    } else {
        let (_, oh) = measure_text(mem_dc, f_orig, &display_orig, content_w);
        draw_text_block(mem_dc, f_orig, rgb(161, 161, 166), &display_orig, pad_x, y, content_w, oh);
        y += oh + sc(4);

        let (_, th) = measure_text(mem_dc, f_body, &state.translated, content_w);
        draw_text_block(mem_dc, f_body, rgb(255, 255, 255), &state.translated, pad_x, y, content_w, th);
        y += th;
    }

    if !footer.is_empty() {
        y += sc(6);
        let (_, fh) = measure_text(mem_dc, f_foot, &footer, content_w);
        let col = if is_green_hint {
            rgb(52, 199, 89)
        } else {
            rgb(142, 142, 147)
        };
        draw_text_block(mem_dc, f_foot, col, &footer, pad_x, y, content_w, fh);
    }

    let _ = BitBlt(hdc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);

    let _ = DeleteObject(f_orig);
    let _ = DeleteObject(f_badge);
    let _ = DeleteObject(f_word);
    let _ = DeleteObject(f_phon);
    let _ = DeleteObject(f_body);
    let _ = DeleteObject(f_def);
    let _ = DeleteObject(f_foot);
    SelectObject(mem_dc, old_bmp);
    let _ = DeleteObject(mem_bmp);
    let _ = DeleteDC(mem_dc);

    let _ = EndPaint(hwnd, &ps);
}

unsafe extern "system" fn popup_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        windows::Win32::UI::WindowsAndMessaging::WM_PAINT => {
            paint_popup(hwnd);
            LRESULT(0)
        }
        windows::Win32::UI::WindowsAndMessaging::WM_ERASEBKGND => LRESULT(1),
        windows::Win32::UI::WindowsAndMessaging::WM_MOUSEACTIVATE => {
            LRESULT(windows::Win32::UI::WindowsAndMessaging::MA_NOACTIVATE as isize)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub struct FloatingPopup {
    hwnd: HWND,
}

impl FloatingPopup {
    pub fn create(initial_config: AppConfig) -> Result<Self, String> {
        popup_store().lock().unwrap().config = initial_config.clone();

        unsafe {
            let hinst = GetModuleHandleW(None).map_err(|e| e.to_string())?;
            let class_name = to_wide("Type2translatePopupClass");

            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(popup_wnd_proc),
                hInstance: hinst.into(),
                lpszClassName: PCWSTR(class_name.as_ptr()),
                ..Default::default()
            };
            RegisterClassExW(&wc);

            let ex_style = WS_EX_LAYERED
                | WS_EX_TOPMOST
                | WS_EX_TRANSPARENT
                | WS_EX_TOOLWINDOW
                | WS_EX_NOACTIVATE;

            let hwnd = CreateWindowExW(
                ex_style,
                PCWSTR(class_name.as_ptr()),
                PCWSTR::null(),
                WS_POPUP,
                0,
                0,
                220,
                70,
                None,
                None,
                hinst,
                None,
            )
            .map_err(|e| format!("CreateWindowExW popup failed: {e}"))?;

            // Enable native Win11 rounded corners + shadow
            let pref = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &pref as *const _ as *const _,
                std::mem::size_of_val(&pref) as u32,
            );

            let popup = Self { hwnd };
            popup.apply_opacity(initial_config.popup_opacity);
            Ok(popup)
        }
    }

    pub fn apply_opacity(&self, opacity_pct: u8) {
        let clamped = opacity_pct.clamp(30, 100);
        let alpha = ((clamped as f32 / 100.0) * 255.0).round() as u8;
        unsafe {
            let _ = SetLayeredWindowAttributes(self.hwnd, COLORREF(0), alpha, LWA_ALPHA);
        }
    }

    pub fn update_config(&self, cfg: AppConfig) {
        let enabled = cfg.enabled;
        let opacity = cfg.popup_opacity;
        popup_store().lock().unwrap().config = cfg;
        self.apply_opacity(opacity);
        if !enabled {
            self.hide();
        }
    }

    pub fn hide(&self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    pub fn apply_state(&self, state: PopupState) {
        if !state.visible || state.original.trim().is_empty() {
            self.hide();
            return;
        }

        let cfg = {
            let mut guard = popup_store().lock().unwrap();
            guard.state = state.clone();
            guard.config.clone()
        };

        unsafe {
            let (win_w, win_h) = compute_layout_size(self.hwnd, &state, &cfg);

            let pt = POINT {
                x: state.caret_rect.left,
                y: state.caret_rect.top,
            };
            let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let work = if GetMonitorInfoW(hmon, &mut mi).as_bool() {
                mi.rcWork
            } else {
                RECT {
                    left: 0,
                    top: 0,
                    right: 1920,
                    bottom: 1040,
                }
            };

            let margin = 10;
            let gap = 10;

            let mut target_x = state.caret_rect.left;
            if target_x + win_w > work.right - margin {
                target_x = work.right - win_w - margin;
            }
            if target_x < work.left + margin {
                target_x = work.left + margin;
            }

            let mut target_y = if cfg.popup_position == "below" {
                let below = state.caret_rect.bottom + gap;
                if below + win_h > work.bottom - margin {
                    state.caret_rect.top - win_h - gap
                } else {
                    below
                }
            } else {
                let above = state.caret_rect.top - win_h - gap;
                if above < work.top + margin {
                    state.caret_rect.bottom + gap
                } else {
                    above
                }
            };

            target_y = target_y.clamp(work.top + margin, (work.bottom - win_h - margin).max(work.top + margin));

            let _ = SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                target_x,
                target_y,
                win_w,
                win_h,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            let _ = InvalidateRect(self.hwnd, None, true);
        }
    }
}

impl Drop for FloatingPopup {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}
