"""Type2translate - Real-time IME-aware caret translation assistant for Windows."""

from __future__ import annotations

import sys

from PyQt6.QtCore import QObject, pyqtSignal
from PyQt6.QtWidgets import QApplication

from src.config import AppConfig, ConfigManager, format_hotkey_label
from src.translator import TranslationScheduler
from src.ui.floating_window import CaretFloatingWindow
from src.ui.settings_dialog import SettingsDialog
from src.ui.tray import TrayController
from src.watcher import InputWatcher, PopupState


class SignalBridge(QObject):
    """Thread-safe bridge from background UIA/translation threads to Qt GUI thread."""

    popup_updated = pyqtSignal(object)  # PopupState
    toggle_requested = pyqtSignal()


def main() -> int:
    debug = "--debug" in sys.argv
    app = QApplication(sys.argv)
    app.setApplicationName("Type2translate")
    app.setQuitOnLastWindowClosed(False)

    config_manager = ConfigManager()
    scheduler = TranslationScheduler(config_manager.config)
    floating_window = CaretFloatingWindow(config_manager.config)
    settings_dialog: SettingsDialog | None = None

    bridge = SignalBridge()
    bridge.popup_updated.connect(floating_window.apply_state)

    def on_toggle_enabled() -> None:
        new_state = not config_manager.config.enabled
        config_manager.update(enabled=new_state)
        tray.show_message(
            "Type2translate",
            "实时翻译已启用" if new_state else "实时翻译已暂停",
        )

    bridge.toggle_requested.connect(on_toggle_enabled)

    watcher = InputWatcher(
        config=config_manager.config,
        scheduler=scheduler,
        on_popup_update=lambda state: bridge.popup_updated.emit(state),
        on_toggle_enabled=lambda: bridge.toggle_requested.emit(),
        debug=debug,
    )

    def open_settings() -> None:
        nonlocal settings_dialog
        if settings_dialog is None:
            settings_dialog = SettingsDialog(config_manager)
        else:
            settings_dialog.load_from_config(config_manager.config)
        settings_dialog.show()
        settings_dialog.raise_()
        settings_dialog.activateWindow()

    def quit_app() -> None:
        watcher.stop()
        scheduler.shutdown()
        floating_window.hide()
        tray.hide()
        app.quit()

    tray = TrayController(
        config_manager=config_manager,
        on_open_settings=open_settings,
        on_quit=quit_app,
    )

    def on_config_changed(cfg: AppConfig) -> None:
        scheduler.update_config(cfg)
        watcher.update_config(cfg)
        floating_window.update_config(cfg)
        tray.sync_from_config(cfg)

    config_manager.subscribe(on_config_changed)
    watcher.start()

    hk_label = format_hotkey_label(config_manager.config.replace_hotkey)
    tray.show_message(
        "Type2translate 已启动",
        f"{hk_label} 一键替换上屏 · Alt+C 复制 · Ctrl+Alt+T 暂停/恢复",
    )

    return app.exec()


if __name__ == "__main__":
    sys.exit(main())
