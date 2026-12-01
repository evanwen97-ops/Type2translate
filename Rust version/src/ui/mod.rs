//! Native Win32 UI modules (layered popup, system tray, and settings dialog).

pub mod popup;
pub mod settings;
pub mod tray;

use windows::Win32::UI::WindowsAndMessaging::WM_APP;

pub const WM_APP_POPUP_UPDATE: u32 = WM_APP + 1;
pub const WM_APP_TOGGLE_ENABLED: u32 = WM_APP + 2;
pub const WM_APP_TRAY_ICON: u32 = WM_APP + 3;
pub const WM_APP_CONFIG_CHANGED: u32 = WM_APP + 4;

pub fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}
