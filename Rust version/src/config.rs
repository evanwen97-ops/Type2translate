//! Configuration persistence compatible with the Python version's config.json.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

pub const DEFAULT_SYSTEM_PROMPT: &str = "你是一个实时输入翻译助手。将用户输入的中文准确、地道地翻译为英文（若输入为英文则译为中文）。只输出最终译文，不要任何解释、引号或多余标点。";

pub const HOTKEY_PRESETS: &[(&str, &str)] = &[
    ("double_alt", "双击 Alt (Alt+Alt)（推荐，不冲突）"),
    ("double_ctrl", "双击 Ctrl (Ctrl+Ctrl)"),
    ("ctrl+shift+space", "Ctrl+Shift+Space"),
    ("alt+space", "Alt+Space"),
    ("alt+r", "Alt+R"),
    ("alt+enter", "Alt+Enter"),
];

pub const CAPTURE_HOTKEY_PRESETS: &[(&str, &str)] = &[
    ("alt+q", "Alt+Q（推荐，适用于微信等）"),
    ("alt+t", "Alt+T"),
    ("alt+w", "Alt+W"),
    ("ctrl+shift+q", "Ctrl+Shift+Q"),
    ("ctrl+alt+q", "Ctrl+Alt+Q"),
];

pub fn default_blacklist() -> Vec<String> {
    vec![
        "keepass.exe".into(),
        "keepassxc.exe".into(),
        "1password.exe".into(),
        "bitwarden.exe".into(),
        "lastpass.exe".into(),
        "enpass.exe".into(),
        "dashlane.exe".into(),
    ]
}

fn default_true() -> bool {
    true
}
fn default_engine_mode() -> String {
    "free".into()
}
fn default_free_provider() -> String {
    "edge".into()
}
fn default_direction() -> String {
    "auto".into()
}
fn default_base_url() -> String {
    "https://api.deepseek.com/v1".into()
}
fn default_model() -> String {
    "deepseek-chat".into()
}
fn default_system_prompt() -> String {
    DEFAULT_SYSTEM_PROMPT.into()
}
fn default_debounce() -> f64 {
    0.45
}
fn default_popup_position() -> String {
    "above".into()
}
fn default_popup_opacity() -> u8 {
    92
}
fn default_replace_hotkey() -> String {
    "double_alt".into()
}
fn default_force_capture_hotkey() -> String {
    "alt+q".into()
}
fn default_max_input_length() -> usize {
    400
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,

    #[serde(default)]
    pub autostart: bool,

    #[serde(default = "default_engine_mode")]
    pub engine_mode: String,

    #[serde(default = "default_free_provider")]
    pub free_provider: String,

    #[serde(default = "default_direction")]
    pub direction: String,

    #[serde(default = "default_true")]
    pub smart_filter: bool,

    #[serde(default = "default_true")]
    pub dict_for_single_word: bool,

    #[serde(default)]
    pub api_key: String,

    #[serde(default = "default_base_url")]
    pub base_url: String,

    #[serde(default = "default_model")]
    pub model: String,

    #[serde(default = "default_system_prompt")]
    pub system_prompt: String,

    #[serde(default = "default_debounce")]
    pub debounce_delay: f64,

    #[serde(default = "default_popup_position")]
    pub popup_position: String,

    #[serde(default = "default_popup_opacity")]
    pub popup_opacity: u8,

    #[serde(default = "default_replace_hotkey")]
    pub replace_hotkey: String,

    #[serde(default = "default_force_capture_hotkey")]
    pub force_capture_hotkey: String,

    #[serde(default = "default_max_input_length")]
    pub max_input_length: usize,

    #[serde(default = "default_blacklist")]
    pub blacklist_processes: Vec<String>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            autostart: false,
            engine_mode: default_engine_mode(),
            free_provider: default_free_provider(),
            direction: default_direction(),
            smart_filter: true,
            dict_for_single_word: true,
            api_key: String::new(),
            base_url: default_base_url(),
            model: default_model(),
            system_prompt: default_system_prompt(),
            debounce_delay: default_debounce(),
            popup_position: default_popup_position(),
            popup_opacity: default_popup_opacity(),
            replace_hotkey: default_replace_hotkey(),
            force_capture_hotkey: default_force_capture_hotkey(),
            max_input_length: default_max_input_length(),
            blacklist_processes: default_blacklist(),
        }
    }
}

impl AppConfig {
    pub fn sanitize(&mut self) {
        if self.engine_mode != "free" && self.engine_mode != "api" {
            self.engine_mode = "free".into();
        }
        if self.free_provider != "edge" && self.free_provider != "google" {
            self.free_provider = "edge".into();
        }
        if !matches!(self.direction.as_str(), "auto" | "zh2en" | "en2zh") {
            self.direction = "auto".into();
        }
        if self.popup_position != "above" && self.popup_position != "below" {
            self.popup_position = "above".into();
        }
        self.debounce_delay = self.debounce_delay.clamp(0.15, 3.0);
        self.popup_opacity = self.popup_opacity.clamp(30, 100);
        self.max_input_length = self.max_input_length.clamp(50, 2000);

        let hk = self.replace_hotkey.trim().to_lowercase();
        self.replace_hotkey = match hk.as_str() {
            "" | "alt+alt" => "double_alt".into(),
            "ctrl+ctrl" => "double_ctrl".into(),
            other => other.into(),
        };

        let cap_hk = self.force_capture_hotkey.trim().to_lowercase();
        self.force_capture_hotkey = if cap_hk.is_empty() {
            "alt+q".into()
        } else {
            cap_hk
        };
    }

    pub fn normalized_blacklist(&self) -> HashSet<String> {
        self.blacklist_processes
            .iter()
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty())
            .collect()
    }
}

pub fn format_hotkey_label(hotkey: &str) -> String {
    let hk = hotkey.trim().to_lowercase();
    match hk.as_str() {
        "" | "double_alt" | "alt+alt" => "双击 Alt".into(),
        "double_ctrl" | "ctrl+ctrl" => "双击 Ctrl".into(),
        _ => {
            let parts: Vec<String> = hk
                .split('+')
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .map(|p| {
                    let mut chars = p.chars();
                    match chars.next() {
                        Some(c) if p.len() > 1 => {
                            format!("{}{}", c.to_uppercase(), chars.as_str())
                        }
                        Some(c) => c.to_uppercase().to_string(),
                        None => String::new(),
                    }
                })
                .collect();
            if parts.is_empty() {
                "双击 Alt".into()
            } else {
                parts.join("+")
            }
        }
    }
}

#[derive(Clone)]
pub struct ConfigStore {
    path: PathBuf,
    inner: Arc<RwLock<AppConfig>>,
}

impl ConfigStore {
    pub fn default_path() -> PathBuf {
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.to_path_buf()))
            .unwrap_or_else(|| PathBuf::from("."))
            .join("config.json")
    }

    pub fn load_or_create(path: Option<PathBuf>) -> Self {
        let path = path.unwrap_or_else(Self::default_path);
        let mut cfg = if path.exists() {
            fs::read_to_string(&path)
                .ok()
                .and_then(|raw| serde_json::from_str::<AppConfig>(&raw).ok())
                .unwrap_or_default()
        } else {
            AppConfig::default()
        };
        cfg.sanitize();

        let store = Self {
            path,
            inner: Arc::new(RwLock::new(cfg)),
        };
        if !store.path.exists() {
            let _ = store.save();
        }
        store
    }

    pub fn get(&self) -> AppConfig {
        self.inner.read().unwrap().clone()
    }

    pub fn update<F: FnOnce(&mut AppConfig)>(&self, f: F) -> AppConfig {
        let updated = {
            let mut guard = self.inner.write().unwrap();
            f(&mut guard);
            guard.sanitize();
            guard.clone()
        };
        let _ = self.save();
        updated
    }

    pub fn save(&self) -> std::io::Result<()> {
        let cfg = self.get();
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(&cfg).unwrap_or_default();
        let tmp = self.path.with_extension("json.tmp");
        fs::write(&tmp, json)?;
        fs::rename(&tmp, &self.path)?;
        Ok(())
    }

    #[allow(dead_code)]
    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn test_hotkey_label_formatting() {
        assert_eq!(format_hotkey_label("double_alt"), "双击 Alt");
        assert_eq!(format_hotkey_label("alt+alt"), "双击 Alt");
        assert_eq!(format_hotkey_label("double_ctrl"), "双击 Ctrl");
        assert_eq!(format_hotkey_label("ctrl+shift+space"), "Ctrl+Shift+Space");
        assert_eq!(format_hotkey_label("alt+r"), "Alt+R");
    }

    #[test]
    fn test_config_persistence_and_clamping() {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("t2t_rust_test_{ts}.json"));
        fs::write(&path, r#"{"popup_opacity": 10, "replace_hotkey": "alt+alt"}"#).unwrap();

        let store = ConfigStore::load_or_create(Some(path.clone()));
        let cfg = store.get();
        assert_eq!(cfg.popup_opacity, 30);
        assert_eq!(cfg.replace_hotkey, "double_alt");
        assert_eq!(cfg.free_provider, "edge");

        store.update(|c| {
            c.engine_mode = "api".into();
            c.model = "qwen-plus".into();
            c.popup_opacity = 85;
        });

        let store2 = ConfigStore::load_or_create(Some(path.clone()));
        assert_eq!(store2.get().engine_mode, "api");
        assert_eq!(store2.get().model, "qwen-plus");
        assert_eq!(store2.get().popup_opacity, 85);

        let _ = fs::remove_file(path);
    }
}
