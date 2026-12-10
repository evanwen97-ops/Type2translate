//! Native WH_KEYBOARD_LL global hotkey hook & pure double-tap state machine.

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_C, VK_CONTROL, VK_ESCAPE, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_MENU, VK_RCONTROL,
    VK_RETURN, VK_RMENU, VK_RSHIFT, VK_SHIFT, VK_SPACE, VK_T, VK_TAB,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, SetWindowsHookExW, UnhookWindowsHookEx, HHOOK, KBDLLHOOKSTRUCT,
    WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyAction {
    ActivityOnly,
    Replace,
    ForceCapture,
    Copy,
    HideEsc,
    EnterClear,
    ToggleEnabled,
}

pub struct HotkeyState {
    alt_down: bool,
    ctrl_down: bool,
    shift_down: bool,
    alt_used_as_combo: bool,
    ctrl_used_as_combo: bool,
    last_alt_tap: Option<Instant>,
    last_ctrl_tap: Option<Instant>,
    double_tap_window: Duration,
}

impl HotkeyState {
    pub fn new() -> Self {
        Self {
            alt_down: false,
            ctrl_down: false,
            shift_down: false,
            alt_used_as_combo: false,
            ctrl_used_as_combo: false,
            last_alt_tap: None,
            last_ctrl_tap: None,
            double_tap_window: Duration::from_millis(380),
        }
    }

    fn is_alt(vk: u16) -> bool {
        vk == VK_MENU.0 || vk == VK_LMENU.0 || vk == VK_RMENU.0
    }

    fn is_ctrl(vk: u16) -> bool {
        vk == VK_CONTROL.0 || vk == VK_LCONTROL.0 || vk == VK_RCONTROL.0
    }

    fn is_shift(vk: u16) -> bool {
        vk == VK_SHIFT.0 || vk == VK_LSHIFT.0 || vk == VK_RSHIFT.0
    }

    fn matches_combo(&self, vk: u16, hotkey_str: &str) -> bool {
        let hk = hotkey_str.trim().to_lowercase();
        if matches!(hk.as_str(), "" | "double_alt" | "alt+alt" | "double_ctrl" | "ctrl+ctrl") {
            return false;
        }
        let parts: Vec<&str> = hk.split('+').map(str::trim).filter(|p| !p.is_empty()).collect();
        if parts.is_empty() {
            return false;
        }
        let req_ctrl = parts.contains(&"ctrl");
        let req_alt = parts.contains(&"alt");
        let req_shift = parts.contains(&"shift");
        let mains: Vec<&str> = parts
            .into_iter()
            .filter(|p| !matches!(*p, "ctrl" | "alt" | "shift"))
            .collect();
        if mains.len() != 1 {
            return false;
        }
        if self.ctrl_down != req_ctrl || self.alt_down != req_alt || self.shift_down != req_shift {
            return false;
        }

        let target = mains[0];
        match target {
            "enter" | "return" => vk == VK_RETURN.0,
            "space" => vk == VK_SPACE.0,
            "tab" => vk == VK_TAB.0,
            s if s.len() == 1 => {
                let b = s.as_bytes()[0].to_ascii_uppercase();
                vk == b as u16
            }
            _ => false,
        }
    }

    pub fn on_key_event(
        &mut self,
        vk: u16,
        is_down: bool,
        now: Instant,
        replace_hotkey: &str,
        force_capture_hotkey: &str,
    ) -> HotkeyAction {
        let hk = replace_hotkey.trim().to_lowercase();
        let cap_hk = force_capture_hotkey.trim().to_lowercase();

        if is_down {
            if Self::is_alt(vk) {
                if !self.alt_down {
                    self.alt_down = true;
                    self.alt_used_as_combo = false;
                    if matches!(hk.as_str(), "" | "double_alt" | "alt+alt") {
                        if let Some(prev) = self.last_alt_tap {
                            if now.duration_since(prev) <= self.double_tap_window {
                                self.last_alt_tap = None;
                                self.alt_used_as_combo = true;
                                return HotkeyAction::Replace;
                            }
                        }
                    }
                }
                return HotkeyAction::ActivityOnly;
            }

            if Self::is_ctrl(vk) {
                if !self.ctrl_down {
                    self.ctrl_down = true;
                    self.ctrl_used_as_combo = false;
                    if matches!(hk.as_str(), "double_ctrl" | "ctrl+ctrl") {
                        if let Some(prev) = self.last_ctrl_tap {
                            if now.duration_since(prev) <= self.double_tap_window {
                                self.last_ctrl_tap = None;
                                self.ctrl_used_as_combo = true;
                                return HotkeyAction::Replace;
                            }
                        }
                    }
                }
                return HotkeyAction::ActivityOnly;
            }

            if Self::is_shift(vk) {
                self.shift_down = true;
                return HotkeyAction::ActivityOnly;
            }

            if self.alt_down {
                self.alt_used_as_combo = true;
            }
            if self.ctrl_down {
                self.ctrl_used_as_combo = true;
            }

            // Ctrl+Alt+T: global enable/disable toggle
            if self.ctrl_down && self.alt_down && vk == VK_T.0 {
                return HotkeyAction::ToggleEnabled;
            }

            // Configured combo replace hotkey
            if self.matches_combo(vk, &hk) {
                return HotkeyAction::Replace;
            }

            // Configured force-capture hotkey (for WeChat 4.x / black-box apps & selections)
            if self.matches_combo(vk, &cap_hk) {
                return HotkeyAction::ForceCapture;
            }

            // Alt+C: copy translation
            if self.alt_down && !self.ctrl_down && vk == VK_C.0 {
                return HotkeyAction::Copy;
            }

            // Esc: hide popup
            if vk == VK_ESCAPE.0 {
                return HotkeyAction::HideEsc;
            }

            // Plain Enter: clear state
            if vk == VK_RETURN.0 && !self.alt_down && !self.ctrl_down {
                return HotkeyAction::EnterClear;
            }

            HotkeyAction::ActivityOnly
        } else {
            if Self::is_alt(vk) {
                if self.alt_down && !self.alt_used_as_combo {
                    self.last_alt_tap = Some(now);
                }
                self.alt_down = false;
                self.alt_used_as_combo = false;
            } else if Self::is_ctrl(vk) {
                if self.ctrl_down && !self.ctrl_used_as_combo {
                    self.last_ctrl_tap = Some(now);
                }
                self.ctrl_down = false;
                self.ctrl_used_as_combo = false;
            } else if Self::is_shift(vk) {
                self.shift_down = false;
            }
            HotkeyAction::ActivityOnly
        }
    }
}

type HookCallback = Box<dyn Fn(u16, bool) -> bool + Send + Sync>;

static HOOK_CALLBACK: OnceLock<Mutex<Option<HookCallback>>> = OnceLock::new();

unsafe extern "system" fn low_level_keyboard_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if code >= 0 {
        let msg = wparam.0 as u32;
        let is_down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
        let is_up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
        if is_down || is_up {
            let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
            // Ignore injected synthetic keys (from our own SendInput replacer)
            const LLKHF_INJECTED: u32 = 0x10;
            if (kb.flags.0 & LLKHF_INJECTED) == 0 {
                let mut swallow = false;
                if let Some(lock) = HOOK_CALLBACK.get() {
                    if let Ok(guard) = lock.lock() {
                        if let Some(cb) = guard.as_ref() {
                            swallow = cb(kb.vkCode as u16, is_down);
                        }
                    }
                }
                if swallow {
                    return LRESULT(1);
                }
            }
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}

pub struct KeyboardHookGuard {
    hook: HHOOK,
}

impl KeyboardHookGuard {
    pub fn install<F>(callback: F) -> Result<Self, String>
    where
        F: Fn(u16, bool) -> bool + Send + Sync + 'static,
    {
        let lock = HOOK_CALLBACK.get_or_init(|| Mutex::new(None));
        *lock.lock().unwrap() = Some(Box::new(callback));

        unsafe {
            let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(low_level_keyboard_proc), None, 0)
                .map_err(|e| format!("SetWindowsHookExW failed: {e}"))?;
            Ok(Self { hook })
        }
    }
}

impl Drop for KeyboardHookGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = UnhookWindowsHookEx(self.hook);
        }
        if let Some(lock) = HOOK_CALLBACK.get() {
            if let Ok(mut guard) = lock.lock() {
                *guard = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_double_alt_pure_vs_alt_tab() {
        let mut st = HotkeyState::new();
        let t0 = Instant::now();

        // Alt+Tab should NOT count as first tap
        assert_eq!(st.on_key_event(VK_LMENU.0, true, t0, "double_alt", "alt+q"), HotkeyAction::ActivityOnly);
        assert_eq!(st.on_key_event(VK_TAB.0, true, t0 + Duration::from_millis(20), "double_alt", "alt+q"), HotkeyAction::ActivityOnly);
        assert_eq!(st.on_key_event(VK_TAB.0, false, t0 + Duration::from_millis(40), "double_alt", "alt+q"), HotkeyAction::ActivityOnly);
        assert_eq!(st.on_key_event(VK_LMENU.0, false, t0 + Duration::from_millis(60), "double_alt", "alt+q"), HotkeyAction::ActivityOnly);

        // Single pure Alt tap after Alt+Tab should NOT trigger yet
        assert_eq!(st.on_key_event(VK_LMENU.0, true, t0 + Duration::from_millis(120), "double_alt", "alt+q"), HotkeyAction::ActivityOnly);
        assert_eq!(st.on_key_event(VK_LMENU.0, false, t0 + Duration::from_millis(160), "double_alt", "alt+q"), HotkeyAction::ActivityOnly);

        // Second pure Alt tap within 380ms SHOULD trigger Replace
        assert_eq!(st.on_key_event(VK_LMENU.0, true, t0 + Duration::from_millis(260), "double_alt", "alt+q"), HotkeyAction::Replace);
    }

    #[test]
    fn test_custom_combo_hotkey() {
        let mut st = HotkeyState::new();
        let t0 = Instant::now();
        assert_eq!(st.on_key_event(VK_LCONTROL.0, true, t0, "ctrl+shift+space", "alt+q"), HotkeyAction::ActivityOnly);
        assert_eq!(st.on_key_event(VK_LSHIFT.0, true, t0, "ctrl+shift+space", "alt+q"), HotkeyAction::ActivityOnly);
        assert_eq!(st.on_key_event(VK_SPACE.0, true, t0, "ctrl+shift+space", "alt+q"), HotkeyAction::Replace);

        let mut st2 = HotkeyState::new();
        assert_eq!(st2.on_key_event(VK_LMENU.0, true, t0, "double_alt", "alt+q"), HotkeyAction::ActivityOnly);
        assert_eq!(st2.on_key_event(b'Q' as u16, true, t0, "double_alt", "alt+q"), HotkeyAction::ForceCapture);
    }
}
