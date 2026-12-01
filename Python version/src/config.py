"""Configuration management for Type2translate."""

from __future__ import annotations

import json
import os
import sys
from dataclasses import asdict, dataclass, field
from pathlib import Path
from typing import Callable, List

DEFAULT_BLACKLIST_PROCESSES = [
    "keepass.exe",
    "keepassxc.exe",
    "1password.exe",
    "bitwarden.exe",
    "lastpass.exe",
    "enpass.exe",
    "dashlane.exe",
]

DEFAULT_SYSTEM_PROMPT = (
    "你是一个实时输入翻译助手。将用户输入的中文准确、地道地翻译为英文"
    "（若输入为英文则译为中文）。只输出最终译文，不要任何解释、引号或多余标点。"
)

HOTKEY_PRESETS = [
    ("double_alt", "双击 Alt (Alt+Alt)（推荐，不冲突）"),
    ("double_ctrl", "双击 Ctrl (Ctrl+Ctrl)"),
    ("ctrl+shift+space", "Ctrl+Shift+Space"),
    ("alt+space", "Alt+Space"),
    ("alt+r", "Alt+R"),
    ("alt+enter", "Alt+Enter"),
]


def format_hotkey_label(hotkey: str) -> str:
    """Human-readable label for a configured hotkey string."""
    hk = (hotkey or "double_alt").strip().lower()
    if hk in ("double_alt", "alt+alt"):
        return "双击 Alt"
    if hk in ("double_ctrl", "ctrl+ctrl"):
        return "双击 Ctrl"
    parts = [p.strip() for p in hk.split("+") if p.strip()]
    return "+".join(p.capitalize() if len(p) > 1 else p.upper() for p in parts) or "双击 Alt"


@dataclass
class AppConfig:
    # Enable/disable translation globally
    enabled: bool = True

    # Engine mode: "free" or "api"
    engine_mode: str = "free"

    # Free provider: "edge" (Bing/Edge free, China-friendly) or "google"
    free_provider: str = "edge"

    # Direction: "auto", "zh2en", "en2zh"
    direction: str = "auto"

    # Smart noise filtering (skip URLs, paths, code snippets, pure numbers)
    smart_filter: bool = True

    # Use dictionary lookup (phonetics + definitions) for single words, translator for sentences
    dict_for_single_word: bool = True

    # OpenAI-compatible API settings
    api_key: str = ""
    base_url: str = "https://api.deepseek.com/v1"
    model: str = "deepseek-chat"
    system_prompt: str = DEFAULT_SYSTEM_PROMPT

    # UX & timing
    debounce_delay: float = 0.45
    popup_position: str = "above"  # "above" or "below"
    popup_opacity: int = 92        # 30..100 (%)
    replace_hotkey: str = "double_alt"
    max_input_length: int = 400

    # Privacy blacklist (lowercase process names)
    blacklist_processes: List[str] = field(
        default_factory=lambda: list(DEFAULT_BLACKLIST_PROCESSES)
    )

    def normalized_blacklist(self) -> set[str]:
        return {p.strip().lower() for p in self.blacklist_processes if p.strip()}


class ConfigManager:
    """Loads, persists, and notifies subscribers on config changes."""

    def __init__(self, config_path: Path | str | None = None) -> None:
        if config_path is None:
            if getattr(sys, "frozen", False):
                base_dir = Path(sys.executable).resolve().parent
            else:
                base_dir = Path(__file__).resolve().parent.parent
            config_path = base_dir / "config.json"
        self.path = Path(config_path)
        self._listeners: list[Callable[[AppConfig], None]] = []
        self.config: AppConfig = self.load()

    def load(self) -> AppConfig:
        if not self.path.exists():
            cfg = AppConfig()
            self.config = cfg
            self.save(cfg, notify=False)
            return cfg

        try:
            raw = json.loads(self.path.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError):
            cfg = AppConfig()
            self.config = cfg
            return cfg

        defaults = asdict(AppConfig())
        merged = {**defaults}
        for key in defaults:
            if key in raw:
                merged[key] = raw[key]

        # Clamp/validate critical fields
        if merged["engine_mode"] not in ("free", "api"):
            merged["engine_mode"] = "free"
        if merged["free_provider"] not in ("edge", "google"):
            merged["free_provider"] = "edge"
        if merged["direction"] not in ("auto", "zh2en", "en2zh"):
            merged["direction"] = "auto"
        if merged["popup_position"] not in ("above", "below"):
            merged["popup_position"] = "above"
        try:
            merged["debounce_delay"] = max(0.15, min(3.0, float(merged["debounce_delay"])))
        except (TypeError, ValueError):
            merged["debounce_delay"] = 0.45
        try:
            merged["popup_opacity"] = max(30, min(100, int(merged["popup_opacity"])))
        except (TypeError, ValueError):
            merged["popup_opacity"] = 92
        if not isinstance(merged["replace_hotkey"], str) or not merged["replace_hotkey"].strip():
            merged["replace_hotkey"] = "double_alt"
        else:
            hk = merged["replace_hotkey"].strip().lower()
            if hk == "alt+alt":
                hk = "double_alt"
            elif hk == "ctrl+ctrl":
                hk = "double_ctrl"
            merged["replace_hotkey"] = hk

        if not isinstance(merged["blacklist_processes"], list):
            merged["blacklist_processes"] = list(DEFAULT_BLACKLIST_PROCESSES)

        self.config = AppConfig(**merged)
        return self.config

    def save(self, config: AppConfig | None = None, notify: bool = True) -> None:
        if config is not None:
            self.config = config
        self.path.parent.mkdir(parents=True, exist_ok=True)
        tmp_path = self.path.with_suffix(".json.tmp")
        tmp_path.write_text(
            json.dumps(asdict(self.config), ensure_ascii=False, indent=2),
            encoding="utf-8",
        )
        os.replace(tmp_path, self.path)
        if notify:
            self._notify()

    def update(self, **kwargs) -> AppConfig:
        data = asdict(self.config)
        data.update(kwargs)
        self.config = AppConfig(**data)
        self.save(self.config, notify=True)
        return self.config

    def subscribe(self, callback: Callable[[AppConfig], None]) -> None:
        if callback not in self._listeners:
            self._listeners.append(callback)

    def _notify(self) -> None:
        for cb in list(self._listeners):
            try:
                cb(self.config)
            except Exception:
                pass
