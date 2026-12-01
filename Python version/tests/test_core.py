"""Automated unit and connectivity tests for Type2translate."""

from __future__ import annotations

import threading
import time
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import MagicMock

from pynput import keyboard

from src.config import AppConfig, ConfigManager, format_hotkey_label
from src.translator import (
    EdgeFreeTranslator,
    GoogleFreeTranslator,
    TranslationResult,
    TranslationScheduler,
    YoudaoDictLookup,
    detect_target_language,
    is_single_word_query,
    should_skip_translation,
)
from src.ui.floating_window import format_popup_html
from src.watcher import InputWatcher


class TestSmartFilterAndDirection(unittest.TestCase):
    def test_skip_noise(self) -> None:
        noise_samples = [
            "",
            "   ",
            "123456",
            "2026-11-30",
            "v1.2.3",
            "a",
            "https://github.com/openai/openai-python",
            "www.google.com",
            "user@example.com",
            r"D:\MySofeware\Type2translate\main.py",
            "/usr/local/bin/python",
            "def get_user_info(uid):",
            "const result = items.map(x => x.id);",
            "getUserProfile",
            "user_auth_token",
            "a == b && c != d",
            "git commit -m 'fix'",
        ]
        for sample in noise_samples:
            with self.subTest(sample=sample):
                self.assertTrue(
                    should_skip_translation(sample, smart_filter=True),
                    f"Expected noise to be skipped: {sample!r}",
                )

    def test_keep_natural_language(self) -> None:
        valid_samples = [
            "你好，请问今天有空吗？",
            "帮我把这段代码重构一下",
            "Hello, how are you doing today?",
            "Please review this pull request when you have a moment.",
            "今天天气不错",
        ]
        for sample in valid_samples:
            with self.subTest(sample=sample):
                self.assertFalse(
                    should_skip_translation(sample, smart_filter=True),
                    f"Expected natural language NOT to be skipped: {sample!r}",
                )

    def test_direction_detection(self) -> None:
        self.assertEqual(detect_target_language("你好世界", "auto"), "en")
        self.assertEqual(detect_target_language("Hello world", "auto"), "zh-Hans")

        self.assertEqual(detect_target_language("你好世界", "zh2en"), "en")
        self.assertIsNone(detect_target_language("Hello world", "zh2en"))

        self.assertIsNone(detect_target_language("你好世界", "en2zh"))
        self.assertEqual(detect_target_language("Hello world", "en2zh"), "zh-Hans")


    def test_single_word_vs_sentence(self) -> None:
        for w in ["apple", "serendipity", "well-known", "don't", "测试", "苹果", "机器学习"]:
            self.assertTrue(is_single_word_query(w), f"Expected word: {w}")
        for s in ["Hello world", "今天天气不错，我们走吧", "这是一个长句子测试", "a b"]:
            self.assertFalse(is_single_word_query(s), f"Expected sentence: {s}")


class TestSchedulerRaceAndCache(unittest.TestCase):
    def test_anti_race_and_lru_cache(self) -> None:
        cfg = AppConfig(engine_mode="free", free_provider="edge", dict_for_single_word=False)
        scheduler = TranslationScheduler(cfg)
        try:
            call_count = 0

            def fake_translate(text: str, target: str) -> str:
                nonlocal call_count
                call_count += 1
                if text == "慢请求句子":
                    time.sleep(0.25)
                    return "slow result"
                return f"fast:{text}"

            scheduler._edge.translate = MagicMock(side_effect=fake_translate)

            results: list[tuple[int, str, TranslationResult]] = []
            done = threading.Event()

            def on_ok(req_id: int, orig: str, res: TranslationResult) -> None:
                results.append((req_id, orig, res))
                if orig == "快请求句子":
                    done.set()

            scheduler.submit("慢请求句子", on_ok, lambda *_: None)
            scheduler.submit("快请求句子", on_ok, lambda *_: None)

            self.assertTrue(done.wait(timeout=2.0))
            time.sleep(0.32)  # Wait for slow request to finish and confirm it was dropped

            self.assertEqual(len(results), 1)
            self.assertEqual(results[0][1], "快请求句子")
            self.assertEqual(results[0][2].replace_text, "fast:快请求句子")

            # Verify LRU cache hit avoids re-calling underlying translator
            before_calls = call_count
            cached = scheduler.translate_sync("快请求句子")
            self.assertIsNotNone(cached)
            self.assertEqual(cached.replace_text, "fast:快请求句子")
            self.assertEqual(call_count, before_calls)
        finally:
            scheduler.shutdown()


class TestConfigManager(unittest.TestCase):
    def test_load_update_persist_and_notify(self) -> None:
        with TemporaryDirectory() as tmp:
            cfg_path = Path(tmp) / "config.json"
            cm = ConfigManager(cfg_path)
            self.assertTrue(cfg_path.exists())
            self.assertEqual(cm.config.free_provider, "edge")

            notified: list[AppConfig] = []
            cm.subscribe(lambda c: notified.append(c))
            cm.update(engine_mode="api", model="qwen-plus", debounce_delay=0.6)

            self.assertEqual(len(notified), 1)
            self.assertEqual(notified[0].model, "qwen-plus")

            # Reload from disk
            cm2 = ConfigManager(cfg_path)
            self.assertEqual(cm2.config.engine_mode, "api")
            self.assertEqual(cm2.config.model, "qwen-plus")
            self.assertAlmostEqual(cm2.config.debounce_delay, 0.6)


class TestHtmlEscaping(unittest.TestCase):
    def test_special_chars_escaped(self) -> None:
        rendered = format_popup_html(
            "vector<int> & x",
            "<b>bold</b> & safe",
            replace_hotkey_label=format_hotkey_label("double_alt"),
        )
        self.assertIn("vector&lt;int&gt; &amp; x", rendered)
        self.assertIn("&lt;b&gt;bold&lt;/b&gt; &amp; safe", rendered)
        self.assertIn("双击 Alt 替换", rendered)
        self.assertNotIn("<b>bold</b>", rendered)


class TestHotkeysAndOpacity(unittest.TestCase):
    def test_hotkey_label_formatting(self) -> None:
        self.assertEqual(format_hotkey_label("double_alt"), "双击 Alt")
        self.assertEqual(format_hotkey_label("alt+alt"), "双击 Alt")
        self.assertEqual(format_hotkey_label("double_ctrl"), "双击 Ctrl")
        self.assertEqual(format_hotkey_label("ctrl+shift+space"), "Ctrl+Shift+Space")
        self.assertEqual(format_hotkey_label("alt+r"), "Alt+R")

    def test_double_alt_pure_vs_alt_tab(self) -> None:
        cfg = AppConfig(replace_hotkey="double_alt")
        sched = TranslationScheduler(cfg)
        try:
            watcher = InputWatcher(cfg, sched, lambda _: None, lambda: None)
            triggered = []
            watcher._trigger_replace = lambda: triggered.append(True)

            # Alt+Tab should NOT count as first tap of double-Alt
            watcher._on_key_press(keyboard.Key.alt_l)
            watcher._on_key_press(keyboard.Key.tab)
            watcher._on_key_release(keyboard.Key.tab)
            watcher._on_key_release(keyboard.Key.alt_l)
            watcher._on_key_press(keyboard.Key.alt_l)
            watcher._on_key_release(keyboard.Key.alt_l)
            self.assertEqual(len(triggered), 0)

            # Pure second Alt tap immediately after pure first tap SHOULD trigger
            watcher._on_key_press(keyboard.Key.alt_l)
            watcher._on_key_release(keyboard.Key.alt_l)
            self.assertEqual(len(triggered), 1)
        finally:
            sched.shutdown()

    def test_custom_combo_hotkey(self) -> None:
        cfg = AppConfig(replace_hotkey="ctrl+shift+space")
        sched = TranslationScheduler(cfg)
        try:
            watcher = InputWatcher(cfg, sched, lambda _: None, lambda: None)
            triggered = []
            watcher._trigger_replace = lambda: triggered.append(True)

            watcher._on_key_press(keyboard.Key.ctrl_l)
            watcher._on_key_press(keyboard.Key.shift)
            watcher._on_key_press(keyboard.Key.space)
            self.assertEqual(len(triggered), 1)
        finally:
            sched.shutdown()

    def test_opacity_clamping(self) -> None:
        with TemporaryDirectory() as tmp:
            cfg_path = Path(tmp) / "config.json"
            cfg_path.write_text('{"popup_opacity": 10, "replace_hotkey": "alt+alt"}', encoding="utf-8")
            cm = ConfigManager(cfg_path)
            self.assertEqual(cm.config.popup_opacity, 30)
            self.assertEqual(cm.config.replace_hotkey, "double_alt")


class TestEdgeFreeLiveConnectivity(unittest.TestCase):
    def test_edge_live_zh_and_en(self) -> None:
        translator = EdgeFreeTranslator(timeout=8.0)
        try:
            en = translator.translate("你好，世界", "en")
            zh = translator.translate("Good morning, how are you?", "zh-Hans")
            self.assertTrue(len(en) > 0)
            self.assertTrue(len(zh) > 0)
            self.assertRegex(en.lower(), r"hello|world")
            self.assertRegex(zh, r"[\u4e00-\u9fff]")
        finally:
            translator.close()

    def test_google_live_zh_and_en(self) -> None:
        translator = GoogleFreeTranslator(timeout=8.0)
        try:
            en = translator.translate("你好，世界", "en")
            zh = translator.translate("Good morning, how are you?", "zh-Hans")
            self.assertTrue(len(en) > 0)
            self.assertTrue(len(zh) > 0)
            self.assertRegex(en.lower(), r"hello|world")
            self.assertRegex(zh, r"[\u4e00-\u9fff]")
        finally:
            translator.close()


    def test_youdao_dict_live_en_and_zh(self) -> None:
        lookup = YoudaoDictLookup(timeout=8.0)
        try:
            res_en = lookup.lookup("serendipity", "zh-Hans")
            self.assertIsNotNone(res_en)
            self.assertTrue(res_en.is_dict)
            self.assertTrue(len(res_en.phonetic) > 0)
            self.assertTrue(len(res_en.definitions) >= 1)
            self.assertNotIn("n.", res_en.replace_text)

            res_zh = lookup.lookup("苹果", "en")
            self.assertIsNotNone(res_zh)
            self.assertTrue(res_zh.is_dict)
            self.assertEqual(res_zh.replace_text.lower(), "apple")
            self.assertTrue(len(res_zh.phonetic) > 0, "Expected English phonetic for Chinese word lookup")
        finally:
            lookup.close()


if __name__ == "__main__":
    unittest.main()
