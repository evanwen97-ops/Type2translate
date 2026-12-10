//! Native Win32 GUI Settings Dialog (opacity slider, hotkey presets/custom, API config, blacklist).

use crate::config::{AppConfig, ConfigStore, CAPTURE_HOTKEY_PRESETS, HOTKEY_PRESETS};
use crate::ui::{to_wide, WM_APP_CONFIG_CHANGED};
use std::sync::{Mutex, OnceLock};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateFontW, DeleteObject, GetSysColorBrush, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS,
    COLOR_BTNFACE, DEFAULT_CHARSET, DEFAULT_PITCH, FF_DONTCARE, FW_NORMAL, HFONT,
    OUT_DEFAULT_PRECIS,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{
    InitCommonControlsEx, BST_CHECKED, BST_UNCHECKED, ICC_BAR_CLASSES, ICC_STANDARD_CLASSES,
    INITCOMMONCONTROLSEX, TBM_SETPOS, TBM_SETRANGE, TBS_AUTOTICKS, TRACKBAR_CLASSW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetDlgItem, GetWindowTextLengthW,
    GetWindowTextW, PostMessageW, RegisterClassExW, SendMessageW, SetForegroundWindow,
    SetWindowTextW, ShowWindow, BS_AUTOCHECKBOX, BS_DEFPUSHBUTTON, BS_PUSHBUTTON, CB_ADDSTRING,
    CB_GETCURSEL, CB_SETCURSEL, CBS_DROPDOWNLIST, CW_USEDEFAULT, ES_AUTOHSCROLL, ES_AUTOVSCROLL,
    ES_MULTILINE, ES_PASSWORD, ES_WANTRETURN, HMENU, SW_HIDE, SW_SHOW, WM_CLOSE, WM_COMMAND,
    WM_DESTROY, WM_HSCROLL, WM_SETFONT, WNDCLASSEXW, WS_BORDER, WS_CAPTION, WS_CHILD,
    WS_EX_CLIENTEDGE, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
};

const BM_GETCHECK: u32 = 0x00F0;
const BM_SETCHECK: u32 = 0x00F1;
const EM_SETPASSWORDCHAR: u32 = 0x00CC;
const TBM_GETPOS: u32 = 0x0400;

const ID_CHK_ENABLED: i32 = 201;
const ID_CHK_AUTOSTART: i32 = 218;
const ID_CHK_SMART: i32 = 202;
const ID_CHK_DICT: i32 = 203;
const ID_CMB_DIR: i32 = 204;
const ID_CMB_POS: i32 = 205;
const ID_TXT_DEBOUNCE: i32 = 206;
const ID_SLD_OPACITY: i32 = 207;
const ID_LBL_OPACITY: i32 = 208;
const ID_CMB_HOTKEY: i32 = 209;
const ID_TXT_CUSTOM_HK: i32 = 210;
const ID_CMB_CAP_HOTKEY: i32 = 222;
const ID_TXT_CUSTOM_CAP_HK: i32 = 223;
const ID_CMB_ENGINE: i32 = 211;
const ID_TXT_BASEURL: i32 = 212;
const ID_TXT_APIKEY: i32 = 213;
const ID_BTN_SHOWKEY: i32 = 214;
const ID_TXT_MODEL: i32 = 215;
const ID_TXT_PROMPT: i32 = 216;
const ID_TXT_BLACKLIST: i32 = 217;
const ID_BTN_SAVE: i32 = 220;
const ID_BTN_CANCEL: i32 = 221;

struct SettingsCtx {
    hwnd: Option<HWND>,
    owner_hwnd: HWND,
    store: Option<ConfigStore>,
    font: HFONT,
    key_visible: bool,
}

unsafe impl Send for SettingsCtx {}

static SETTINGS_CTX: OnceLock<Mutex<SettingsCtx>> = OnceLock::new();

fn ctx_lock() -> &'static Mutex<SettingsCtx> {
    SETTINGS_CTX.get_or_init(|| {
        Mutex::new(SettingsCtx {
            hwnd: None,
            owner_hwnd: HWND::default(),
            store: None,
            font: HFONT::default(),
            key_visible: false,
        })
    })
}

unsafe fn set_font(ctrl: HWND, font: HFONT) {
    SendMessageW(ctrl, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));
}

unsafe fn get_ctrl_text(parent: HWND, id: i32) -> String {
    let Ok(ctrl) = GetDlgItem(parent, id) else {
        return String::new();
    };
    let len = GetWindowTextLengthW(ctrl);
    if len <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; (len + 1) as usize];
    let copied = GetWindowTextW(ctrl, &mut buf);
    String::from_utf16_lossy(&buf[..copied as usize])
}

unsafe fn set_ctrl_text(parent: HWND, id: i32, text: &str) {
    if let Ok(ctrl) = GetDlgItem(parent, id) {
        let w = to_wide(text);
        let _ = SetWindowTextW(ctrl, PCWSTR(w.as_ptr()));
    }
}

unsafe fn is_checked(parent: HWND, id: i32) -> bool {
    GetDlgItem(parent, id)
        .map(|c| SendMessageW(c, BM_GETCHECK, WPARAM(0), LPARAM(0)).0 == BST_CHECKED.0 as isize)
        .unwrap_or(false)
}

unsafe fn set_checked(parent: HWND, id: i32, checked: bool) {
    if let Ok(c) = GetDlgItem(parent, id) {
        let val = if checked { BST_CHECKED.0 } else { BST_UNCHECKED.0 };
        SendMessageW(c, BM_SETCHECK, WPARAM(val as usize), LPARAM(0));
    }
}

unsafe fn add_combo_items(combo: HWND, items: &[&str]) {
    for item in items {
        let w = to_wide(item);
        SendMessageW(combo, CB_ADDSTRING, WPARAM(0), LPARAM(w.as_ptr() as isize));
    }
}

unsafe fn get_combo_idx(parent: HWND, id: i32) -> i32 {
    GetDlgItem(parent, id)
        .map(|c| SendMessageW(c, CB_GETCURSEL, WPARAM(0), LPARAM(0)).0 as i32)
        .unwrap_or(0)
}

unsafe fn set_combo_idx(parent: HWND, id: i32, idx: i32) {
    if let Ok(c) = GetDlgItem(parent, id) {
        SendMessageW(c, CB_SETCURSEL, WPARAM(idx as usize), LPARAM(0));
    }
}

unsafe fn sync_dynamic_enable(hwnd: HWND) {
    let eng_idx = get_combo_idx(hwnd, ID_CMB_ENGINE);
    let is_api = eng_idx == 2;
    for id in [ID_TXT_BASEURL, ID_TXT_APIKEY, ID_BTN_SHOWKEY, ID_TXT_MODEL, ID_TXT_PROMPT] {
        if let Ok(c) = GetDlgItem(hwnd, id) {
            let _ = EnableWindow(c, is_api);
        }
    }

    let hk_idx = get_combo_idx(hwnd, ID_CMB_HOTKEY);
    let is_custom = hk_idx == HOTKEY_PRESETS.len() as i32;
    if let Ok(c) = GetDlgItem(hwnd, ID_TXT_CUSTOM_HK) {
        let _ = EnableWindow(c, is_custom);
        let _ = ShowWindow(c, if is_custom { SW_SHOW } else { SW_HIDE });
    }

    let cap_idx = get_combo_idx(hwnd, ID_CMB_CAP_HOTKEY);
    let is_cap_custom = cap_idx == CAPTURE_HOTKEY_PRESETS.len() as i32;
    if let Ok(c) = GetDlgItem(hwnd, ID_TXT_CUSTOM_CAP_HK) {
        let _ = EnableWindow(c, is_cap_custom);
        let _ = ShowWindow(c, if is_cap_custom { SW_SHOW } else { SW_HIDE });
    }
}

unsafe fn populate_from_config(hwnd: HWND, cfg: &AppConfig) {
    set_checked(hwnd, ID_CHK_ENABLED, cfg.enabled);
    set_checked(hwnd, ID_CHK_AUTOSTART, crate::autostart::is_autostart_enabled());
    set_checked(hwnd, ID_CHK_SMART, cfg.smart_filter);
    set_checked(hwnd, ID_CHK_DICT, cfg.dict_for_single_word);

    let dir_idx = match cfg.direction.as_str() {
        "zh2en" => 1,
        "en2zh" => 2,
        _ => 0,
    };
    set_combo_idx(hwnd, ID_CMB_DIR, dir_idx);
    set_combo_idx(hwnd, ID_CMB_POS, if cfg.popup_position == "below" { 1 } else { 0 });
    set_ctrl_text(hwnd, ID_TXT_DEBOUNCE, &format!("{:.2}", cfg.debounce_delay));

    if let Ok(sld) = GetDlgItem(hwnd, ID_SLD_OPACITY) {
        SendMessageW(sld, TBM_SETPOS, WPARAM(1), LPARAM(cfg.popup_opacity as isize));
    }
    set_ctrl_text(hwnd, ID_LBL_OPACITY, &format!("{}%", cfg.popup_opacity));

    let hk = cfg.replace_hotkey.trim().to_lowercase();
    if let Some(pos) = HOTKEY_PRESETS.iter().position(|(v, _)| *v == hk) {
        set_combo_idx(hwnd, ID_CMB_HOTKEY, pos as i32);
        set_ctrl_text(hwnd, ID_TXT_CUSTOM_HK, "");
    } else {
        set_combo_idx(hwnd, ID_CMB_HOTKEY, HOTKEY_PRESETS.len() as i32);
        set_ctrl_text(hwnd, ID_TXT_CUSTOM_HK, &hk);
    }

    let cap_hk = cfg.force_capture_hotkey.trim().to_lowercase();
    if let Some(pos) = CAPTURE_HOTKEY_PRESETS.iter().position(|(v, _)| *v == cap_hk) {
        set_combo_idx(hwnd, ID_CMB_CAP_HOTKEY, pos as i32);
        set_ctrl_text(hwnd, ID_TXT_CUSTOM_CAP_HK, "");
    } else {
        set_combo_idx(hwnd, ID_CMB_CAP_HOTKEY, CAPTURE_HOTKEY_PRESETS.len() as i32);
        set_ctrl_text(hwnd, ID_TXT_CUSTOM_CAP_HK, &cap_hk);
    }

    let eng_idx = if cfg.engine_mode == "api" {
        2
    } else if cfg.free_provider == "google" {
        1
    } else {
        0
    };
    set_combo_idx(hwnd, ID_CMB_ENGINE, eng_idx);

    set_ctrl_text(hwnd, ID_TXT_BASEURL, &cfg.base_url);
    set_ctrl_text(hwnd, ID_TXT_APIKEY, &cfg.api_key);
    set_ctrl_text(hwnd, ID_TXT_MODEL, &cfg.model);
    set_ctrl_text(hwnd, ID_TXT_PROMPT, &cfg.system_prompt.replace('\n', "\r\n"));
    set_ctrl_text(hwnd, ID_TXT_BLACKLIST, &cfg.blacklist_processes.join("\r\n"));

    sync_dynamic_enable(hwnd);
}

unsafe fn save_from_dialog(hwnd: HWND) {
    let (store_opt, owner) = {
        let g = ctx_lock().lock().unwrap();
        (g.store.clone(), g.owner_hwnd)
    };
    let Some(store) = store_opt else {
        return;
    };

    let enabled = is_checked(hwnd, ID_CHK_ENABLED);
    let autostart = is_checked(hwnd, ID_CHK_AUTOSTART);
    let _ = crate::autostart::set_autostart(autostart);
    let smart_filter = is_checked(hwnd, ID_CHK_SMART);
    let dict_for_single_word = is_checked(hwnd, ID_CHK_DICT);

    let direction = match get_combo_idx(hwnd, ID_CMB_DIR) {
        1 => "zh2en",
        2 => "en2zh",
        _ => "auto",
    }
    .to_string();

    let popup_position = if get_combo_idx(hwnd, ID_CMB_POS) == 1 {
        "below"
    } else {
        "above"
    }
    .to_string();

    let debounce_delay = get_ctrl_text(hwnd, ID_TXT_DEBOUNCE)
        .trim()
        .parse::<f64>()
        .unwrap_or(0.45);

    let popup_opacity = GetDlgItem(hwnd, ID_SLD_OPACITY)
        .map(|s| SendMessageW(s, TBM_GETPOS, WPARAM(0), LPARAM(0)).0 as u8)
        .unwrap_or(92);

    let hk_idx = get_combo_idx(hwnd, ID_CMB_HOTKEY) as usize;
    let replace_hotkey = if hk_idx < HOTKEY_PRESETS.len() {
        HOTKEY_PRESETS[hk_idx].0.to_string()
    } else {
        let custom = get_ctrl_text(hwnd, ID_TXT_CUSTOM_HK).trim().to_lowercase();
        if custom.is_empty() {
            "double_alt".to_string()
        } else {
            custom
        }
    };

    let cap_idx = get_combo_idx(hwnd, ID_CMB_CAP_HOTKEY) as usize;
    let force_capture_hotkey = if cap_idx < CAPTURE_HOTKEY_PRESETS.len() {
        CAPTURE_HOTKEY_PRESETS[cap_idx].0.to_string()
    } else {
        let custom = get_ctrl_text(hwnd, ID_TXT_CUSTOM_CAP_HK).trim().to_lowercase();
        if custom.is_empty() {
            "alt+q".to_string()
        } else {
            custom
        }
    };

    let (engine_mode, free_provider) = match get_combo_idx(hwnd, ID_CMB_ENGINE) {
        1 => ("free".to_string(), "google".to_string()),
        2 => ("api".to_string(), store.get().free_provider),
        _ => ("free".to_string(), "edge".to_string()),
    };

    let base_url = get_ctrl_text(hwnd, ID_TXT_BASEURL).trim().to_string();
    let api_key = get_ctrl_text(hwnd, ID_TXT_APIKEY).trim().to_string();
    let model = get_ctrl_text(hwnd, ID_TXT_MODEL).trim().to_string();
    let system_prompt = get_ctrl_text(hwnd, ID_TXT_PROMPT)
        .replace("\r\n", "\n")
        .trim()
        .to_string();
    let blacklist_processes: Vec<String> = get_ctrl_text(hwnd, ID_TXT_BLACKLIST)
        .lines()
        .map(|l| l.trim().to_lowercase())
        .filter(|l| !l.is_empty())
        .collect();

    store.update(|c| {
        c.enabled = enabled;
        c.autostart = autostart;
        c.smart_filter = smart_filter;
        c.dict_for_single_word = dict_for_single_word;
        c.direction = direction;
        c.popup_position = popup_position;
        c.debounce_delay = debounce_delay;
        c.popup_opacity = popup_opacity;
        c.replace_hotkey = replace_hotkey;
        c.force_capture_hotkey = force_capture_hotkey;
        c.engine_mode = engine_mode;
        c.free_provider = free_provider;
        c.base_url = base_url;
        c.api_key = api_key;
        c.model = model;
        c.system_prompt = system_prompt;
        c.blacklist_processes = blacklist_processes;
    });

    let _ = PostMessageW(owner, WM_APP_CONFIG_CHANGED, WPARAM(0), LPARAM(0));
    let _ = DestroyWindow(hwnd);
}

unsafe extern "system" fn settings_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_HSCROLL => {
            if let Ok(sld) = GetDlgItem(hwnd, ID_SLD_OPACITY) {
                let pos = SendMessageW(sld, TBM_GETPOS, WPARAM(0), LPARAM(0)).0;
                set_ctrl_text(hwnd, ID_LBL_OPACITY, &format!("{pos}%"));
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as i32;
            let notif = ((wparam.0 >> 16) & 0xFFFF) as u32;
            match id {
                ID_CMB_ENGINE | ID_CMB_HOTKEY | ID_CMB_CAP_HOTKEY
                    if notif == windows::Win32::UI::WindowsAndMessaging::CBN_SELCHANGE =>
                {
                    sync_dynamic_enable(hwnd);
                }
                ID_BTN_SHOWKEY => {
                    let mut g = ctx_lock().lock().unwrap();
                    g.key_visible = !g.key_visible;
                    let visible = g.key_visible;
                    drop(g);
                    if let Ok(edit) = GetDlgItem(hwnd, ID_TXT_APIKEY) {
                        let ch = if visible { 0usize } else { '●' as usize };
                        SendMessageW(edit, EM_SETPASSWORDCHAR, WPARAM(ch), LPARAM(0));
                        let _ = windows::Win32::Graphics::Gdi::InvalidateRect(edit, None, true);
                    }
                    set_ctrl_text(hwnd, ID_BTN_SHOWKEY, if visible { "隐藏" } else { "显示" });
                }
                ID_BTN_SAVE => save_from_dialog(hwnd),
                ID_BTN_CANCEL => {
                    let _ = DestroyWindow(hwnd);
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            let mut g = ctx_lock().lock().unwrap();
            g.hwnd = None;
            g.key_visible = false;
            if !g.font.0.is_null() {
                let _ = DeleteObject(g.font);
                g.font = HFONT::default();
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub fn open_settings_dialog(owner_hwnd: HWND, store: ConfigStore) {
    unsafe {
        {
            let g = ctx_lock().lock().unwrap();
            if let Some(existing) = g.hwnd {
                let _ = ShowWindow(existing, SW_SHOW);
                let _ = SetForegroundWindow(existing);
                return;
            }
        }

        let icc = INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_STANDARD_CLASSES | ICC_BAR_CLASSES,
        };
        let _ = InitCommonControlsEx(&icc);

        let Ok(hinst) = GetModuleHandleW(None) else {
            return;
        };
        let class_name = to_wide("Type2translateSettingsClass");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(settings_wnd_proc),
            hInstance: hinst.into(),
            hbrBackground: GetSysColorBrush(COLOR_BTNFACE),
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        RegisterClassExW(&wc);

        let title = to_wide("Type2translate 设置 (Rust 原生版)");
        let Ok(hwnd) = CreateWindowExW(
            Default::default(),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_CAPTION | WS_SYSMENU | WS_VISIBLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            560,
            702,
            None,
            None,
            hinst,
            None,
        ) else {
            return;
        };

        let face = to_wide("Microsoft YaHei UI");
        let font = CreateFontW(
            -15,
            0,
            0,
            0,
            FW_NORMAL.0 as i32,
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

        {
            let mut g = ctx_lock().lock().unwrap();
            g.hwnd = Some(hwnd);
            g.owner_hwnd = owner_hwnd;
            g.store = Some(store.clone());
            g.font = font;
            g.key_visible = false;
        }

        let mk_label = |text: &str, x: i32, y: i32, w: i32| {
            let cls = to_wide("STATIC");
            let txt = to_wide(text);
            if let Ok(c) = CreateWindowExW(
                Default::default(),
                PCWSTR(cls.as_ptr()),
                PCWSTR(txt.as_ptr()),
                WS_CHILD | WS_VISIBLE,
                x,
                y + 3,
                w,
                22,
                hwnd,
                None,
                hinst,
                None,
            ) {
                set_font(c, font);
            }
        };

        let mk_check = |text: &str, id: i32, x: i32, y: i32, w: i32| {
            let cls = to_wide("BUTTON");
            let txt = to_wide(text);
            if let Ok(c) = CreateWindowExW(
                Default::default(),
                PCWSTR(cls.as_ptr()),
                PCWSTR(txt.as_ptr()),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(BS_AUTOCHECKBOX as u32),
                x,
                y,
                w,
                24,
                hwnd,
                HMENU(id as isize as *mut _),
                hinst,
                None,
            ) {
                set_font(c, font);
            }
        };

        let mk_combo = |id: i32, x: i32, y: i32, w: i32, items: &[&str]| {
            let cls = to_wide("COMBOBOX");
            if let Ok(c) = CreateWindowExW(
                Default::default(),
                PCWSTR(cls.as_ptr()),
                PCWSTR::null(),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_VSCROLL | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(CBS_DROPDOWNLIST as u32),
                x,
                y,
                w,
                220,
                hwnd,
                HMENU(id as isize as *mut _),
                hinst,
                None,
            ) {
                set_font(c, font);
                add_combo_items(c, items);
            }
        };

        let mk_edit = |id: i32, x: i32, y: i32, w: i32, h: i32, extra_style: u32| {
            let cls = to_wide("EDIT");
            if let Ok(c) = CreateWindowExW(
                WS_EX_CLIENTEDGE,
                PCWSTR(cls.as_ptr()),
                PCWSTR::null(),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(extra_style),
                x,
                y,
                w,
                h,
                hwnd,
                HMENU(id as isize as *mut _),
                hinst,
                None,
            ) {
                set_font(c, font);
            }
        };

        let mut y = 14;
        mk_check("启用实时打字翻译（全局开关 Ctrl+Alt+T）", ID_CHK_ENABLED, 18, y, 480);
        y += 28;
        mk_check("开机自动启动（随 Windows 登录静默运行）", ID_CHK_AUTOSTART, 18, y, 480);
        y += 28;
        mk_check("智能降噪（自动跳过网址、路径、代码片段、纯数字）", ID_CHK_SMART, 18, y, 480);
        y += 28;
        mk_check("单词自动走词典查词（显示音标与多义项，句子走翻译）", ID_CHK_DICT, 18, y, 480);
        y += 34;

        mk_label("翻译方向：", 18, y, 105);
        mk_combo(ID_CMB_DIR, 128, y, 160, &["自动中↔英互译", "仅中 → 英", "仅英 → 中"]);
        mk_label("防抖(秒)：", 310, y, 80);
        mk_edit(ID_TXT_DEBOUNCE, 392, y, 128, 25, ES_AUTOHSCROLL as u32);
        y += 34;

        mk_label("悬浮窗位置：", 18, y, 105);
        mk_combo(
            ID_CMB_POS,
            128,
            y,
            392,
            &["光标正上方（推荐，避开中文输入法候选框）", "光标正下方"],
        );
        y += 34;

        mk_label("悬浮窗透明度：", 18, y, 105);
        if let Ok(sld) = CreateWindowExW(
            Default::default(),
            TRACKBAR_CLASSW,
            PCWSTR::null(),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(TBS_AUTOTICKS),
            128,
            y,
            335,
            28,
            hwnd,
            HMENU(ID_SLD_OPACITY as isize as *mut _),
            hinst,
            None,
        ) {
            SendMessageW(sld, TBM_SETRANGE, WPARAM(1), LPARAM((30 | (100 << 16)) as isize));
        }
        let lbl_cls = to_wide("STATIC");
        let lbl_txt = to_wide("92%");
        if let Ok(lbl) = CreateWindowExW(
            Default::default(),
            PCWSTR(lbl_cls.as_ptr()),
            PCWSTR(lbl_txt.as_ptr()),
            WS_CHILD | WS_VISIBLE,
            472,
            y + 4,
            48,
            22,
            hwnd,
            HMENU(ID_LBL_OPACITY as isize as *mut _),
            hinst,
            None,
        ) {
            set_font(lbl, font);
        }
        y += 36;

        mk_label("替换上屏热键：", 18, y, 105);
        let mut hk_labels: Vec<&str> = HOTKEY_PRESETS.iter().map(|(_, l)| *l).collect();
        hk_labels.push("自定义组合键...");
        mk_combo(ID_CMB_HOTKEY, 128, y, 240, &hk_labels);
        mk_edit(ID_TXT_CUSTOM_HK, 376, y, 144, 25, ES_AUTOHSCROLL as u32);
        y += 34;

        mk_label("强制提取热键：", 18, y, 105);
        let mut cap_labels: Vec<&str> = CAPTURE_HOTKEY_PRESETS.iter().map(|(_, l)| *l).collect();
        cap_labels.push("自定义组合键...");
        mk_combo(ID_CMB_CAP_HOTKEY, 128, y, 240, &cap_labels);
        mk_edit(ID_TXT_CUSTOM_CAP_HK, 376, y, 144, 25, ES_AUTOHSCROLL as u32);
        y += 38;

        mk_label("翻译引擎：", 18, y, 105);
        mk_combo(
            ID_CMB_ENGINE,
            128,
            y,
            392,
            &[
                "免费模式 - Edge / Bing（国内直连稳定，免 Key）",
                "免费模式 - Google（3 级端点自动降级）",
                "大模型 API（OpenAI / DeepSeek / Qwen / Ollama）",
            ],
        );
        y += 34;

        mk_label("Base URL：", 18, y, 105);
        mk_edit(ID_TXT_BASEURL, 128, y, 392, 25, ES_AUTOHSCROLL as u32);
        y += 32;

        mk_label("API Key：", 18, y, 105);
        mk_edit(ID_TXT_APIKEY, 128, y, 326, 25, (ES_AUTOHSCROLL | ES_PASSWORD) as u32);
        let btn_cls = to_wide("BUTTON");
        let show_txt = to_wide("显示");
        if let Ok(b) = CreateWindowExW(
            Default::default(),
            PCWSTR(btn_cls.as_ptr()),
            PCWSTR(show_txt.as_ptr()),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(BS_PUSHBUTTON as u32),
            462,
            y,
            58,
            25,
            hwnd,
            HMENU(ID_BTN_SHOWKEY as isize as *mut _),
            hinst,
            None,
        ) {
            set_font(b, font);
        }
        y += 32;

        mk_label("模型名称：", 18, y, 105);
        mk_edit(ID_TXT_MODEL, 128, y, 392, 25, ES_AUTOHSCROLL as u32);
        y += 32;

        mk_label("System Prompt：", 18, y, 105);
        mk_edit(
            ID_TXT_PROMPT,
            128,
            y,
            392,
            60,
            (ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32 | WS_VSCROLL.0,
        );
        y += 70;

        mk_label("黑名单进程：", 18, y, 105);
        mk_edit(
            ID_TXT_BLACKLIST,
            128,
            y,
            392,
            66,
            (ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32 | WS_VSCROLL.0,
        );
        y += 80;

        let cancel_txt = to_wide("取消");
        if let Ok(b) = CreateWindowExW(
            Default::default(),
            PCWSTR(btn_cls.as_ptr()),
            PCWSTR(cancel_txt.as_ptr()),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(BS_PUSHBUTTON as u32),
            330,
            y,
            85,
            30,
            hwnd,
            HMENU(ID_BTN_CANCEL as isize as *mut _),
            hinst,
            None,
        ) {
            set_font(b, font);
        }

        let save_txt = to_wide("保存并生效");
        if let Ok(b) = CreateWindowExW(
            Default::default(),
            PCWSTR(btn_cls.as_ptr()),
            PCWSTR(save_txt.as_ptr()),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(BS_DEFPUSHBUTTON as u32),
            425,
            y,
            95,
            30,
            hwnd,
            HMENU(ID_BTN_SAVE as isize as *mut _),
            hinst,
            None,
        ) {
            set_font(b, font);
        }

        populate_from_config(hwnd, &store.get());
        let _ = SetForegroundWindow(hwnd);
    }
}
