#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod autostart;
mod caret;
mod config;
mod filter;
mod hotkey;
mod replacer;
mod translator;
mod ui;
mod watcher;

use crate::config::{format_hotkey_label, ConfigStore};
use crate::hotkey::KeyboardHookGuard;
use crate::translator::TranslationScheduler;
use crate::ui::popup::FloatingPopup;
use crate::ui::settings::open_settings_dialog;
use crate::ui::tray::{
    show_context_menu_for_hwnd, TrayIcon, CMD_DIR_AUTO, CMD_DIR_EN2ZH, CMD_DIR_ZH2EN,
    CMD_ENGINE_API, CMD_ENGINE_EDGE, CMD_ENGINE_GOOGLE, CMD_OPEN_SETTINGS, CMD_QUIT,
    CMD_TOGGLE_AUTOSTART, CMD_TOGGLE_ENABLED,
};
use crate::ui::{
    to_wide, WM_APP_CONFIG_CHANGED, WM_APP_POPUP_UPDATE, WM_APP_TOGGLE_ENABLED, WM_APP_TRAY_ICON,
};
use crate::watcher::{PopupState, WatcherController};
use std::sync::{Arc, Mutex, OnceLock};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, PostMessageW,
    PostQuitMessage, RegisterClassExW, TranslateMessage, MSG, WM_DESTROY, WM_LBUTTONDBLCLK,
    WM_RBUTTONUP, WNDCLASSEXW, WS_OVERLAPPED,
};

struct AppRuntime {
    config_store: ConfigStore,
    popup: FloatingPopup,
    tray: TrayIcon,
    watcher: Arc<WatcherController>,
}

unsafe impl Send for AppRuntime {}
unsafe impl Sync for AppRuntime {}

static APP_RUNTIME: OnceLock<Mutex<Option<AppRuntime>>> = OnceLock::new();
static PENDING_POPUP: OnceLock<Mutex<Option<PopupState>>> = OnceLock::new();

fn app_slot() -> &'static Mutex<Option<AppRuntime>> {
    APP_RUNTIME.get_or_init(|| Mutex::new(None))
}

fn pending_popup_slot() -> &'static Mutex<Option<PopupState>> {
    PENDING_POPUP.get_or_init(|| Mutex::new(None))
}

fn sync_all_after_config(rt: &AppRuntime) {
    let cfg = rt.config_store.get();
    rt.popup.update_config(cfg.clone());
    rt.tray.sync_from_config(&cfg);
    rt.watcher.on_config_updated(&cfg);
}

unsafe extern "system" fn host_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_APP_POPUP_UPDATE => {
            let state_opt = pending_popup_slot().lock().ok().and_then(|mut g| g.take());
            if let Some(state) = state_opt {
                if let Ok(guard) = app_slot().lock() {
                    if let Some(rt) = guard.as_ref() {
                        rt.popup.apply_state(state);
                    }
                }
            }
            LRESULT(0)
        }
        WM_APP_TOGGLE_ENABLED => {
            if let Ok(guard) = app_slot().lock() {
                if let Some(rt) = guard.as_ref() {
                    let cfg = rt.config_store.update(|c| c.enabled = !c.enabled);
                    sync_all_after_config(rt);
                    rt.tray.show_balloon(
                        "Type2translate",
                        if cfg.enabled {
                            "实时翻译已启用"
                        } else {
                            "实时翻译已暂停"
                        },
                    );
                }
            }
            LRESULT(0)
        }
        WM_APP_CONFIG_CHANGED => {
            if let Ok(guard) = app_slot().lock() {
                if let Some(rt) = guard.as_ref() {
                    sync_all_after_config(rt);
                }
            }
            LRESULT(0)
        }
        WM_APP_TRAY_ICON => {
            let ev = lparam.0 as u32;
            if ev == WM_LBUTTONDBLCLK {
                let store_opt = app_slot()
                    .lock()
                    .ok()
                    .and_then(|g| g.as_ref().map(|rt| rt.config_store.clone()));
                if let Some(store) = store_opt {
                    open_settings_dialog(hwnd, store);
                }
            } else if ev == WM_RBUTTONUP {
                // Snapshot config and release app_slot() BEFORE opening modal TrackPopupMenu
                let cfg_opt = app_slot()
                    .lock()
                    .ok()
                    .and_then(|g| g.as_ref().map(|rt| rt.config_store.get()));
                let cmd = cfg_opt.and_then(|cfg| show_context_menu_for_hwnd(hwnd, &cfg));
                if let Some(cmd) = cmd {
                    match cmd {
                        CMD_TOGGLE_ENABLED => {
                            let _ = PostMessageW(hwnd, WM_APP_TOGGLE_ENABLED, WPARAM(0), LPARAM(0));
                        }
                        CMD_TOGGLE_AUTOSTART => {
                            let next = !autostart::is_autostart_enabled();
                            if autostart::set_autostart(next).is_ok() {
                                if let Ok(guard) = app_slot().lock() {
                                    if let Some(rt) = guard.as_ref() {
                                        rt.config_store.update(|c| c.autostart = next);
                                        rt.tray.show_balloon(
                                            "Type2translate",
                                            if next {
                                                "已开启开机自动启动"
                                            } else {
                                                "已取消开机自动启动"
                                            },
                                        );
                                    }
                                }
                            }
                        }
                        CMD_ENGINE_EDGE => {
                            if let Ok(guard) = app_slot().lock() {
                                if let Some(rt) = guard.as_ref() {
                                    rt.config_store.update(|c| {
                                        c.engine_mode = "free".into();
                                        c.free_provider = "edge".into();
                                    });
                                    sync_all_after_config(rt);
                                }
                            }
                        }
                        CMD_ENGINE_GOOGLE => {
                            if let Ok(guard) = app_slot().lock() {
                                if let Some(rt) = guard.as_ref() {
                                    rt.config_store.update(|c| {
                                        c.engine_mode = "free".into();
                                        c.free_provider = "google".into();
                                    });
                                    sync_all_after_config(rt);
                                }
                            }
                        }
                        CMD_ENGINE_API => {
                            if let Ok(guard) = app_slot().lock() {
                                if let Some(rt) = guard.as_ref() {
                                    rt.config_store.update(|c| c.engine_mode = "api".into());
                                    sync_all_after_config(rt);
                                }
                            }
                        }
                        CMD_DIR_AUTO => {
                            if let Ok(guard) = app_slot().lock() {
                                if let Some(rt) = guard.as_ref() {
                                    rt.config_store.update(|c| c.direction = "auto".into());
                                    sync_all_after_config(rt);
                                }
                            }
                        }
                        CMD_DIR_ZH2EN => {
                            if let Ok(guard) = app_slot().lock() {
                                if let Some(rt) = guard.as_ref() {
                                    rt.config_store.update(|c| c.direction = "zh2en".into());
                                    sync_all_after_config(rt);
                                }
                            }
                        }
                        CMD_DIR_EN2ZH => {
                            if let Ok(guard) = app_slot().lock() {
                                if let Some(rt) = guard.as_ref() {
                                    rt.config_store.update(|c| c.direction = "en2zh".into());
                                    sync_all_after_config(rt);
                                }
                            }
                        }
                        CMD_OPEN_SETTINGS => {
                            let store_opt = app_slot()
                                .lock()
                                .ok()
                                .and_then(|g| g.as_ref().map(|rt| rt.config_store.clone()));
                            if let Some(store) = store_opt {
                                open_settings_dialog(hwnd, store);
                            }
                        }
                        CMD_QUIT => {
                            if let Ok(guard) = app_slot().lock() {
                                if let Some(rt) = guard.as_ref() {
                                    rt.watcher.stop();
                                }
                            }
                            let _ = DestroyWindow(hwnd);
                        }
                        _ => {}
                    }
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn main() {
    let debug = std::env::args().any(|a| a == "--debug");
    if debug {
        unsafe {
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }

    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    let tokio_rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("tokio runtime");

    let config_store = ConfigStore::load_or_create(None);
    let initial_cfg = config_store.get();
    let scheduler = TranslationScheduler::new();

    // Create hidden host window for tray & cross-thread Win32 message dispatch
    let host_hwnd = unsafe {
        let hinst = GetModuleHandleW(None).expect("hinstance");
        let cls = to_wide("Type2translateHostClass");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(host_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: PCWSTR(cls.as_ptr()),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        CreateWindowExW(
            Default::default(),
            PCWSTR(cls.as_ptr()),
            PCWSTR::null(),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            hinst,
            None,
        )
        .expect("create host window")
    };

    let popup = FloatingPopup::create(initial_cfg.clone()).expect("create popup");
    let tray = TrayIcon::create(host_hwnd, &initial_cfg);

    let host_raw = host_hwnd.0 as isize;
    let watcher = WatcherController::new(
        config_store.clone(),
        scheduler,
        tokio_rt.handle().clone(),
        move |state| {
            // Standalone lock: NEVER touches app_slot(), completely eliminating re-entrant / AB-BA deadlocks
            if let Ok(mut pending) = pending_popup_slot().lock() {
                *pending = Some(state);
            }
            unsafe {
                let _ = PostMessageW(
                    HWND(host_raw as *mut _),
                    WM_APP_POPUP_UPDATE,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        },
        move || unsafe {
            let _ = PostMessageW(
                HWND(host_raw as *mut _),
                WM_APP_TOGGLE_ENABLED,
                WPARAM(0),
                LPARAM(0),
            );
        },
        debug,
    );

    let watcher_for_hook = Arc::clone(&watcher);
    let _kb_hook = KeyboardHookGuard::install(move |vk, is_down| {
        watcher_for_hook.handle_key_event(vk, is_down)
    });

    let hk_label = format_hotkey_label(&initial_cfg.replace_hotkey);
    let cap_label = format_hotkey_label(&initial_cfg.force_capture_hotkey);
    tray.show_balloon(
        "Type2translate 已启动 (Rust)",
        &format!("{hk_label} 替换 · {cap_label} 强制提取(微信) · Ctrl+Alt+T 暂停/恢复"),
    );

    *app_slot().lock().unwrap() = Some(AppRuntime {
        config_store,
        popup,
        tray,
        watcher: Arc::clone(&watcher),
    });

    watcher.start_background_thread();

    unsafe {
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    watcher.stop();
    *app_slot().lock().unwrap() = None;
}
