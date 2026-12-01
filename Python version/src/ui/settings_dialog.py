"""Lightweight PyQt6 GUI settings dialog synced to config.json."""

from __future__ import annotations

from PyQt6.QtCore import Qt
from PyQt6.QtWidgets import (
    QCheckBox,
    QComboBox,
    QDialog,
    QDoubleSpinBox,
    QFormLayout,
    QGroupBox,
    QHBoxLayout,
    QLabel,
    QLineEdit,
    QPlainTextEdit,
    QPushButton,
    QSlider,
    QVBoxLayout,
)

from ..config import HOTKEY_PRESETS, AppConfig, ConfigManager


class SettingsDialog(QDialog):
    """Visual configuration editor for engines, API credentials, UX, and blacklist."""

    def __init__(self, config_manager: ConfigManager, parent=None) -> None:
        super().__init__(parent)
        self._config_manager = config_manager

        self.setWindowTitle("Type2translate 设置")
        self.setMinimumWidth(480)
        self.setWindowFlags(self.windowFlags() & ~Qt.WindowType.WindowContextHelpButtonHint)

        root = QVBoxLayout(self)
        root.setSpacing(12)

        # --- General Group ---
        gen_group = QGroupBox("常规与交互")
        gen_form = QFormLayout(gen_group)

        self.chk_enabled = QCheckBox("启用实时打字翻译（快捷键 Ctrl+Alt+T）")
        gen_form.addRow(self.chk_enabled)

        self.cmb_direction = QComboBox()
        self.cmb_direction.addItem("自动中↔英互译", "auto")
        self.cmb_direction.addItem("仅中 → 英", "zh2en")
        self.cmb_direction.addItem("仅英 → 中", "en2zh")
        gen_form.addRow("翻译方向：", self.cmb_direction)

        self.chk_smart_filter = QCheckBox("智能降噪（自动跳过网址、路径、代码片段、纯数字）")
        gen_form.addRow(self.chk_smart_filter)

        self.chk_dict_word = QCheckBox("单词自动走词典查词（显示音标与多义项，句子走翻译）")
        gen_form.addRow(self.chk_dict_word)

        self.cmb_position = QComboBox()
        self.cmb_position.addItem("光标正上方（推荐，避开中文输入法候选框）", "above")
        self.cmb_position.addItem("光标正下方", "below")
        gen_form.addRow("悬浮窗位置：", self.cmb_position)

        self.spn_debounce = QDoubleSpinBox()
        self.spn_debounce.setRange(0.15, 3.0)
        self.spn_debounce.setSingleStep(0.05)
        self.spn_debounce.setSuffix(" 秒")
        gen_form.addRow("停顿防抖延迟：", self.spn_debounce)

        # Opacity slider (30% - 100%)
        opacity_row = QHBoxLayout()
        self.sld_opacity = QSlider(Qt.Orientation.Horizontal)
        self.sld_opacity.setRange(30, 100)
        self.sld_opacity.setSingleStep(1)
        self.lbl_opacity_val = QLabel("92%")
        self.lbl_opacity_val.setFixedWidth(40)
        self.sld_opacity.valueChanged.connect(
            lambda v: self.lbl_opacity_val.setText(f"{v}%")
        )
        opacity_row.addWidget(self.sld_opacity)
        opacity_row.addWidget(self.lbl_opacity_val)
        gen_form.addRow("悬浮窗透明度：", opacity_row)

        # Replace hotkey preset + custom combo input
        hk_row = QHBoxLayout()
        self.cmb_replace_hk = QComboBox()
        for value, label in HOTKEY_PRESETS:
            self.cmb_replace_hk.addItem(label, value)
        self.cmb_replace_hk.addItem("自定义组合键...", "__custom__")
        self.cmb_replace_hk.currentIndexChanged.connect(self._on_hotkey_preset_changed)

        self.txt_custom_hk = QLineEdit()
        self.txt_custom_hk.setPlaceholderText("如 alt+q 或 ctrl+shift+r")
        self.txt_custom_hk.setFixedWidth(155)
        hk_row.addWidget(self.cmb_replace_hk)
        hk_row.addWidget(self.txt_custom_hk)
        gen_form.addRow("替换上屏热键：", hk_row)

        root.addWidget(gen_group)

        # --- Engine Group ---
        eng_group = QGroupBox("翻译引擎")
        eng_form = QFormLayout(eng_group)

        self.cmb_engine = QComboBox()
        self.cmb_engine.addItem("免费模式 - Edge / Bing（国内直连稳定，免 Key）", ("free", "edge"))
        self.cmb_engine.addItem("免费模式 - Google（免 Key，需可访问 Google）", ("free", "google"))
        self.cmb_engine.addItem("大模型 API（OpenAI / DeepSeek / Qwen / Ollama）", ("api", "edge"))
        self.cmb_engine.currentIndexChanged.connect(self._on_engine_changed)
        eng_form.addRow("当前引擎：", self.cmb_engine)

        self.txt_base_url = QLineEdit()
        self.txt_base_url.setPlaceholderText("https://api.deepseek.com/v1")
        eng_form.addRow("Base URL：", self.txt_base_url)

        key_row = QHBoxLayout()
        self.txt_api_key = QLineEdit()
        self.txt_api_key.setEchoMode(QLineEdit.EchoMode.Password)
        self.txt_api_key.setPlaceholderText("sk-...")
        self.btn_toggle_key = QPushButton("显示")
        self.btn_toggle_key.setFixedWidth(56)
        self.btn_toggle_key.setCheckable(True)
        self.btn_toggle_key.toggled.connect(self._toggle_key_visibility)
        key_row.addWidget(self.txt_api_key)
        key_row.addWidget(self.btn_toggle_key)
        eng_form.addRow("API Key：", key_row)

        self.txt_model = QLineEdit()
        self.txt_model.setPlaceholderText("deepseek-chat")
        eng_form.addRow("模型名称：", self.txt_model)

        self.txt_prompt = QPlainTextEdit()
        self.txt_prompt.setFixedHeight(64)
        eng_form.addRow("System Prompt：", self.txt_prompt)

        root.addWidget(eng_group)

        # --- Privacy Blacklist ---
        priv_group = QGroupBox("隐私保护（黑名单进程，每行一个，密码框已自动全局屏蔽）")
        priv_layout = QVBoxLayout(priv_group)
        self.txt_blacklist = QPlainTextEdit()
        self.txt_blacklist.setFixedHeight(76)
        self.txt_blacklist.setPlaceholderText("keepass.exe\n1password.exe\nbitwarden.exe")
        priv_layout.addWidget(self.txt_blacklist)
        root.addWidget(priv_group)

        # --- Action Buttons ---
        btn_row = QHBoxLayout()
        btn_row.addStretch()
        btn_cancel = QPushButton("取消")
        btn_cancel.clicked.connect(self.reject)
        btn_save = QPushButton("保存并生效")
        btn_save.setDefault(True)
        btn_save.clicked.connect(self._save_and_close)
        btn_row.addWidget(btn_cancel)
        btn_row.addWidget(btn_save)
        root.addLayout(btn_row)

        self.load_from_config(self._config_manager.config)

    def load_from_config(self, cfg: AppConfig) -> None:
        self.chk_enabled.setChecked(cfg.enabled)
        self._select_combo_data(self.cmb_direction, cfg.direction)
        self.chk_smart_filter.setChecked(cfg.smart_filter)
        self.chk_dict_word.setChecked(cfg.dict_for_single_word)
        self._select_combo_data(self.cmb_position, cfg.popup_position)
        self.spn_debounce.setValue(cfg.debounce_delay)
        self.sld_opacity.setValue(max(30, min(100, int(cfg.popup_opacity))))
        self.lbl_opacity_val.setText(f"{self.sld_opacity.value()}%")

        preset_values = {v for v, _ in HOTKEY_PRESETS}
        hk = (cfg.replace_hotkey or "double_alt").strip().lower()
        if hk in preset_values:
            self._select_combo_data(self.cmb_replace_hk, hk)
            self.txt_custom_hk.clear()
        else:
            self._select_combo_data(self.cmb_replace_hk, "__custom__")
            self.txt_custom_hk.setText(hk)
        self._on_hotkey_preset_changed()

        if cfg.engine_mode == "api":
            self.cmb_engine.setCurrentIndex(2)
        elif cfg.free_provider == "google":
            self.cmb_engine.setCurrentIndex(1)
        else:
            self.cmb_engine.setCurrentIndex(0)

        self.txt_base_url.setText(cfg.base_url)
        self.txt_api_key.setText(cfg.api_key)
        self.txt_model.setText(cfg.model)
        self.txt_prompt.setPlainText(cfg.system_prompt)
        self.txt_blacklist.setPlainText("\n".join(cfg.blacklist_processes))
        self._on_engine_changed()

    @staticmethod
    def _select_combo_data(combo: QComboBox, value) -> None:
        for i in range(combo.count()):
            if combo.itemData(i) == value:
                combo.setCurrentIndex(i)
                return

    def _toggle_key_visibility(self, checked: bool) -> None:
        self.txt_api_key.setEchoMode(
            QLineEdit.EchoMode.Normal if checked else QLineEdit.EchoMode.Password
        )
        self.btn_toggle_key.setText("隐藏" if checked else "显示")

    def _on_hotkey_preset_changed(self) -> None:
        is_custom = self.cmb_replace_hk.currentData() == "__custom__"
        self.txt_custom_hk.setVisible(is_custom)
        self.txt_custom_hk.setEnabled(is_custom)

    def _on_engine_changed(self) -> None:
        mode, _ = self.cmb_engine.currentData()
        is_api = mode == "api"
        for widget in (
            self.txt_base_url,
            self.txt_api_key,
            self.btn_toggle_key,
            self.txt_model,
            self.txt_prompt,
        ):
            widget.setEnabled(is_api)

    def _save_and_close(self) -> None:
        mode, provider = self.cmb_engine.currentData()
        blacklist = [
            line.strip().lower()
            for line in self.txt_blacklist.toPlainText().splitlines()
            if line.strip()
        ]
        hk_data = self.cmb_replace_hk.currentData()
        if hk_data == "__custom__":
            replace_hk = self.txt_custom_hk.text().strip().lower() or "double_alt"
        else:
            replace_hk = hk_data

        self._config_manager.update(
            enabled=self.chk_enabled.isChecked(),
            direction=self.cmb_direction.currentData(),
            smart_filter=self.chk_smart_filter.isChecked(),
            dict_for_single_word=self.chk_dict_word.isChecked(),
            popup_position=self.cmb_position.currentData(),
            popup_opacity=self.sld_opacity.value(),
            replace_hotkey=replace_hk,
            debounce_delay=round(self.spn_debounce.value(), 2),
            engine_mode=mode,
            free_provider=provider if mode == "free" else self._config_manager.config.free_provider,
            base_url=self.txt_base_url.text().strip(),
            api_key=self.txt_api_key.text().strip(),
            model=self.txt_model.text().strip(),
            system_prompt=self.txt_prompt.toPlainText().strip(),
            blacklist_processes=blacklist,
        )
        self.accept()
