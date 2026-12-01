"""Thread-safe Windows clipboard helper and smart layered text replacement."""

from __future__ import annotations

import ctypes
import threading
import time
from typing import Optional

from pynput.keyboard import Controller, Key

CF_UNICODETEXT = 13
GMEM_MOVEABLE = 0x0002

_user32 = ctypes.windll.user32
_kernel32 = ctypes.windll.kernel32

_kernel32.GlobalAlloc.argtypes = [ctypes.c_uint, ctypes.c_size_t]
_kernel32.GlobalAlloc.restype = ctypes.c_void_p
_kernel32.GlobalLock.argtypes = [ctypes.c_void_p]
_kernel32.GlobalLock.restype = ctypes.c_void_p
_kernel32.GlobalUnlock.argtypes = [ctypes.c_void_p]
_kernel32.GlobalUnlock.restype = ctypes.c_bool
_user32.GetClipboardData.argtypes = [ctypes.c_uint]
_user32.GetClipboardData.restype = ctypes.c_void_p
_user32.SetClipboardData.argtypes = [ctypes.c_uint, ctypes.c_void_p]
_user32.SetClipboardData.restype = ctypes.c_void_p

_clipboard_lock = threading.Lock()
_kb_controller = Controller()


def get_clipboard_text() -> Optional[str]:
    """Read Unicode text from Windows clipboard (returns None if empty/non-text)."""
    with _clipboard_lock:
        if not _user32.OpenClipboard(None):
            return None
        try:
            handle = _user32.GetClipboardData(CF_UNICODETEXT)
            if not handle:
                return None
            ptr = _kernel32.GlobalLock(handle)
            if not ptr:
                return None
            try:
                return ctypes.wstring_at(ptr)
            finally:
                _kernel32.GlobalUnlock(handle)
        except Exception:
            return None
        finally:
            _user32.CloseClipboard()


def set_clipboard_text(text: str) -> bool:
    """Write Unicode text to Windows clipboard."""
    with _clipboard_lock:
        for _ in range(5):
            if _user32.OpenClipboard(None):
                break
            time.sleep(0.015)
        else:
            return False

        try:
            _user32.EmptyClipboard()
            encoded = text.encode("utf-16-le") + b"\x00\x00"
            h_mem = _kernel32.GlobalAlloc(GMEM_MOVEABLE, len(encoded))
            if not h_mem:
                return False
            ptr = _kernel32.GlobalLock(h_mem)
            if not ptr:
                return False
            try:
                ctypes.memmove(ptr, encoded, len(encoded))
            finally:
                _kernel32.GlobalUnlock(h_mem)
            return bool(_user32.SetClipboardData(CF_UNICODETEXT, h_mem))
        except Exception:
            return False
        finally:
            _user32.CloseClipboard()


def _release_modifiers() -> None:
    """Ensure modifier keys from the trigger hotkey (e.g. Alt+Enter) are released."""
    for mod in (Key.alt, Key.alt_l, Key.alt_r, Key.ctrl, Key.ctrl_l, Key.ctrl_r, Key.shift):
        try:
            _kb_controller.release(mod)
        except Exception:
            pass


def replace_input_with_translation(translated_text: str, is_multiline: bool) -> bool:
    """Smart layered replacement:
    - Single-line / chat input: Ctrl+A -> Ctrl+V
    - Multi-line editor (VS Code, Word, Notepad): Home -> Shift+End -> Ctrl+V
      (never sends Ctrl+A to avoid wiping the entire document)
    Automatically backs up and restores previous clipboard text.
    """
    if not translated_text:
        return False

    previous_clip = get_clipboard_text()
    if not set_clipboard_text(translated_text):
        return False

    # Wait briefly for user's Alt+Enter keys to settle and explicitly release Alt
    time.sleep(0.05)
    _release_modifiers()
    time.sleep(0.02)

    try:
        if is_multiline:
            # Select current line only
            _kb_controller.tap(Key.home)
            time.sleep(0.02)
            with _kb_controller.pressed(Key.shift):
                _kb_controller.tap(Key.end)
            time.sleep(0.025)
        else:
            # Select entire single-line / chat box
            with _kb_controller.pressed(Key.ctrl):
                _kb_controller.tap("a")
            time.sleep(0.025)

        # Paste translated text
        with _kb_controller.pressed(Key.ctrl):
            _kb_controller.tap("v")
    except Exception:
        return False

    # Restore previous clipboard asynchronously if it wasn't overwritten by user
    if previous_clip is not None and previous_clip != translated_text:
        def _restore() -> None:
            time.sleep(0.22)
            if get_clipboard_text() == translated_text:
                set_clipboard_text(previous_clip)

        threading.Thread(target=_restore, daemon=True).start()

    return True
