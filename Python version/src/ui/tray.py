"""System tray icon and quick-switch menu for Type2translate."""

from __future__ import annotations

from typing import Callable

from PyQt6.QtCore import Qt
from PyQt6.QtGui import QAction, QActionGroup, QColor, QFont, QIcon, QPainter, QPixmap
from PyQt6.QtWidgets import QMenu, QSystemTrayIcon

from ..config import AppConfig, ConfigManager


def create_tray_icon(enabled: bool) -> QIcon:
    """Draw a clean vector-like badge icon without external image assets."""
    size = 64
    pixmap = QPixmap(size, size)
    pixmap.fill(Qt.GlobalColor.transparent)

    painter = QPainter(pixmap)
    painter.setRenderHint(QPainter.RenderHint.Antialiasing)

    bg_color = QColor("#2563EB") if enabled else QColor("#6B7280")
    painter.setBrush(bg_color)
    painter.setPen(Qt.PenStyle.NoPen)
    painter.drawRoundedRect(4, 4, size - 8, size - 8, 14, 14)

    painter.setPen(QColor("#FFFFFF"))
    painter.setFont(QFont("Segoe UI", 28, QFont.Weight.Bold))
    painter.drawText(pixmap.rect(), Qt.AlignmentFlag.AlignCenter, "译")
    painter.end()

    return QIcon(pixmap)


class TrayController:
    """Manages the system tray icon, quick toggles, settings trigger, and exit."""

    def __init__(
        self,
        config_manager: ConfigManager,
        on_open_settings: Callable[[], None],
        on_quit: Callable[[], None],
    ) -> None:
        self._cm = config_manager
        self._on_open_settings = on_open_settings
        self._on_quit = on_quit

        self.tray = QSystemTrayIcon()
        self.tray.activated.connect(self._on_activated)

        self.menu = QMenu()

        # Enable / Pause toggle
        self.act_enabled = QAction("启用实时翻译 (Ctrl+Alt+T)", self.menu)
        self.act_enabled.setCheckable(True)
        self.act_enabled.triggered.connect(self._toggle_enabled)
        self.menu.addAction(self.act_enabled)

        self.menu.addSeparator()

        # Engine submenu
        engine_menu = self.menu.addMenu("翻译引擎")
        self._engine_group = QActionGroup(engine_menu)
        self._engine_group.setExclusive(True)

        self.act_edge = self._add_radio(engine_menu, self._engine_group, "Edge / Bing 免费（国内直连）", lambda: self._set_engine("free", "edge"))
        self.act_google = self._add_radio(engine_menu, self._engine_group, "Google 免费", lambda: self._set_engine("free", "google"))
        self.act_api = self._add_radio(engine_menu, self._engine_group, "大模型 API (OpenAI 兼容)", lambda: self._set_engine("api", self._cm.config.free_provider))

        # Direction submenu
        dir_menu = self.menu.addMenu("翻译方向")
        self._dir_group = QActionGroup(dir_menu)
        self._dir_group.setExclusive(True)

        self.act_dir_auto = self._add_radio(dir_menu, self._dir_group, "自动中↔英互译", lambda: self._cm.update(direction="auto"))
        self.act_dir_zh2en = self._add_radio(dir_menu, self._dir_group, "仅中 → 英", lambda: self._cm.update(direction="zh2en"))
        self.act_dir_en2zh = self._add_radio(dir_menu, self._dir_group, "仅英 → 中", lambda: self._cm.update(direction="en2zh"))

        self.menu.addSeparator()

        act_settings = QAction("设置...", self.menu)
        act_settings.triggered.connect(self._on_open_settings)
        self.menu.addAction(act_settings)

        act_quit = QAction("退出", self.menu)
        act_quit.triggered.connect(self._on_quit)
        self.menu.addAction(act_quit)

        self.tray.setContextMenu(self.menu)
        self.sync_from_config(self._cm.config)
        self.tray.show()

    @staticmethod
    def _add_radio(menu: QMenu, group: QActionGroup, text: str, handler: Callable[[], None]) -> QAction:
        act = QAction(text, menu)
        act.setCheckable(True)
        act.triggered.connect(handler)
        group.addAction(act)
        menu.addAction(act)
        return act

    def _on_activated(self, reason: QSystemTrayIcon.ActivationReason) -> None:
        if reason == QSystemTrayIcon.ActivationReason.DoubleClick:
            self._on_open_settings()

    def _toggle_enabled(self, checked: bool) -> None:
        self._cm.update(enabled=checked)

    def _set_engine(self, mode: str, provider: str) -> None:
        self._cm.update(engine_mode=mode, free_provider=provider)

    def sync_from_config(self, cfg: AppConfig) -> None:
        self.tray.setIcon(create_tray_icon(cfg.enabled))
        status_text = "运行中" if cfg.enabled else "已暂停"
        engine_label = (
            f"API ({cfg.model})"
            if cfg.engine_mode == "api"
            else ("Edge/Bing 免费" if cfg.free_provider == "edge" else "Google 免费")
        )
        self.tray.setToolTip(f"Type2translate - {status_text} | {engine_label}")

        self.act_enabled.setChecked(cfg.enabled)

        if cfg.engine_mode == "api":
            self.act_api.setChecked(True)
        elif cfg.free_provider == "google":
            self.act_google.setChecked(True)
        else:
            self.act_edge.setChecked(True)

        if cfg.direction == "zh2en":
            self.act_dir_zh2en.setChecked(True)
        elif cfg.direction == "en2zh":
            self.act_dir_en2zh.setChecked(True)
        else:
            self.act_dir_auto.setChecked(True)

    def show_message(self, title: str, message: str) -> None:
        self.tray.showMessage(title, message, QSystemTrayIcon.MessageIcon.Information, 2000)

    def hide(self) -> None:
        self.tray.hide()
