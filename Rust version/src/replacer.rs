//! Thread-safe Windows clipboard helper and SendInput smart layered text replacement.

use std::ptr;
use std::sync::Mutex;
use std::thread;
use std::time::Duration;
use windows::Win32::Foundation::{HANDLE, HGLOBAL};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC, VIRTUAL_KEY, VK_CONTROL, VK_DELETE,
    VK_DOWN, VK_END, VK_HOME, VK_INSERT, VK_LCONTROL, VK_LEFT, VK_LMENU, VK_LSHIFT, VK_MENU,
    VK_NEXT, VK_PRIOR, VK_RCONTROL, VK_RIGHT, VK_RMENU, VK_RSHIFT, VK_SHIFT, VK_UP,
};

const CF_UNICODETEXT: u32 = 13;

static CLIPBOARD_LOCK: Mutex<()> = Mutex::new(());

pub fn get_clipboard_text() -> Option<String> {
    let _guard = CLIPBOARD_LOCK.lock().ok()?;
    unsafe {
        if OpenClipboard(None).is_err() {
            return None;
        }
        let result = (|| {
            let handle = GetClipboardData(CF_UNICODETEXT).ok()?;
            let hglobal = HGLOBAL(handle.0);
            let ptr = GlobalLock(hglobal) as *const u16;
            if ptr.is_null() {
                return None;
            }
            let mut len = 0usize;
            while *ptr.add(len) != 0 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(ptr, len);
            let text = String::from_utf16_lossy(slice);
            let _ = GlobalUnlock(hglobal);
            Some(text)
        })();
        let _ = CloseClipboard();
        result
    }
}

pub fn set_clipboard_text(text: &str) -> bool {
    let Ok(_guard) = CLIPBOARD_LOCK.lock() else {
        return false;
    };
    unsafe {
        let mut opened = false;
        for _ in 0..5 {
            if OpenClipboard(None).is_ok() {
                opened = true;
                break;
            }
            thread::sleep(Duration::from_millis(15));
        }
        if !opened {
            return false;
        }

        let ok = (|| {
            if EmptyClipboard().is_err() {
                return false;
            }
            let mut wide: Vec<u16> = text.encode_utf16().collect();
            wide.push(0);
            let byte_len = wide.len() * std::mem::size_of::<u16>();
            let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, byte_len) else {
                return false;
            };
            let dst = GlobalLock(hmem) as *mut u16;
            if dst.is_null() {
                return false;
            }
            ptr::copy_nonoverlapping(wide.as_ptr(), dst, wide.len());
            let _ = GlobalUnlock(hmem);
            SetClipboardData(CF_UNICODETEXT, HANDLE(hmem.0)).is_ok()
        })();

        let _ = CloseClipboard();
        ok
    }
}

fn is_extended_key(vk: VIRTUAL_KEY) -> bool {
    matches!(
        vk,
        VK_HOME
            | VK_END
            | VK_LEFT
            | VK_RIGHT
            | VK_UP
            | VK_DOWN
            | VK_INSERT
            | VK_DELETE
            | VK_PRIOR
            | VK_NEXT
            | VK_RCONTROL
            | VK_RMENU
    )
}

fn key_input(vk: VIRTUAL_KEY, key_up: bool) -> INPUT {
    let scan = unsafe { MapVirtualKeyW(vk.0 as u32, MAPVK_VK_TO_VSC) as u16 };
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if is_extended_key(vk) {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    if key_up {
        flags |= KEYEVENTF_KEYUP;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn send_keys(inputs: &[INPUT]) {
    unsafe {
        let _ = SendInput(inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

fn release_modifiers() {
    let ups = [
        key_input(VK_MENU, true),
        key_input(VK_LMENU, true),
        key_input(VK_RMENU, true),
        key_input(VK_CONTROL, true),
        key_input(VK_LCONTROL, true),
        key_input(VK_RCONTROL, true),
        key_input(VK_SHIFT, true),
        key_input(VK_LSHIFT, true),
        key_input(VK_RSHIFT, true),
    ];
    send_keys(&ups);
}

fn tap_vk(vk: VIRTUAL_KEY) {
    send_keys(&[key_input(vk, false)]);
    thread::sleep(Duration::from_millis(12));
    send_keys(&[key_input(vk, true)]);
}

fn tap_combo(modifier: VIRTUAL_KEY, vk: VIRTUAL_KEY) {
    send_keys(&[key_input(modifier, false)]);
    thread::sleep(Duration::from_millis(15));
    send_keys(&[key_input(vk, false)]);
    thread::sleep(Duration::from_millis(15));
    send_keys(&[key_input(vk, true)]);
    thread::sleep(Duration::from_millis(15));
    send_keys(&[key_input(modifier, true)]);
}

/// Smart layered replacement:
/// - Single-line / chat input: Ctrl+A -> Ctrl+V
/// - Multi-line editor (VS Code, Word, PPT, Notepad): Home -> Shift+End -> Ctrl+V
///   (never sends Ctrl+A to avoid wiping the entire document)
pub fn replace_input_with_translation(translated_text: &str, is_multiline: bool) -> bool {
    if translated_text.is_empty() {
        return false;
    }

    let previous_clip = get_clipboard_text();
    if !set_clipboard_text(translated_text) {
        return false;
    }

    // Allow user's trigger hotkey (e.g. double-Alt) and Office Ribbon KeyTips to settle
    thread::sleep(Duration::from_millis(85));
    release_modifiers();
    thread::sleep(Duration::from_millis(25));

    if is_multiline {
        tap_vk(VK_HOME);
        thread::sleep(Duration::from_millis(25));
        tap_combo(VK_SHIFT, VK_END);
        thread::sleep(Duration::from_millis(30));
    } else {
        tap_combo(VK_CONTROL, VIRTUAL_KEY(b'A' as u16));
        thread::sleep(Duration::from_millis(30));
    }

    tap_combo(VK_CONTROL, VIRTUAL_KEY(b'V' as u16));

    if let Some(prev) = previous_clip {
        if prev != translated_text {
            let expected = translated_text.to_string();
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(220));
                if get_clipboard_text().as_deref() == Some(expected.as_str()) {
                    set_clipboard_text(&prev);
                }
            });
        }
    }

    true
}

/// Force-capture text from black-box apps (e.g. WeChat 4.x Qt) or highlighted selections:
/// 1. Backs up clipboard and writes a sentinel value.
/// 2. Tries `Ctrl+C` first: if the user highlighted text, returns `(text, true)` without touching input.
/// 3. Otherwise sends `Ctrl+A` -> `Ctrl+C` -> `Right` (restores caret) and returns `(text, false)`.
/// 4. Restores the original clipboard content automatically.
pub fn capture_focused_or_selected_text() -> Option<(String, bool)> {
    const SENTINEL: &str = "__T2T_CAPTURE_SENTINEL_9F3A__";
    let previous_clip = get_clipboard_text();
    let _ = set_clipboard_text(SENTINEL);

    // Wait briefly for the trigger hotkey (e.g. Alt+Q) to settle and release modifiers
    thread::sleep(Duration::from_millis(75));
    release_modifiers();
    thread::sleep(Duration::from_millis(25));

    // Step 1: try Ctrl+C first (captures highlighted text if any)
    tap_combo(VK_CONTROL, VIRTUAL_KEY(b'C' as u16));
    thread::sleep(Duration::from_millis(75));

    let mut captured: Option<(String, bool)> = None;
    if let Some(txt) = get_clipboard_text() {
        if txt != SENTINEL && !txt.trim().is_empty() {
            captured = Some((txt, true));
        }
    }

    // Step 2: no selection -> select entire input box (Ctrl+A -> Ctrl+C -> Right)
    if captured.is_none() {
        tap_combo(VK_CONTROL, VIRTUAL_KEY(b'A' as u16));
        thread::sleep(Duration::from_millis(35));
        tap_combo(VK_CONTROL, VIRTUAL_KEY(b'C' as u16));
        thread::sleep(Duration::from_millis(85));
        // Move caret back to end so the box doesn't stay highlighted
        tap_vk(VK_RIGHT);

        if let Some(txt) = get_clipboard_text() {
            if txt != SENTINEL && !txt.trim().is_empty() {
                captured = Some((txt, false));
            }
        }
    }

    // Step 3: restore previous clipboard
    match previous_clip {
        Some(prev) => {
            let _ = set_clipboard_text(&prev);
        }
        None => {
            if get_clipboard_text().as_deref() == Some(SENTINEL) {
                let _ = set_clipboard_text("");
            }
        }
    }

    captured
}
