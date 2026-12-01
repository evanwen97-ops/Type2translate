"""Background UIA input watcher and global hotkey coordinator."""

from __future__ import annotations

import threading
import time
from dataclasses import dataclass, field
from typing import Callable, List, Optional

import uiautomation as auto
from pynput import keyboard

from .caret import (
    CaretRect,
    get_control_fallback_rect,
    get_process_name_by_pid,
    get_uia_selection_rect,
    get_win32_caret_rect,
)
from .config import AppConfig
from .replacer import replace_input_with_translation, set_clipboard_text
from .translator import (
    TranslationResult,
    TranslationScheduler,
    detect_target_language,
    is_single_word_query,
    should_skip_translation,
)

_EDITABLE_CONTROL_TYPES = {
    "EditControl",
    "DocumentControl",
    "ComboBoxControl",
}

_MULTILINE_EDITOR_PROCESSES = {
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
    "obsidian.exe",
}


@dataclass
class PopupState:
    original: str
    translated: str
    caret_rect: CaretRect
    visible: bool
    hint: str = ""
    is_dict: bool = False
    phonetic: str = ""
    definitions: List[str] = field(default_factory=list)


class InputWatcher:
    """Monitors focused editable controls via UIA and triggers async translations."""

    ACTIVE_POLL_INTERVAL = 0.08   # 80ms while typing
    IDLE_POLL_INTERVAL = 0.38     # 380ms when idle to save CPU
    ACTIVE_WINDOW_SEC = 3.0

    def __init__(
        self,
        config: AppConfig,
        scheduler: TranslationScheduler,
        on_popup_update: Callable[[PopupState], None],
        on_toggle_enabled: Callable[[], None],
        debug: bool = False,
    ) -> None:
        self._lock = threading.Lock()
        self._config = config
        self._scheduler = scheduler
        self._on_popup_update = on_popup_update
        self._on_toggle_enabled = on_toggle_enabled
        self._debug = debug
        self._last_debug_sig: str = ""

        self._stop_event = threading.Event()
        self._thread: Optional[threading.Thread] = None
        self._kb_listener: Optional[keyboard.Listener] = None

        # Focus & text tracking state
        self._last_control_id: Optional[tuple] = None
        self._last_text: str = ""
        self._last_change_time: float = 0.0
        self._last_key_time: float = 0.0
        self._needs_translate: bool = False
        self._force_hide: bool = False
        self._suppress_until: float = 0.0

        # Active popup & replacement state
        self._last_caret: CaretRect = (500, 500, 520)
        self._popup_visible: bool = False
        self._latest_original: str = ""
        self._latest_result: Optional[TranslationResult] = None
        self._is_multiline: bool = False

        # Modifier & double-tap state for customizable hotkeys
        self._alt_down: bool = False
        self._ctrl_down: bool = False
        self._shift_down: bool = False
        self._alt_used_as_combo: bool = False
        self._ctrl_used_as_combo: bool = False
        self._last_alt_tap_time: float = 0.0
        self._last_ctrl_tap_time: float = 0.0
        self._double_tap_window: float = 0.38

    def update_config(self, config: AppConfig) -> None:
        with self._lock:
            was_enabled = self._config.enabled
            self._config = config
        if was_enabled and not config.enabled:
            self._hide_popup(clear_state=True)

    def start(self) -> None:
        if self._thread and self._thread.is_alive():
            return
        self._stop_event.clear()
        self._kb_listener = keyboard.Listener(
            on_press=self._on_key_press,
            on_release=self._on_key_release,
        )
        self._kb_listener.daemon = True
        self._kb_listener.start()

        self._thread = threading.Thread(target=self._run_loop, name="t2t-watcher", daemon=True)
        self._thread.start()

    def stop(self) -> None:
        self._stop_event.set()
        if self._kb_listener:
            try:
                self._kb_listener.stop()
            except Exception:
                pass

    def _emit_popup(
        self,
        original: str,
        translated: str,
        visible: bool,
        hint: str = "",
        result: Optional[TranslationResult] = None,
    ) -> None:
        self._popup_visible = visible
        self._on_popup_update(
            PopupState(
                original=original,
                translated=translated,
                caret_rect=self._last_caret,
                visible=visible,
                hint=hint,
                is_dict=bool(result and result.is_dict),
                phonetic=result.phonetic if result else "",
                definitions=list(result.definitions) if result else [],
            )
        )

    def _hide_popup(self, clear_state: bool = False) -> None:
        self._scheduler.cancel_pending()
        self._needs_translate = False
        if clear_state:
            self._latest_original = ""
            self._latest_result = None
        if self._popup_visible:
            self._emit_popup("", "", False)

    def _is_key_char(self, key, target_char: str) -> bool:
        try:
            if hasattr(key, "char") and key.char:
                return key.char.lower() == target_char
            # When Ctrl is held, Windows sends control codes (e.g. \x14 for Ctrl+T)
            if hasattr(key, "vk") and key.vk:
                return key.vk == ord(target_char.upper())
        except Exception:
            pass
        return False

    def _matches_combo_hotkey(self, key, hotkey_str: str) -> bool:
        """Check whether the current key press + modifier state matches a combo hotkey."""
        hk = (hotkey_str or "").strip().lower()
        if hk in ("double_alt", "alt+alt", "double_ctrl", "ctrl+ctrl", ""):
            return False

        parts = [p.strip() for p in hk.split("+") if p.strip()]
        if not parts:
            return False

        req_ctrl = "ctrl" in parts
        req_alt = "alt" in parts
        req_shift = "shift" in parts
        main_keys = [p for p in parts if p not in ("ctrl", "alt", "shift")]
        if len(main_keys) != 1:
            return False

        if self._ctrl_down != req_ctrl or self._alt_down != req_alt or self._shift_down != req_shift:
            return False

        target = main_keys[0]
        special_map = {
            "enter": keyboard.Key.enter,
            "return": keyboard.Key.enter,
            "space": keyboard.Key.space,
            "tab": keyboard.Key.tab,
        }
        if target in special_map:
            return key == special_map[target]
        if len(target) == 1:
            return self._is_key_char(key, target)
        return False

    def _trigger_replace(self) -> None:
        if self._popup_visible and self._latest_result and self._latest_result.replace_text:
            text_to_insert = self._latest_result.replace_text
            multiline = self._is_multiline
            # Suppress re-translating the newly pasted translation
            self._suppress_until = time.monotonic() + 0.65
            self._last_text = text_to_insert
            self._hide_popup(clear_state=True)
            threading.Thread(
                target=replace_input_with_translation,
                args=(text_to_insert, multiline),
                daemon=True,
            ).start()

    def _on_key_press(self, key) -> None:
        now = time.monotonic()
        self._last_key_time = now

        with self._lock:
            replace_hk = (self._config.replace_hotkey or "double_alt").strip().lower()

        if key in (keyboard.Key.alt, keyboard.Key.alt_l, keyboard.Key.alt_r):
            if not self._alt_down:
                self._alt_down = True
                self._alt_used_as_combo = False
                if replace_hk in ("double_alt", "alt+alt"):
                    if (now - self._last_alt_tap_time) <= self._double_tap_window:
                        self._last_alt_tap_time = 0.0
                        self._alt_used_as_combo = True
                        self._trigger_replace()
            return

        if key in (keyboard.Key.ctrl, keyboard.Key.ctrl_l, keyboard.Key.ctrl_r):
            if not self._ctrl_down:
                self._ctrl_down = True
                self._ctrl_used_as_combo = False
                if replace_hk in ("double_ctrl", "ctrl+ctrl"):
                    if (now - self._last_ctrl_tap_time) <= self._double_tap_window:
                        self._last_ctrl_tap_time = 0.0
                        self._ctrl_used_as_combo = True
                        self._trigger_replace()
            return

        if key in (keyboard.Key.shift, keyboard.Key.shift_l, keyboard.Key.shift_r):
            self._shift_down = True
            return

        # Any other key pressed while Alt/Ctrl is held disqualifies a pure double-tap
        if self._alt_down:
            self._alt_used_as_combo = True
        if self._ctrl_down:
            self._ctrl_used_as_combo = True

        # Ctrl+Alt+T: global enable/disable toggle
        if self._ctrl_down and self._alt_down and self._is_key_char(key, "t"):
            self._on_toggle_enabled()
            return

        # Configured combo replace hotkey (e.g. Ctrl+Shift+Space, Alt+Space, Alt+R, Alt+Enter)
        if self._matches_combo_hotkey(key, replace_hk):
            self._trigger_replace()
            return

        # Alt+C: copy current translation to clipboard
        if self._alt_down and not self._ctrl_down and self._is_key_char(key, "c"):
            if self._popup_visible and self._latest_result and self._latest_result.replace_text:
                if set_clipboard_text(self._latest_result.replace_text):
                    self._emit_popup(
                        self._latest_original,
                        self._latest_result.display_text,
                        True,
                        hint=f"已复制: {self._latest_result.replace_text} ✓",
                        result=self._latest_result,
                    )
            return

        # Esc: hide popup immediately
        if key == keyboard.Key.esc:
            self._force_hide = True
            self._hide_popup(clear_state=True)
            return

        # Plain Enter: message sent or new line started -> hide popup
        if key == keyboard.Key.enter and not self._alt_down and not self._ctrl_down:
            self._last_text = ""
            self._hide_popup(clear_state=True)

    def _on_key_release(self, key) -> None:
        now = time.monotonic()
        if key in (keyboard.Key.alt, keyboard.Key.alt_l, keyboard.Key.alt_r):
            if self._alt_down and not self._alt_used_as_combo:
                self._last_alt_tap_time = now
            self._alt_down = False
            self._alt_used_as_combo = False
        elif key in (keyboard.Key.ctrl, keyboard.Key.ctrl_l, keyboard.Key.ctrl_r):
            if self._ctrl_down and not self._ctrl_used_as_combo:
                self._last_ctrl_tap_time = now
            self._ctrl_down = False
            self._ctrl_used_as_combo = False
        elif key in (keyboard.Key.shift, keyboard.Key.shift_l, keyboard.Key.shift_r):
            self._shift_down = False

    def _inspect_focused_control(
        self, cfg: AppConfig
    ) -> tuple[Optional[tuple], Optional[str], Optional[CaretRect], bool]:
        """Return (control_id, text, caret_rect, is_multiline).
        Returns (None, None, None, False) if control is blocked, password, or non-editable.
        """
        try:
            ctrl = auto.GetFocusedControl()
            if not ctrl:
                return None, None, None, False

            # 1. Privacy: block password inputs immediately
            try:
                if ctrl.IsPassword:
                    return None, None, None, False
            except Exception:
                pass

            # 2. Privacy: block blacklisted processes (e.g. password managers)
            proc_name = get_process_name_by_pid(ctrl.ProcessId)
            blacklist = cfg.normalized_blacklist()
            if blacklist and proc_name and proc_name in blacklist:
                return None, None, None, False

            # Identify control uniquely to avoid false triggers when switching focus
            try:
                runtime_id = tuple(ctrl.GetRuntimeId() or ())
            except Exception:
                runtime_id = (ctrl.ProcessId, ctrl.ControlTypeName, ctrl.Name)

            ctrl_type = ctrl.ControlTypeName or ""
            # Strictly only watch editable input controls (skip ListItemControl, TextControl, etc.)
            if ctrl_type not in _EDITABLE_CONTROL_TYPES:
                return None, None, None, False

            caret = get_win32_caret_rect()
            text: Optional[str] = None
            is_multiline = (
                ctrl_type == "DocumentControl"
                or proc_name in _MULTILINE_EDITOR_PROCESSES
            )

            # Fetch ValuePattern early so we can check IsReadOnly and use it reliably
            val_pattern = None
            vp_line = ""
            try:
                val_pattern = ctrl.GetValuePattern()
                if val_pattern is not None:
                    if val_pattern.IsReadOnly:
                        return None, None, None, False
                    vp_raw = (val_pattern.Value or "").replace("\ufffc", "").replace("\u200b", "").rstrip("\r\n")
                    if vp_raw:
                        if "\n" in vp_raw or "\r" in vp_raw:
                            is_multiline = True
                            vp_lines = [ln for ln in vp_raw.splitlines() if ln.strip()]
                            vp_line = vp_lines[-1] if vp_lines else ""
                        else:
                            vp_line = vp_raw
            except Exception:
                val_pattern = None

            # 3. Prefer TextPattern for rich editors (Word, VS Code, Chrome, Notepad)
            text_pattern = None
            tp_line = ""
            try:
                text_pattern = ctrl.GetTextPattern()
            except Exception:
                text_pattern = None

            if text_pattern is not None:
                if not caret:
                    caret = get_uia_selection_rect(text_pattern)

                try:
                    selections = text_pattern.GetSelection()
                    if selections:
                        sel = selections[0].Clone()
                        sel.ExpandToEnclosingUnit(auto.TextUnit.Paragraph)
                        para_raw = (sel.GetText(cfg.max_input_length) or "").replace("\ufffc", "").replace("\u200b", "")
                        if not para_raw.strip():
                            sel2 = selections[0].Clone()
                            moved = sel2.MoveEndpointByUnit(
                                auto.TextPatternRangeEndpoint.Start,
                                auto.TextUnit.Character,
                                -1,
                            )
                            if moved:
                                sel2.ExpandToEnclosingUnit(auto.TextUnit.Paragraph)
                                para_raw = (sel2.GetText(cfg.max_input_length) or "").replace("\ufffc", "").replace("\u200b", "")
                        cleaned = para_raw.rstrip("\r\n")
                        if "\n" in cleaned or "\r" in cleaned:
                            lines = [ln for ln in cleaned.splitlines() if ln.strip()]
                            tp_line = lines[-1] if lines else ""
                        else:
                            tp_line = cleaned
                except Exception:
                    tp_line = ""

                # Determine whether this control actually holds multiple lines
                if not is_multiline:
                    try:
                        doc_sample = text_pattern.DocumentRange.GetText(1000) or ""
                        if "\n" in doc_sample or "\r" in doc_sample:
                            is_multiline = True
                    except Exception:
                        pass

            # For EditControl/ComboBoxControl, prefer ValuePattern (actual input value) over TextPattern
            # which may pick up sibling UI labels like "Add context" in Electron apps.
            if ctrl_type in ("EditControl", "ComboBoxControl"):
                text = vp_line if vp_line else tp_line
            elif tp_line:
                if vp_line and len(vp_line) > len(tp_line) and tp_line in vp_line:
                    text = vp_line
                else:
                    text = tp_line
            elif vp_line:
                text = vp_line
            elif text_pattern is not None or val_pattern is not None:
                text = ""

            if text is None:
                return None, None, None, False

            if len(text) > cfg.max_input_length:
                text = text[-cfg.max_input_length:]

            if not caret:
                caret = get_control_fallback_rect(ctrl)

            if self._debug:
                sig = f"{proc_name}|{ctrl_type}|{is_multiline}|{tp_line!r}|{vp_line!r}"
                if sig != self._last_debug_sig:
                    self._last_debug_sig = sig
                    print(
                        f"[DEBUG] proc={proc_name} type={ctrl_type} multiline={is_multiline} "
                        f"caret={caret} tp={tp_line!r} vp={vp_line!r}",
                        flush=True,
                    )

            return runtime_id, text, caret, is_multiline
        except Exception as exc:
            if self._debug:
                print(f"[DEBUG] inspect_error={exc!r}", flush=True)
            return None, None, None, False

    def _run_loop(self) -> None:
        with auto.UIAutomationInitializerInThread():
            while not self._stop_event.is_set():
                with self._lock:
                    cfg = self._config

                if not cfg.enabled:
                    time.sleep(self.IDLE_POLL_INTERVAL)
                    continue

                now = time.monotonic()
                if now < self._suppress_until:
                    time.sleep(self.ACTIVE_POLL_INTERVAL)
                    continue

                ctrl_id, current_text, caret, is_multiline = self._inspect_focused_control(cfg)

                # Blocked / password / non-editable control focused
                if ctrl_id is None or current_text is None:
                    if self._last_control_id is not None:
                        self._last_control_id = None
                        self._last_text = ""
                        self._hide_popup(clear_state=True)
                    self._sleep_adaptive()
                    continue

                if caret:
                    self._last_caret = caret
                self._is_multiline = is_multiline

                # Focus switched to a different control: sync baseline without translating
                if ctrl_id != self._last_control_id:
                    self._last_control_id = ctrl_id
                    self._last_text = current_text
                    self._force_hide = False
                    self._hide_popup(clear_state=True)
                    self._sleep_adaptive()
                    continue

                # Text changed inside the same focused control (covers IME commit!)
                if current_text != self._last_text:
                    self._last_text = current_text
                    self._last_change_time = now
                    self._force_hide = False
                    self._scheduler.cancel_pending()

                    stripped = current_text.strip()
                    skip = should_skip_translation(stripped, cfg.smart_filter) if stripped else True
                    target_lang = detect_target_language(stripped, cfg.direction) if stripped else None
                    if self._debug:
                        print(
                            f"[DEBUG] change text={stripped!r} skip={skip} target={target_lang}",
                            flush=True,
                        )
                    if stripped and not skip and target_lang is not None:
                        self._needs_translate = True
                        self._latest_original = stripped
                        self._latest_result = None
                        loading = (
                            "查词中..."
                            if (cfg.dict_for_single_word and is_single_word_query(stripped))
                            else "翻译中..."
                        )
                        self._emit_popup(stripped, loading, True)
                    else:
                        self._hide_popup(clear_state=True)

                # Debounce threshold reached -> dispatch async translation
                if self._needs_translate and not self._force_hide:
                    if now - self._last_change_time >= cfg.debounce_delay:
                        snapshot = self._last_text.strip()
                        self._needs_translate = False
                        if snapshot:
                            self._scheduler.submit(
                                snapshot,
                                on_success=self._on_translation_success,
                                on_error=self._on_translation_error,
                            )

                self._sleep_adaptive()

    def _on_translation_success(
        self, _req_id: int, original: str, result: TranslationResult
    ) -> None:
        if self._force_hide or self._last_text.strip() != original:
            return
        self._latest_original = original
        self._latest_result = result
        self._emit_popup(original, result.display_text, True, result=result)

    def _on_translation_error(self, _req_id: int, original: str, err_msg: str) -> None:
        if self._force_hide or self._last_text.strip() != original:
            return
        self._latest_original = original
        self._latest_result = None
        short_err = err_msg if len(err_msg) <= 90 else err_msg[:87] + "..."
        self._emit_popup(original, f"翻译失败: {short_err}", True)

    def _sleep_adaptive(self) -> None:
        if (time.monotonic() - self._last_key_time) <= self.ACTIVE_WINDOW_SEC:
            time.sleep(self.ACTIVE_POLL_INTERVAL)
        else:
            time.sleep(self.IDLE_POLL_INTERVAL)
