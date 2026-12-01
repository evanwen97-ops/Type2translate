"""Win32 & UIA caret position tracking and process name lookup."""

from __future__ import annotations

import ctypes
from ctypes import wintypes
from pathlib import Path
from typing import Optional, Tuple

# (left, top, bottom) in physical screen pixels
CaretRect = Tuple[int, int, int]

PROCESS_QUERY_LIMITED_INFORMATION = 0x1000


class _RECT(ctypes.Structure):
    _fields_ = [
        ("left", ctypes.c_long),
        ("top", ctypes.c_long),
        ("right", ctypes.c_long),
        ("bottom", ctypes.c_long),
    ]


class _GUITHREADINFO(ctypes.Structure):
    _fields_ = [
        ("cbSize", wintypes.DWORD),
        ("flags", wintypes.DWORD),
        ("hwndActive", wintypes.HWND),
        ("hwndFocus", wintypes.HWND),
        ("hwndCapture", wintypes.HWND),
        ("hwndMenuOwner", wintypes.HWND),
        ("hwndMoveSize", wintypes.HWND),
        ("hwndCaret", wintypes.HWND),
        ("rcCaret", _RECT),
    ]


def enable_per_monitor_dpi_awareness() -> None:
    """Ensure Win32 APIs return consistent physical coordinates on high-DPI monitors."""
    try:
        # DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2 = -4
        ctypes.windll.user32.SetProcessDpiAwarenessContext(ctypes.c_void_p(-4))
    except Exception:
        try:
            ctypes.windll.shcore.SetProcessDpiAwareness(2)
        except Exception:
            pass


def get_win32_caret_rect() -> Optional[CaretRect]:
    """Get active system caret (left, top, bottom) in physical screen coordinates."""
    try:
        user32 = ctypes.windll.user32
        fg_win = user32.GetForegroundWindow()
        if not fg_win:
            return None
        thread_id = user32.GetWindowThreadProcessId(fg_win, None)
        if not thread_id:
            return None

        gui_info = _GUITHREADINFO()
        gui_info.cbSize = ctypes.sizeof(_GUITHREADINFO)
        if not user32.GetGUIThreadInfo(thread_id, ctypes.byref(gui_info)):
            return None
        if not gui_info.hwndCaret:
            return None

        pt_top = wintypes.POINT(gui_info.rcCaret.left, gui_info.rcCaret.top)
        pt_bot = wintypes.POINT(gui_info.rcCaret.left, gui_info.rcCaret.bottom)
        user32.ClientToScreen(gui_info.hwndCaret, ctypes.byref(pt_top))
        user32.ClientToScreen(gui_info.hwndCaret, ctypes.byref(pt_bot))

        if pt_top.x == 0 and pt_top.y == 0 and pt_bot.y == 0:
            return None
        bottom = pt_bot.y if pt_bot.y > pt_top.y else pt_top.y + 20
        return (int(pt_top.x), int(pt_top.y), int(bottom))
    except Exception:
        return None


def get_uia_selection_rect(text_pattern) -> Optional[CaretRect]:
    """Get caret rect from UIA TextPattern selection (Chrome/Edge/Electron/VS Code)."""
    try:
        selections = text_pattern.GetSelection()
        if not selections:
            return None
        rects = selections[0].GetBoundingRectangles()
        if not rects:
            return None
        r = rects[0]
        if r.left == 0 and r.top == 0 and r.bottom == 0:
            return None
        bottom = int(r.bottom) if r.bottom > r.top else int(r.top) + 20
        return (int(r.left), int(r.top), bottom)
    except Exception:
        return None


def get_control_fallback_rect(ctrl) -> Optional[CaretRect]:
    """Fallback anchor using the focused control's bounding rectangle."""
    try:
        rect = ctrl.BoundingRectangle
        if not rect or rect.width() <= 0 or rect.height() <= 0:
            return None
        # For tall controls (e.g. editors), anchor near the top-left rather than far bottom
        top = int(rect.top)
        bottom = int(min(rect.bottom, rect.top + 32))
        return (int(rect.left) + 10, top, bottom)
    except Exception:
        return None


def get_process_name_by_pid(pid: int) -> str:
    """Return lowercase executable filename (e.g. 'code.exe') for a Windows PID."""
    if not pid:
        return ""
    kernel32 = ctypes.windll.kernel32
    handle = kernel32.OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, False, int(pid))
    if not handle:
        return ""
    try:
        buf_len = wintypes.DWORD(512)
        buf = ctypes.create_unicode_buffer(buf_len.value)
        if kernel32.QueryFullProcessImageNameW(handle, 0, buf, ctypes.byref(buf_len)):
            return Path(buf.value).name.lower()
        return ""
    except Exception:
        return ""
    finally:
        kernel32.CloseHandle(handle)
