//! Background COM UI Automation watcher and shared interaction coordinator.

use crate::caret::{get_cursor_caret_rect, get_process_name_by_pid, get_win32_caret_rect, CaretRect};
use crate::config::{AppConfig, ConfigStore};
use crate::filter::{detect_target_language, is_single_word_query, should_skip_translation};
use crate::hotkey::{HotkeyAction, HotkeyState};
use crate::replacer::{
    capture_focused_or_selected_text, replace_input_with_translation, set_clipboard_text,
};
use crate::translator::{TranslationResult, TranslationScheduler};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tokio::runtime::Handle as TokioHandle;
use windows::core::Interface;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
};
use windows::Win32::System::Ole::{
    SafeArrayAccessData, SafeArrayDestroy, SafeArrayGetLBound, SafeArrayGetUBound,
    SafeArrayUnaccessData,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationTextPattern,
    IUIAutomationValuePattern, TextPatternRangeEndpoint_Start, TextUnit_Character,
    TextUnit_Paragraph, UIA_ComboBoxControlTypeId, UIA_DocumentControlTypeId,
    UIA_EditControlTypeId, UIA_TextPatternId, UIA_ValuePatternId,
};

const MULTILINE_EDITORS: &[&str] = &[
    "code.exe",
    "code - insiders.exe",
    "cursor.exe",
    "windsurf.exe",
    "antigravity.exe",
    "pycharm64.exe",
    "idea64.exe",
    "devenv.exe",
    "notepad.exe",
    "notepad++.exe",
    "sublime_text.exe",
    "winword.exe",
    "wps.exe",
    "powerpnt.exe",
    "wpp.exe",
    "onenote.exe",
    "obsidian.exe",
];

/// Office/slide apps whose editable textboxes may expose Custom/Pane/Text control types in UIA.
const OFFICE_CUSTOM_TEXT_PROCESSES: &[&str] = &[
    "powerpnt.exe",
    "wpp.exe",
    "winword.exe",
    "wps.exe",
    "excel.exe",
    "et.exe",
    "onenote.exe",
];

#[derive(Debug, Clone)]
pub struct PopupState {
    pub original: String,
    pub translated: String,
    pub caret_rect: CaretRect,
    pub visible: bool,
    pub hint: String,
    pub is_dict: bool,
    pub phonetic: String,
    pub definitions: Vec<String>,
}

impl PopupState {
    pub fn hidden() -> Self {
        Self {
            original: String::new(),
            translated: String::new(),
            caret_rect: CaretRect::default(),
            visible: false,
            hint: String::new(),
            is_dict: false,
            phonetic: String::new(),
            definitions: Vec::new(),
        }
    }
}

struct SharedState {
    last_pid: u32,
    last_control_id: Option<Vec<i32>>,
    last_text: String,
    last_change_time: Instant,
    last_key_time: Instant,
    needs_translate: bool,
    force_hide: bool,
    suppress_until: Option<Instant>,
    last_caret: CaretRect,
    popup_visible: bool,
    latest_original: String,
    latest_result: Option<TranslationResult>,
    is_multiline: bool,
    hotkey_state: HotkeyState,
    last_debug_sig: String,
}

impl SharedState {
    fn new() -> Self {
        let now = Instant::now();
        Self {
            last_pid: 0,
            last_control_id: None,
            last_text: String::new(),
            last_change_time: now,
            last_key_time: now,
            needs_translate: false,
            force_hide: false,
            suppress_until: None,
            last_caret: CaretRect::default(),
            popup_visible: false,
            latest_original: String::new(),
            latest_result: None,
            is_multiline: false,
            hotkey_state: HotkeyState::new(),
            last_debug_sig: String::new(),
        }
    }
}

pub struct WatcherController {
    config_store: ConfigStore,
    scheduler: Arc<TranslationScheduler>,
    tokio_handle: TokioHandle,
    on_popup: Arc<dyn Fn(PopupState) + Send + Sync>,
    on_toggle_enabled: Arc<dyn Fn() + Send + Sync>,
    state: Mutex<SharedState>,
    stop_flag: AtomicBool,
    debug: bool,
}

impl WatcherController {
    pub fn new<FP, FT>(
        config_store: ConfigStore,
        scheduler: Arc<TranslationScheduler>,
        tokio_handle: TokioHandle,
        on_popup: FP,
        on_toggle_enabled: FT,
        debug: bool,
    ) -> Arc<Self>
    where
        FP: Fn(PopupState) + Send + Sync + 'static,
        FT: Fn() + Send + Sync + 'static,
    {
        Arc::new(Self {
            config_store,
            scheduler,
            tokio_handle,
            on_popup: Arc::new(on_popup),
            on_toggle_enabled: Arc::new(on_toggle_enabled),
            state: Mutex::new(SharedState::new()),
            stop_flag: AtomicBool::new(false),
            debug,
        })
    }

    pub fn stop(&self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        self.scheduler.cancel_pending();
    }

    pub fn on_config_updated(&self, cfg: &AppConfig) {
        if !cfg.enabled {
            self.hide_popup(true);
        }
    }

    fn emit_popup_locked(
        &self,
        st: &mut SharedState,
        original: String,
        translated: String,
        visible: bool,
        hint: String,
        result: Option<&TranslationResult>,
    ) {
        st.popup_visible = visible;
        let popup = PopupState {
            original,
            translated,
            caret_rect: st.last_caret,
            visible,
            hint,
            is_dict: result.map(|r| r.is_dict).unwrap_or(false),
            phonetic: result.map(|r| r.phonetic.clone()).unwrap_or_default(),
            definitions: result.map(|r| r.definitions.clone()).unwrap_or_default(),
        };
        (self.on_popup)(popup);
    }

    pub fn hide_popup(&self, clear_state: bool) {
        self.scheduler.cancel_pending();
        let mut st = self.state.lock().unwrap();
        st.needs_translate = false;
        if clear_state {
            st.latest_original.clear();
            st.latest_result = None;
        }
        if st.popup_visible {
            self.emit_popup_locked(&mut st, String::new(), String::new(), false, String::new(), None);
        }
    }

    /// Returns `true` if the keyboard hook should swallow this key event so the target app
    /// does not also type the trigger character (e.g. `q` from `Alt+Q`).
    pub fn handle_key_event(self: &Arc<Self>, vk: u16, is_down: bool) -> bool {
        let now = Instant::now();
        let cfg = self.config_store.get();

        let action = {
            let mut st = self.state.lock().unwrap();
            st.last_key_time = now;
            st.hotkey_state.on_key_event(
                vk,
                is_down,
                now,
                &cfg.replace_hotkey,
                &cfg.force_capture_hotkey,
            )
        };

        // Never swallow modifier keys themselves (Alt/Ctrl/Shift) so OS modifier state stays clean
        let is_modifier_vk = matches!(vk, 0x10 | 0x11 | 0x12 | 0xA0..=0xA5);

        match action {
            HotkeyAction::ActivityOnly => false,
            HotkeyAction::ToggleEnabled => {
                (self.on_toggle_enabled)();
                !is_modifier_vk
            }
            HotkeyAction::ForceCapture => {
                if !cfg.enabled {
                    return false;
                }
                let this = Arc::clone(self);
                let cfg_clone = cfg.clone();
                // Pause UIA briefly while synthetic Ctrl+C / Ctrl+A runs
                {
                    let mut st = self.state.lock().unwrap();
                    st.suppress_until = Some(now + Duration::from_millis(450));
                }
                thread::spawn(move || {
                    let Some((raw, _was_selected)) = capture_focused_or_selected_text() else {
                        return;
                    };
                    let mut stripped = raw.trim().to_string();
                    if stripped.is_empty() {
                        return;
                    }
                    let char_count = stripped.chars().count();
                    if char_count > cfg_clone.max_input_length {
                        stripped = stripped
                            .chars()
                            .skip(char_count - cfg_clone.max_input_length)
                            .collect();
                    }
                    if detect_target_language(&stripped, &cfg_clone.direction).is_none() {
                        return;
                    }
                    let caret = get_win32_caret_rect().unwrap_or_else(get_cursor_caret_rect);
                    {
                        let mut st = this.state.lock().unwrap();
                        st.last_control_id = None; // Keep popup alive in UIA black-box apps (e.g. WeChat 4.x)
                        st.last_caret = caret;
                        st.last_text = stripped.clone();
                        st.is_multiline = false;
                        st.force_hide = false;
                        st.needs_translate = false;
                        st.latest_original = stripped.clone();
                        st.latest_result = None;
                        let loading = if cfg_clone.dict_for_single_word
                            && is_single_word_query(&stripped)
                        {
                            "查词中..."
                        } else {
                            "翻译中..."
                        };
                        this.emit_popup_locked(
                            &mut st,
                            stripped.clone(),
                            loading.to_string(),
                            true,
                            String::new(),
                            None,
                        );
                    }
                    this.dispatch_async_translation(cfg_clone, stripped);
                });
                !is_modifier_vk
            }
            HotkeyAction::Replace => {
                let replace_job = {
                    let mut st = self.state.lock().unwrap();
                    if st.popup_visible {
                        if let Some(res) = st.latest_result.clone() {
                            if !res.replace_text.is_empty() {
                                let text = res.replace_text;
                                let multiline = st.is_multiline;
                                st.suppress_until = Some(now + Duration::from_millis(650));
                                st.last_text = text.clone();
                                st.needs_translate = false;
                                st.latest_original.clear();
                                st.latest_result = None;
                                self.scheduler.cancel_pending();
                                self.emit_popup_locked(
                                    &mut st,
                                    String::new(),
                                    String::new(),
                                    false,
                                    String::new(),
                                    None,
                                );
                                Some((text, multiline))
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                };

                let did_replace = replace_job.is_some();
                if let Some((text, multiline)) = replace_job {
                    thread::spawn(move || {
                        let _ = replace_input_with_translation(&text, multiline);
                    });
                }
                did_replace && !is_modifier_vk
            }
            HotkeyAction::Copy => {
                let mut copied = false;
                let mut st = self.state.lock().unwrap();
                if st.popup_visible {
                    if let Some(res) = st.latest_result.clone() {
                        if !res.replace_text.is_empty() && set_clipboard_text(&res.replace_text) {
                            copied = true;
                            let orig = st.latest_original.clone();
                            let hint = format!("已复制: {} ✓", res.replace_text);
                            self.emit_popup_locked(
                                &mut st,
                                orig,
                                res.display_text.clone(),
                                true,
                                hint,
                                Some(&res),
                            );
                        }
                    }
                }
                copied && !is_modifier_vk
            }
            HotkeyAction::HideEsc => {
                let mut st = self.state.lock().unwrap();
                st.force_hide = true;
                st.needs_translate = false;
                st.latest_original.clear();
                st.latest_result = None;
                self.scheduler.cancel_pending();
                if st.popup_visible {
                    self.emit_popup_locked(
                        &mut st,
                        String::new(),
                        String::new(),
                        false,
                        String::new(),
                        None,
                    );
                }
                false
            }
            HotkeyAction::EnterClear => {
                let mut st = self.state.lock().unwrap();
                st.last_text.clear();
                st.needs_translate = false;
                st.latest_original.clear();
                st.latest_result = None;
                self.scheduler.cancel_pending();
                if st.popup_visible {
                    self.emit_popup_locked(
                        &mut st,
                        String::new(),
                        String::new(),
                        false,
                        String::new(),
                        None,
                    );
                }
                false
            }
        }
    }

    pub fn start_background_thread(self: &Arc<Self>) {
        let controller = Arc::clone(self);
        thread::Builder::new()
            .name("t2t-uia-watcher".into())
            .spawn(move || controller.run_uia_loop())
            .expect("spawn watcher thread");
    }

    fn run_uia_loop(self: Arc<Self>) {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let automation: IUIAutomation =
                match CoCreateInstance(&CUIAutomation, None, CLSCTX_ALL) {
                    Ok(a) => a,
                    Err(e) => {
                        if self.debug {
                            eprintln!("[DEBUG] CoCreateInstance(CUIAutomation) failed: {e}");
                        }
                        CoUninitialize();
                        return;
                    }
                };

            while !self.stop_flag.load(Ordering::SeqCst) {
                let cfg = self.config_store.get();
                if !cfg.enabled {
                    thread::sleep(Duration::from_millis(380));
                    continue;
                }

                let now = Instant::now();
                let suppressed = {
                    let st = self.state.lock().unwrap();
                    st.suppress_until.map(|t| now < t).unwrap_or(false)
                };
                if suppressed {
                    thread::sleep(Duration::from_millis(80));
                    continue;
                }

                let inspected = self.inspect_focused(&automation, &cfg);
                match inspected {
                    None => {
                        let mut st = self.state.lock().unwrap();
                        if st.last_control_id.is_some() {
                            st.last_control_id = None;
                            st.last_text.clear();
                            st.needs_translate = false;
                            st.latest_original.clear();
                            st.latest_result = None;
                            self.scheduler.cancel_pending();
                            if st.popup_visible {
                                self.emit_popup_locked(
                                    &mut st,
                                    String::new(),
                                    String::new(),
                                    false,
                                    String::new(),
                                    None,
                                );
                            }
                        }
                    }
                    Some(info) => {
                        let mut dispatch_text: Option<String> = None;
                        {
                            let mut st = self.state.lock().unwrap();
                            if let Some(c) = info.caret {
                                st.last_caret = c;
                            }
                            st.is_multiline = info.is_multiline;

                            // Control switched: if user was actively typing in the SAME process
                            // within the last 1.0s (e.g. IME commit or Lexical/ProseMirror creating
                            // a new paragraph node), do NOT swallow the newly committed text!
                            let control_changed = st.last_control_id.as_ref() != Some(&info.runtime_id);
                            let same_proc_active_typing = st.last_pid == info.pid
                                && info.pid != 0
                                && now.duration_since(st.last_key_time) <= Duration::from_millis(1000);

                            if control_changed && !same_proc_active_typing {
                                st.last_pid = info.pid;
                                st.last_control_id = Some(info.runtime_id);
                                st.last_text = info.text;
                                st.force_hide = false;
                                st.needs_translate = false;
                                st.latest_original.clear();
                                st.latest_result = None;
                                self.scheduler.cancel_pending();
                                if st.popup_visible {
                                    self.emit_popup_locked(
                                        &mut st,
                                        String::new(),
                                        String::new(),
                                        false,
                                        String::new(),
                                        None,
                                    );
                                }
                            } else {
                                if control_changed {
                                    st.last_pid = info.pid;
                                    st.last_control_id = Some(info.runtime_id);
                                }
                                if info.text != st.last_text {
                                    st.last_text = info.text.clone();
                                    st.last_change_time = now;
                                    st.force_hide = false;
                                    self.scheduler.cancel_pending();

                                    let stripped = info.text.trim().to_string();
                                    let skip = if stripped.is_empty() {
                                        true
                                    } else {
                                        should_skip_translation(&stripped, cfg.smart_filter)
                                    };
                                    let target = if stripped.is_empty() {
                                        None
                                    } else {
                                        detect_target_language(&stripped, &cfg.direction)
                                    };
                                    if self.debug {
                                        println!(
                                            "[DEBUG] change text={stripped:?} skip={skip} target={target:?}"
                                        );
                                    }

                                    if !stripped.is_empty() && !skip && target.is_some() {
                                        st.needs_translate = true;
                                        st.latest_original = stripped.clone();
                                        st.latest_result = None;
                                        let loading = if cfg.dict_for_single_word
                                            && is_single_word_query(&stripped)
                                        {
                                            "查词中..."
                                        } else {
                                            "翻译中..."
                                        };
                                        self.emit_popup_locked(
                                            &mut st,
                                            stripped,
                                            loading.to_string(),
                                            true,
                                            String::new(),
                                            None,
                                        );
                                    } else {
                                        st.needs_translate = false;
                                        st.latest_original.clear();
                                        st.latest_result = None;
                                        if st.popup_visible {
                                            self.emit_popup_locked(
                                                &mut st,
                                                String::new(),
                                                String::new(),
                                                false,
                                                String::new(),
                                                None,
                                            );
                                        }
                                    }
                                }

                                if st.needs_translate && !st.force_hide {
                                    let elapsed = now.duration_since(st.last_change_time).as_secs_f64();
                                    if elapsed >= cfg.debounce_delay {
                                        st.needs_translate = false;
                                        let snap = st.last_text.trim().to_string();
                                        if !snap.is_empty() {
                                            dispatch_text = Some(snap);
                                        }
                                    }
                                }
                            }
                        }

                        if let Some(text_snap) = dispatch_text {
                            self.dispatch_async_translation(cfg, text_snap);
                        }
                    }
                }

                let active = {
                    let st = self.state.lock().unwrap();
                    now.duration_since(st.last_key_time) <= Duration::from_secs(3)
                };
                thread::sleep(Duration::from_millis(if active { 80 } else { 380 }));
            }

            CoUninitialize();
        }
    }

    fn dispatch_async_translation(self: &Arc<Self>, cfg: AppConfig, text_snap: String) {
        let req_id = self.scheduler.next_request_id();
        let sched = Arc::clone(&self.scheduler);
        let this = Arc::clone(self);

        self.tokio_handle.spawn(async move {
            let outcome = sched.translate(&cfg, &text_snap).await;
            if !sched.is_latest(req_id) {
                return;
            }
            let mut st = this.state.lock().unwrap();
            if st.force_hide || st.last_text.trim() != text_snap {
                return;
            }
            match outcome {
                Ok(Some(res)) => {
                    st.latest_original = text_snap.clone();
                    st.latest_result = Some(res.clone());
                    this.emit_popup_locked(
                        &mut st,
                        text_snap,
                        res.display_text.clone(),
                        true,
                        String::new(),
                        Some(&res),
                    );
                }
                Ok(None) => {}
                Err(err) => {
                    st.latest_original = text_snap.clone();
                    st.latest_result = None;
                    let short: String = err.chars().take(88).collect();
                    this.emit_popup_locked(
                        &mut st,
                        text_snap,
                        format!("翻译失败: {short}"),
                        true,
                        String::new(),
                        None,
                    );
                }
            }
        });
    }

    unsafe fn inspect_focused(
        &self,
        automation: &IUIAutomation,
        cfg: &AppConfig,
    ) -> Option<FocusedControlInfo> {
        let ctrl: IUIAutomationElement = automation.GetFocusedElement().ok()?;

        // 1. Privacy: block password controls
        if ctrl.CurrentIsPassword().map(|b| b.as_bool()).unwrap_or(false) {
            return None;
        }

        // 2. Privacy: block blacklisted processes
        let pid = ctrl.CurrentProcessId().unwrap_or(0) as u32;
        let proc_name = get_process_name_by_pid(pid);
        let blacklist = cfg.normalized_blacklist();
        if !proc_name.is_empty() && blacklist.contains(&proc_name) {
            return None;
        }

        // 3. Only editable control types (plus Office slide/canvas textboxes like PowerPoint)
        let ctrl_type = ctrl.CurrentControlType().ok()?;
        let is_editable_type = ctrl_type == UIA_EditControlTypeId
            || ctrl_type == UIA_DocumentControlTypeId
            || ctrl_type == UIA_ComboBoxControlTypeId
            || OFFICE_CUSTOM_TEXT_PROCESSES.contains(&proc_name.as_str());
        if !is_editable_type {
            if self.debug {
                let name = ctrl.CurrentName().map(|b| b.to_string()).unwrap_or_default();
                let cls = ctrl.CurrentClassName().map(|b| b.to_string()).unwrap_or_default();
                let sig = format!("SKIP-TYPE|{proc_name}|{}|{cls}|{name}", ctrl_type.0);
                let mut st = self.state.lock().unwrap();
                if st.last_debug_sig != sig {
                    st.last_debug_sig = sig;
                    let has_vp = ctrl.GetCurrentPattern(UIA_ValuePatternId).is_ok();
                    let has_tp = ctrl.GetCurrentPattern(UIA_TextPatternId).is_ok();
                    println!(
                        "[DEBUG-SKIP] reason=ctrl_type proc={proc_name} type={} class={cls:?} name={name:?} has_vp={has_vp} has_tp={has_tp}",
                        ctrl_type.0
                    );
                }
            }
            return None;
        }

        let runtime_id = read_runtime_id(&ctrl).unwrap_or_else(|| vec![pid as i32, ctrl_type.0]);
        let mut is_multiline = ctrl_type == UIA_DocumentControlTypeId
            || MULTILINE_EDITORS.contains(&proc_name.as_str());
        let mut caret = get_win32_caret_rect();

        // 4. ValuePattern check (IsReadOnly + fallback text)
        let mut vp_raw_full = String::new();
        let mut vp_line = String::new();
        let mut has_vp = false;
        let mut vp_is_multiline_doc = false;
        if let Ok(pat_unk) = ctrl.GetCurrentPattern(UIA_ValuePatternId) {
            if let Ok(vp) = pat_unk.cast::<IUIAutomationValuePattern>() {
                has_vp = true;
                if vp.CurrentIsReadOnly().map(|b| b.as_bool()).unwrap_or(false) {
                    return None;
                }
                if let Ok(bstr) = vp.CurrentValue() {
                    let raw = clean_invisible(&bstr.to_string());
                    let trimmed = raw.trim_end_matches(['\r', '\n']);
                    if !trimmed.is_empty() {
                        vp_raw_full = trimmed.to_string();
                        if trimmed.contains('\n') || trimmed.contains('\r') {
                            is_multiline = true;
                            vp_is_multiline_doc = true;
                            vp_line = last_non_empty_line(trimmed);
                        } else {
                            vp_line = trimmed.to_string();
                        }
                    }
                }
            }
        }

        // 5. TextPattern check (Paragraph extraction + caret selection rect)
        let mut tp_line = String::new();
        let mut has_tp = false;
        if let Ok(pat_unk) = ctrl.GetCurrentPattern(UIA_TextPatternId) {
            if let Ok(tp) = pat_unk.cast::<IUIAutomationTextPattern>() {
                has_tp = true;
                if let Ok(sel_arr) = tp.GetSelection() {
                    if sel_arr.Length().unwrap_or(0) > 0 {
                        if let Ok(first_sel) = sel_arr.GetElement(0) {
                            if caret.is_none() {
                                caret = read_first_bounding_rect(&first_sel);
                            }
                            if let Ok(cloned) = first_sel.Clone() {
                                let _ = cloned.ExpandToEnclosingUnit(TextUnit_Paragraph);
                                let mut para = cloned
                                    .GetText(cfg.max_input_length as i32)
                                    .map(|b| clean_invisible(&b.to_string()))
                                    .unwrap_or_default();

                                if para.trim().is_empty() {
                                    if let Ok(cloned2) = first_sel.Clone() {
                                        if cloned2
                                            .MoveEndpointByUnit(
                                                TextPatternRangeEndpoint_Start,
                                                TextUnit_Character,
                                                -1,
                                            )
                                            .unwrap_or(0)
                                            != 0
                                        {
                                            let _ = cloned2.ExpandToEnclosingUnit(TextUnit_Paragraph);
                                            para = cloned2
                                                .GetText(cfg.max_input_length as i32)
                                                .map(|b| clean_invisible(&b.to_string()))
                                                .unwrap_or_default();
                                        }
                                    }
                                }

                                let cleaned = para.trim_end_matches(['\r', '\n']);
                                if cleaned.contains('\n') || cleaned.contains('\r') {
                                    tp_line = last_non_empty_line(cleaned);
                                } else {
                                    tp_line = cleaned.to_string();
                                }
                            }
                        }
                    }
                }

                if !is_multiline || tp_line.is_empty() {
                    if let Ok(doc) = tp.DocumentRange() {
                        if let Ok(sample) = doc.GetText((cfg.max_input_length + 100) as i32) {
                            let s = clean_invisible(&sample.to_string());
                            if s.contains('\n') || s.contains('\r') {
                                is_multiline = true;
                            }
                            // Fallback for rich web/Electron inputs (e.g. Lexical/ProseMirror)
                            // where GetSelection() is briefly empty right after IME commit.
                            if tp_line.is_empty() && s.chars().count() <= cfg.max_input_length {
                                let trimmed = s.trim_end_matches(['\r', '\n']);
                                if !trimmed.is_empty() {
                                    tp_line = if trimmed.contains('\n') || trimmed.contains('\r') {
                                        last_non_empty_line(trimmed)
                                    } else {
                                        trimmed.to_string()
                                    };
                                }
                            }
                        }
                    }
                }
            }
        }

        if !has_tp && !has_vp {
            if self.debug {
                let name = ctrl.CurrentName().map(|b| b.to_string()).unwrap_or_default();
                let cls = ctrl.CurrentClassName().map(|b| b.to_string()).unwrap_or_default();
                let sig = format!("SKIP-NOPAT|{proc_name}|{}|{cls}|{name}", ctrl_type.0);
                let mut st = self.state.lock().unwrap();
                if st.last_debug_sig != sig {
                    st.last_debug_sig = sig;
                    println!(
                        "[DEBUG-SKIP] reason=no_pattern proc={proc_name} type={} class={cls:?} name={name:?}",
                        ctrl_type.0
                    );
                }
            }
            return None;
        }

        let prefer_value_pattern =
            ctrl_type == UIA_EditControlTypeId || ctrl_type == UIA_ComboBoxControlTypeId;
        let is_long_doc_editor = ctrl_type == UIA_DocumentControlTypeId
            || matches!(
                proc_name.as_str(),
                "obsidian.exe" | "notepad.exe" | "notepad++.exe" | "winword.exe" | "wps.exe"
            );
        let mut text = choose_best_text(
            &tp_line,
            &vp_line,
            &vp_raw_full,
            has_vp && prefer_value_pattern && !vp_is_multiline_doc,
            vp_is_multiline_doc && has_tp,
            is_long_doc_editor,
        );

        let char_count = text.chars().count();
        if char_count > cfg.max_input_length {
            text = text.chars().skip(char_count - cfg.max_input_length).collect();
        }

        if caret.is_none() {
            if let Ok(rect) = ctrl.CurrentBoundingRectangle() {
                if rect.right > rect.left && rect.bottom > rect.top {
                    let bottom = rect.bottom.min(rect.top + 32);
                    caret = Some(CaretRect {
                        left: rect.left + 10,
                        top: rect.top,
                        bottom,
                    });
                }
            }
        }

        if self.debug {
            let sig = format!("{proc_name}|{}|{is_multiline}|{tp_line:?}|{vp_line:?}", ctrl_type.0);
            let mut st = self.state.lock().unwrap();
            if st.last_debug_sig != sig {
                st.last_debug_sig = sig;
                println!(
                    "[DEBUG] proc={proc_name} type={} multiline={is_multiline} caret={caret:?} tp={tp_line:?} vp={vp_line:?}",
                    ctrl_type.0
                );
            }
        }

        Some(FocusedControlInfo {
            pid,
            runtime_id,
            text,
            caret,
            is_multiline,
        })
    }
}

struct FocusedControlInfo {
    pid: u32,
    runtime_id: Vec<i32>,
    text: String,
    caret: Option<CaretRect>,
    is_multiline: bool,
}

fn clean_invisible(s: &str) -> String {
    s.replace(['\u{FFFC}', '\u{200B}'], "")
}

/// Choose the most accurate text between TextPattern and ValuePattern:
/// - Single-line EditControl with ValuePattern (e.g. Antigravity single line, WeChat, web inputs):
///   ValuePattern is the single source of truth.
/// - Multi-line ValuePattern + TextPattern:
///   - If `tp_line` is non-empty AND actually appears inside `vp_raw_full` (e.g. Obsidian / Notepad
///     where `tp_line` is the true caret line inside the document), use `tp_line`.
///   - If `tp_line` is non-empty but NOT in `vp_raw_full` (e.g. Antigravity `Shift+Enter` where
///     `tp_line` is sibling UI label `"Add context"` while `vp_raw_full` is `"使用翻译\n测试"`),
///     ignore the bogus `tp_line` and use `vp_line` (`"测试"`).
///   - If `tp_line` is empty: in long document editors (Obsidian/Notepad/Word) return `""` so empty
///     lines stay hidden; in short chat boxes fall back to `vp_line`.
pub fn choose_best_text(
    tp_line: &str,
    vp_line: &str,
    vp_raw_full: &str,
    use_value_pattern_authoritative: bool,
    vp_is_multiline_with_tp: bool,
    is_long_doc_editor: bool,
) -> String {
    if vp_is_multiline_with_tp {
        let tp_trimmed = tp_line.trim();
        if !tp_trimmed.is_empty() {
            if vp_raw_full.contains(tp_trimmed) {
                return tp_trimmed.to_string();
            }
            // tp_line is an unrelated sibling UI label (e.g. "Add context")
            return vp_line.to_string();
        }
        return if is_long_doc_editor {
            String::new()
        } else {
            vp_line.to_string()
        };
    }

    if use_value_pattern_authoritative {
        vp_line.to_string()
    } else if !tp_line.is_empty() {
        if !vp_line.is_empty() && vp_line.len() > tp_line.len() && vp_line.contains(tp_line) {
            vp_line.to_string()
        } else {
            tp_line.to_string()
        }
    } else if !vp_line.is_empty() {
        vp_line.to_string()
    } else {
        String::new()
    }
}

fn last_non_empty_line(s: &str) -> String {
    s.lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .to_string()
}

unsafe fn read_runtime_id(ctrl: &IUIAutomationElement) -> Option<Vec<i32>> {
    let sa = ctrl.GetRuntimeId().ok()?;
    if sa.is_null() {
        return None;
    }
    let lbound = SafeArrayGetLBound(sa, 1).ok()?;
    let ubound = SafeArrayGetUBound(sa, 1).ok()?;
    if ubound < lbound {
        let _ = SafeArrayDestroy(sa);
        return None;
    }
    let count = (ubound - lbound + 1) as usize;
    let mut ptr = std::ptr::null_mut();
    let res = if SafeArrayAccessData(sa, &mut ptr).is_ok() {
        let slice = std::slice::from_raw_parts(ptr as *const i32, count);
        let vec = slice.to_vec();
        let _ = SafeArrayUnaccessData(sa);
        Some(vec)
    } else {
        None
    };
    let _ = SafeArrayDestroy(sa);
    res
}

unsafe fn read_first_bounding_rect(
    range: &windows::Win32::UI::Accessibility::IUIAutomationTextRange,
) -> Option<CaretRect> {
    let sa = range.GetBoundingRectangles().ok()?;
    if sa.is_null() {
        return None;
    }
    let lbound = SafeArrayGetLBound(sa, 1).ok()?;
    let ubound = SafeArrayGetUBound(sa, 1).ok()?;
    let count = (ubound - lbound + 1) as usize;
    let mut ptr = std::ptr::null_mut();
    let res = if count >= 4 && SafeArrayAccessData(sa, &mut ptr).is_ok() {
        let slice = std::slice::from_raw_parts(ptr as *const f64, count);
        let left = slice[0] as i32;
        let top = slice[1] as i32;
        let height = slice[3] as i32;
        let _ = SafeArrayUnaccessData(sa);
        if left == 0 && top == 0 && height == 0 {
            None
        } else {
            let bottom = if height > 0 { top + height } else { top + 20 };
            Some(CaretRect { left, top, bottom })
        }
    } else {
        None
    };
    let _ = SafeArrayDestroy(sa);
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_choose_best_text_edit_vs_document() {
        // EditControl with single-line ValuePattern (e.g. Antigravity single line)
        assert_eq!(choose_best_text("Add context", "测试", "测试", true, false, false), "测试");
        assert_eq!(choose_best_text("Message input", "", "", true, false, false), "");

        // Antigravity Shift+Enter multi-line: tp is bogus sibling label "Add context", NOT in vp_raw_full
        assert_eq!(
            choose_best_text("Add context", "测试", "使用翻译\n测试", false, true, false),
            "测试"
        );

        // Obsidian multi-line doc: tp is the real caret line inside vp_raw_full
        assert_eq!(
            choose_best_text("效果 ", "文档最后一行", "第一行\n效果\n文档最后一行", false, true, true),
            "效果"
        );
        // Obsidian empty line: hide instead of showing document's last line
        assert_eq!(
            choose_best_text("", "文档最后一行", "第一行\n\n文档最后一行", false, true, true),
            ""
        );

        // DocumentControl (e.g. Word/PPT): prefer TextPattern caret line
        assert_eq!(choose_best_text("你好", "Add context", "", false, false, true), "你好");
        assert_eq!(choose_best_text("", "大家好", "大家好", false, false, false), "大家好");
        assert_eq!(choose_best_text("好", "大家好", "大家好", false, false, false), "大家好");
        assert_eq!(choose_best_text("Hello world", "", "", false, false, false), "Hello world");
    }
}
