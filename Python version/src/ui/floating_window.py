"""Multi-monitor high-DPI aware, mouse-transparent floating translation popup."""

from __future__ import annotations

import html
from typing import List, Optional, Tuple

from PyQt6.QtCore import Qt
from PyQt6.QtGui import QFont, QScreen
from PyQt6.QtWidgets import QApplication, QLabel, QVBoxLayout, QWidget

from ..config import AppConfig, format_hotkey_label
from ..watcher import PopupState


def format_popup_html(
    original: str,
    translated: str,
    hint: str = "",
    *,
    is_dict: bool = False,
    phonetic: str = "",
    definitions: Optional[List[str]] = None,
    replace_hotkey_label: str = "双击 Alt",
) -> str:
    """Safely render popup HTML for both dictionary lookup and sentence translation."""
    display_orig = original if len(original) <= 48 else "..." + original[-48:]
    safe_orig = html.escape(display_orig)
    safe_trans = html.escape(translated)

    is_loading = translated in ("翻译中...", "查词中...")
    if hint:
        footer_html = (
            f"<div style='color:#34C759; font-size:10px; margin-top:5px;'>"
            f"{html.escape(hint)}</div>"
        )
    elif translated and not is_loading and not translated.startswith("翻译失败"):
        footer_html = (
            f"<div style='color:#8E8E93; font-size:10px; margin-top:5px;'>"
            f"{html.escape(replace_hotkey_label)} 替换 · Alt+C 复制 · Esc 隐藏</div>"
        )
    else:
        footer_html = ""

    if is_dict and definitions:
        badge = (
            "<span style='background-color:#2563EB; color:#FFFFFF; font-size:10px; "
            "padding:1px 5px; border-radius:3px;'>词典</span>"
        )
        header = (
            f"<div style='margin-bottom:2px;'>{badge} "
            f"<span style='color:#E5E5EA; font-size:12.5px; font-weight:600;'>{safe_orig}</span></div>"
        )
        phon_html = (
            f"<div style='color:#60A5FA; font-size:11.5px; margin-bottom:4px;'>"
            f"{html.escape(phonetic)}</div>"
            if phonetic
            else ""
        )
        def_lines = "".join(
            f"<div style='color:#FFFFFF; font-size:12.5px; line-height:1.4;'>{html.escape(d)}</div>"
            for d in definitions[:4]
        )
        return f"{header}{phon_html}{def_lines}{footer_html}"

    return (
        f"<div style='color:#A1A1A6; font-size:11px; margin-bottom:3px;'>{safe_orig}</div>"
        f"<div style='color:#FFFFFF; font-size:13px; font-weight:600; line-height:1.35;'>{safe_trans}</div>"
        f"{footer_html}"
    )


def map_physical_to_logical(phys_x: int, phys_y: int) -> Tuple[int, int, QScreen]:
    """Convert Win32/UIA physical screen pixels to Qt logical coordinates on the matching screen."""
    screens = QApplication.screens()
    primary = QApplication.primaryScreen()

    for screen in screens:
        dpr = screen.devicePixelRatio() or 1.0
        geo = screen.geometry()
        # In Qt6 on Windows with Per-Monitor V2, geo.x()/y() are logical origins
        # and native physical bounds span width*dpr x height*dpr from the scaled origin.
        phys_left = int(round(geo.x() * dpr))
        phys_top = int(round(geo.y() * dpr))
        phys_right = phys_left + int(round(geo.width() * dpr))
        phys_bottom = phys_top + int(round(geo.height() * dpr))

        if phys_left <= phys_x < phys_right and phys_top <= phys_y < phys_bottom:
            logical_x = geo.x() + int(round((phys_x - phys_left) / dpr))
            logical_y = geo.y() + int(round((phys_y - phys_top) / dpr))
            return logical_x, logical_y, screen

    # Fallback: use primary screen DPR
    dpr = (primary.devicePixelRatio() if primary else 1.0) or 1.0
    return int(round(phys_x / dpr)), int(round(phys_y / dpr)), primary


class CaretFloatingWindow(QWidget):
    """Frameless, top-most, non-focusable, mouse-transparent translation popup."""

    def __init__(self, config: AppConfig) -> None:
        super().__init__()
        self._config = config

        self.setWindowFlags(
            Qt.WindowType.FramelessWindowHint
            | Qt.WindowType.WindowStaysOnTopHint
            | Qt.WindowType.Tool
            | Qt.WindowType.WindowDoesNotAcceptFocus
        )
        self.setAttribute(Qt.WidgetAttribute.WA_TranslucentBackground)
        self.setAttribute(Qt.WidgetAttribute.WA_TransparentForMouseEvents)
        self.setAttribute(Qt.WidgetAttribute.WA_ShowWithoutActivating)

        layout = QVBoxLayout()
        layout.setContentsMargins(0, 0, 0, 0)

        self.label = QLabel()
        self.label.setFont(QFont("Microsoft YaHei", 10))
        self.label.setWordWrap(True)
        self.label.setMaximumWidth(440)
        self.label.setTextFormat(Qt.TextFormat.RichText)
        self.label.setStyleSheet(
            """
            QLabel {
                background-color: rgba(26, 26, 30, 238);
                color: #F2F2F7;
                border-radius: 9px;
                padding: 8px 12px;
                border: 1px solid rgba(255, 255, 255, 42);
            }
            """
        )
        layout.addWidget(self.label)
        self.setLayout(layout)
        self._apply_opacity()

    def _apply_opacity(self) -> None:
        opacity = max(30, min(100, int(self._config.popup_opacity))) / 100.0
        self.setWindowOpacity(opacity)

    def update_config(self, config: AppConfig) -> None:
        self._config = config
        self._apply_opacity()
        if not config.enabled:
            self.hide()

    def apply_state(self, state: PopupState) -> None:
        if not state.visible or not state.original.strip():
            self.hide()
            return

        self.label.setText(
            format_popup_html(
                state.original,
                state.translated,
                state.hint,
                is_dict=state.is_dict,
                phonetic=state.phonetic,
                definitions=state.definitions,
                replace_hotkey_label=format_hotkey_label(self._config.replace_hotkey),
            )
        )
        self.label.adjustSize()
        size = self.label.sizeHint()
        win_w = min(440, max(120, size.width()))
        win_h = max(40, self.label.heightForWidth(win_w))
        self.resize(win_w, win_h)

        phys_left, phys_top, phys_bottom = state.caret_rect
        lx, ly_top, screen = map_physical_to_logical(phys_left, phys_top)
        _, ly_bottom, _ = map_physical_to_logical(phys_left, phys_bottom)

        avail = screen.availableGeometry() if screen else QApplication.primaryScreen().availableGeometry()

        # Clamp X within the active monitor's available bounds (supports negative coordinates!)
        margin = 10
        target_x = min(lx, avail.right() - win_w - margin)
        target_x = max(avail.left() + margin, target_x)

        # Position above caret by default to avoid overlapping Chinese IME candidate window
        gap = 10
        if self._config.popup_position == "below":
            target_y = ly_bottom + gap
            if target_y + win_h > avail.bottom() - margin:
                target_y = ly_top - win_h - gap
        else:
            target_y = ly_top - win_h - gap
            if target_y < avail.top() + margin:
                target_y = ly_bottom + gap

        target_y = max(avail.top() + margin, min(target_y, avail.bottom() - win_h - margin))

        self.move(target_x, target_y)
        if not self.isVisible():
            self.show()
