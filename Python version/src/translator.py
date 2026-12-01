"""Translation engines, smart noise filtering, and async anti-race scheduler."""

from __future__ import annotations

import re
import threading
import time
from collections import OrderedDict
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass, field
from typing import Callable, List, Optional

import httpx
from openai import OpenAI

from .config import AppConfig

_CJK_RE = re.compile(r"[\u4e00-\u9fff]")
_PURE_ZH_WORD_RE = re.compile(r"^[\u4e00-\u9fff]{1,4}$")
_PURE_EN_WORD_RE = re.compile(r"^[A-Za-z][A-Za-z'-]{1,31}$")
_POS_PREFIX_RE = re.compile(r"^(?:[a-z]+\.\s*)+", re.IGNORECASE)
_LATIN_RE = re.compile(r"[A-Za-z]")
_URL_RE = re.compile(
    r"^(?:https?://|ftp://|www\.|localhost:\d+|[\w.-]+\.(?:com|cn|org|net|io|dev|ai|gov|edu)(?:/\S*)?)$",
    re.IGNORECASE,
)
_EMAIL_RE = re.compile(r"^[\w.+-]+@[\w-]+\.[\w.-]+$")
_WIN_PATH_RE = re.compile(r"^[a-zA-Z]:[\\/]")
_UNIX_PATH_RE = re.compile(r"^/(?:usr|etc|var|home|opt|tmp|mnt|Users|bin|dev|proc)/")
_PURE_NUM_SYM_RE = re.compile(r"^[\d\s.,:;!?@#$%^&*()_+\-=\[\]{}|\\/<>~`'\"vV]+$")

_CODE_PREFIX_RE = re.compile(
    r"^\s*(?:def |class |import |from \S+ import |async def |const |let |var |"
    r"function |return |public |private |protected |static |void |int |float |"
    r"double |struct |enum |template\s*<|#include\b|SELECT |INSERT |UPDATE |DELETE |"
    r"CREATE |ALTER |DROP |git |pip |npm |yarn |pnpm |python |cd |ls |dir |kubectl )",
    re.IGNORECASE,
)
_CODE_TOKEN_RE = re.compile(r"(?:=>|->|::|!=|==|<=|>=|\+=|-=|&&|\|\||/\*|\*/|//)")
_CODE_CHARS = set("{}[]();=<>_\\/*|`~$^")
_IDENT_RE = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*$")
_CAMEL_OR_SNAKE_RE = re.compile(r"(?:[a-z][A-Z]|_[a-zA-Z0-9])")


def has_chinese(text: str) -> bool:
    return bool(_CJK_RE.search(text))


def should_skip_translation(text: str, smart_filter: bool = True) -> bool:
    """Return True if the text is noise (empty, URL, file path, code, etc.)."""
    s = text.strip()
    if not s:
        return True

    # Pure numbers/punctuation/symbols
    if _PURE_NUM_SYM_RE.match(s):
        return True

    contains_zh = has_chinese(s)

    # Single Latin character without Chinese is rarely a real sentence
    if not contains_zh and len(s) < 2:
        return True

    if not smart_filter:
        return False

    # URL / Email / File path
    if _URL_RE.match(s) or _EMAIL_RE.match(s):
        return True
    if _WIN_PATH_RE.match(s) or _UNIX_PATH_RE.match(s):
        return True
    if " " not in s and (s.count("/") >= 2 or s.count("\\") >= 2):
        return True

    # If the text contains Chinese, assume user intent is natural language
    if contains_zh:
        return False

    # Heuristics to avoid popping up while writing code in VS Code / IDE
    if _CODE_PREFIX_RE.match(s):
        return True
    if _CODE_TOKEN_RE.search(s):
        return True

    # Single identifier in camelCase or snake_case (e.g. getUserInfo, user_id)
    if _IDENT_RE.match(s) and _CAMEL_OR_SNAKE_RE.search(s):
        return True

    # High ratio of programming punctuation
    code_char_count = sum(1 for ch in s if ch in _CODE_CHARS)
    if len(s) >= 4 and (code_char_count / len(s)) >= 0.22:
        return True

    return False


def detect_target_language(text: str, direction: str) -> Optional[str]:
    """Determine canonical target language ('en' or 'zh-Hans'), or None to skip."""
    contains_zh = has_chinese(text)
    contains_latin = bool(_LATIN_RE.search(text))

    if direction == "zh2en":
        return "en" if contains_zh else None
    if direction == "en2zh":
        return "zh-Hans" if (not contains_zh and contains_latin) else None

    # direction == "auto"
    if contains_zh:
        return "en"
    if contains_latin:
        return "zh-Hans"
    return None


class EdgeFreeTranslator:
    """Free, keyless Microsoft Bing / Edge Translator web endpoint (works reliably in China)."""

    ENTRY_URL = "https://cn.bing.com/translator"
    SESSION_TTL = 900.0  # Refresh IG/token session every 15 minutes

    _IG_RE = re.compile(r'IG:"([A-Za-z0-9]+)"')
    _IID_RE = re.compile(r'data-iid="([^"]+)"')
    _TOKEN_RE = re.compile(r'params_AbusePreventionHelper\s*=\s*\[(\d+),"([^"]+)"')

    def __init__(self, timeout: float = 6.0) -> None:
        self._timeout = timeout
        self._lock = threading.Lock()
        self._base_url: str = ""
        self._referer: str = ""
        self._ig: str = ""
        self._iid: str = "translator.5028"
        self._key: str = ""
        self._token: str = ""
        self._counter: int = 0
        self._session_ts: float = 0.0
        self._client = httpx.Client(
            timeout=timeout,
            follow_redirects=True,
            headers={
                "User-Agent": (
                    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) "
                    "AppleWebKit/537.36 (KHTML, like Gecko) "
                    "Chrome/131.0.0.0 Safari/537.36 Edg/131.0.0.0"
                )
            },
        )

    def _ensure_session(self, force_refresh: bool = False) -> tuple[str, str, str, str, str, str]:
        with self._lock:
            now = time.monotonic()
            if (
                not force_refresh
                and self._token
                and self._ig
                and (now - self._session_ts) < self.SESSION_TTL
            ):
                self._counter += 1
                return (
                    self._base_url,
                    self._referer,
                    self._ig,
                    f"{self._iid}.{self._counter}",
                    self._key,
                    self._token,
                )

            resp = self._client.get(self.ENTRY_URL)
            resp.raise_for_status()
            html_text = resp.text

            ig_m = self._IG_RE.search(html_text)
            tok_m = self._TOKEN_RE.search(html_text)
            if not ig_m or not tok_m:
                raise RuntimeError("Bing 翻译会话初始化失败")

            iid_m = self._IID_RE.search(html_text)
            final_url = str(resp.url)
            self._base_url = final_url.split("/translator")[0]
            self._referer = final_url
            self._ig = ig_m.group(1)
            self._iid = iid_m.group(1) if iid_m else "translator.5028"
            self._key = tok_m.group(1)
            self._token = tok_m.group(2)
            self._counter = 1
            self._session_ts = now
            return (
                self._base_url,
                self._referer,
                self._ig,
                f"{self._iid}.{self._counter}",
                self._key,
                self._token,
            )

    def translate(self, text: str, target: str) -> str:
        bing_target = "en" if target == "en" else "zh-Hans"
        for attempt in range(2):
            base_url, referer, ig, iid, key, token = self._ensure_session(
                force_refresh=(attempt == 1)
            )
            resp = self._client.post(
                f"{base_url}/ttranslatev3",
                params={"isVertical": "1", "IG": ig, "IID": iid},
                headers={
                    "Origin": base_url,
                    "Referer": referer,
                },
                data={
                    "fromLang": "auto-detect",
                    "text": text,
                    "to": bing_target,
                    "token": token,
                    "key": key,
                    "tryFetchingGenderDebiasedTranslations": "true",
                },
            )
            if resp.status_code in (401, 403) and attempt == 0:
                continue
            resp.raise_for_status()
            data = resp.json()
            if isinstance(data, list) and data and "translations" in data[0]:
                return data[0]["translations"][0]["text"].strip()
            if attempt == 0:
                continue
            raise RuntimeError(f"Bing 翻译返回异常: {str(data)[:100]}")
        raise RuntimeError("Bing 翻译请求失败")

    def close(self) -> None:
        self._client.close()


class GoogleFreeTranslator:
    """Free, keyless Google Translate with multi-endpoint fallback to avoid 429 limits."""

    CLIENTS5_URL = "https://clients5.google.com/translate_a/t"
    SINGLE_URL = "https://translate.googleapis.com/translate_a/single"

    def __init__(self, timeout: float = 6.0) -> None:
        self._client = httpx.Client(
            timeout=timeout,
            follow_redirects=True,
            headers={
                "User-Agent": (
                    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) "
                    "AppleWebKit/537.36 (KHTML, like Gecko) "
                    "Chrome/131.0.0.0 Safari/537.36"
                )
            },
        )

    def _translate_clients5(self, text: str, google_target: str) -> str:
        resp = self._client.get(
            self.CLIENTS5_URL,
            params={
                "client": "dict-chrome-ex",
                "sl": "auto",
                "tl": google_target,
                "q": text,
            },
        )
        resp.raise_for_status()
        data = resp.json()
        # Typical formats: [["Hello World", "zh-CN"]] or ["Hello World"]
        if isinstance(data, list) and data:
            first = data[0]
            if isinstance(first, list) and first:
                return str(first[0]).strip()
            if isinstance(first, str):
                return first.strip()
        raise RuntimeError(f"Google clients5 返回异常: {str(data)[:80]}")

    def _translate_single(self, text: str, google_target: str, client_name: str) -> str:
        resp = self._client.get(
            self.SINGLE_URL,
            params={
                "client": client_name,
                "sl": "auto",
                "tl": google_target,
                "dt": "t",
                "q": text,
            },
        )
        resp.raise_for_status()
        data = resp.json()
        parts = [seg[0] for seg in data[0] if seg and seg[0]]
        return "".join(parts).strip()

    def translate(self, text: str, target: str) -> str:
        google_target = "en" if target == "en" else "zh-CN"
        attempts = [
            lambda: self._translate_clients5(text, google_target),
            lambda: self._translate_single(text, google_target, "dict-chrome-ex"),
            lambda: self._translate_single(text, google_target, "at"),
        ]
        last_err: Optional[Exception] = None
        for fn in attempts:
            try:
                result = fn()
                if result:
                    return result
            except Exception as exc:
                last_err = exc
        raise RuntimeError(f"Google 翻译失败: {last_err}")

    def close(self) -> None:
        self._client.close()


class OpenAICompatibleTranslator:
    """OpenAI-compatible LLM translator (DeepSeek, Qwen, OpenAI, Ollama, etc.)."""

    def __init__(self, api_key: str, base_url: str, model: str, system_prompt: str) -> None:
        self.api_key = api_key.strip()
        self.base_url = base_url.strip()
        self.model = model.strip()
        self.system_prompt = system_prompt.strip()
        self._client: Optional[OpenAI] = None

    def _is_local_url(self) -> bool:
        lower = self.base_url.lower()
        return "localhost" in lower or "127.0.0.1" in lower

    def _ensure_client(self) -> OpenAI:
        if not self.api_key and not self._is_local_url():
            raise RuntimeError("请先在设置中填写 API Key")
        if self._client is None:
            self._client = OpenAI(
                api_key=self.api_key or "ollama",
                base_url=self.base_url or None,
                timeout=12.0,
            )
        return self._client

    def translate(self, text: str, target: str) -> str:
        client = self._ensure_client()
        lang_hint = "英文" if target == "en" else "中文"
        prompt = (
            f"{self.system_prompt}\n目标语言：{lang_hint}。"
            if self.system_prompt
            else f"请将以下文本准确、地道地翻译为{lang_hint}，只输出译文："
        )
        resp = client.chat.completions.create(
            model=self.model or "deepseek-chat",
            messages=[
                {"role": "system", "content": prompt},
                {"role": "user", "content": text},
            ],
            temperature=0.3,
            max_tokens=500,
        )
        content = resp.choices[0].message.content or ""
        return content.strip()


@dataclass
class TranslationResult:
    """Unified output for both dictionary word lookup and sentence translation."""

    replace_text: str
    display_text: str
    is_dict: bool = False
    phonetic: str = ""
    definitions: List[str] = field(default_factory=list)


def is_single_word_query(text: str) -> bool:
    """Return True if input looks like a single English word or 1-4 char Chinese word."""
    s = text.strip()
    if not s or " " in s or "\t" in s or "\n" in s:
        return False
    return bool(_PURE_EN_WORD_RE.match(s) or _PURE_ZH_WORD_RE.match(s))


class YoudaoDictLookup:
    """Free, keyless Youdao dictionary lookup (inspired by Saladict) for single words."""

    URL = "https://dict.youdao.com/jsonapi"

    def __init__(self, timeout: float = 5.0) -> None:
        self._client = httpx.Client(
            timeout=timeout,
            follow_redirects=True,
            headers={
                "User-Agent": (
                    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) "
                    "AppleWebKit/537.36 (KHTML, like Gecko) "
                    "Chrome/131.0.0.0 Safari/537.36"
                )
            },
        )

    @staticmethod
    def _clean_en2zh_primary(first_def: str) -> str:
        """Extract a clean primary Chinese meaning for Alt+Enter replacement."""
        cleaned = _POS_PREFIX_RE.sub("", first_def).strip()
        # Split on Chinese/English delimiters to pick the primary gloss
        parts = re.split(r"[；;，,（(]", cleaned)
        return (parts[0].strip() or cleaned).strip()

    @staticmethod
    def _extract_ce_entry(tr_item: dict) -> tuple[str, str]:
        """Parse Youdao 'ce' entry into (display_line, primary_english_word)."""
        try:
            items = tr_item["tr"][0]["l"]["i"]
        except (KeyError, IndexError, TypeError):
            return "", ""

        parts: list[str] = []
        primary_word = ""
        for elem in items:
            if isinstance(elem, str):
                parts.append(elem)
            elif isinstance(elem, dict):
                txt = str(elem.get("#text", "")).strip()
                if txt:
                    parts.append(txt)
                    if not primary_word:
                        primary_word = txt
        display = "".join(parts).strip()
        return display, primary_word

    @staticmethod
    def _extract_phonetic(data: dict, word_obj: Optional[dict] = None) -> str:
        """Extract US/UK phonetic notation from Youdao 'ec' or 'simple' payload."""
        candidates: list[dict] = []
        if isinstance(word_obj, dict):
            candidates.append(word_obj)
        simple_words = data.get("simple", {}).get("word")
        if isinstance(simple_words, list) and simple_words and isinstance(simple_words[0], dict):
            candidates.append(simple_words[0])
        elif isinstance(simple_words, dict):
            candidates.append(simple_words)

        us = ""
        uk = ""
        fallback_phone = ""
        for obj in candidates:
            us = us or str(obj.get("usphone") or "").strip()
            uk = uk or str(obj.get("ukphone") or "").strip()
            fallback_phone = fallback_phone or str(obj.get("phone") or "").strip()

        parts: list[str] = []
        if us:
            parts.append(f"美 /{us}/")
        if uk and uk != us:
            parts.append(f"英 /{uk}/")
        if parts:
            return "  ".join(parts)
        if fallback_phone:
            return f"/{fallback_phone}/"
        return ""

    def _fetch_english_phonetic(self, english_word: str) -> str:
        """Fetch phonetic notation for a translated single English word."""
        word = english_word.strip()
        if not _PURE_EN_WORD_RE.match(word):
            return ""
        try:
            resp = self._client.get(
                self.URL,
                params={"q": word, "doctype": "json", "le": "en"},
            )
            resp.raise_for_status()
            data = resp.json()
            raw_words = data.get("ec", {}).get("word")
            w0 = (
                raw_words[0]
                if isinstance(raw_words, list) and raw_words
                else (raw_words if isinstance(raw_words, dict) else None)
            )
            return self._extract_phonetic(data, w0)
        except Exception:
            return ""

    def lookup(self, word: str, target: str) -> Optional[TranslationResult]:
        resp = self._client.get(
            self.URL,
            params={"q": word, "doctype": "json", "le": "en"},
        )
        resp.raise_for_status()
        data = resp.json()

        # English -> Chinese dictionary entry ('ec')
        if target != "en" and "ec" in data:
            raw_words = data["ec"].get("word")
            w0 = raw_words[0] if isinstance(raw_words, list) and raw_words else (
                raw_words if isinstance(raw_words, dict) else None
            )
            if w0:
                phonetic = self._extract_phonetic(data, w0)

                defs: list[str] = []
                for tr_item in w0.get("trs", [])[:4]:
                    try:
                        line = tr_item["tr"][0]["l"]["i"][0]
                        if line:
                            defs.append(str(line).strip())
                    except (KeyError, IndexError, TypeError):
                        continue

                if defs:
                    primary = self._clean_en2zh_primary(defs[0])
                    return TranslationResult(
                        replace_text=primary,
                        display_text=defs[0],
                        is_dict=True,
                        phonetic=phonetic,
                        definitions=defs,
                    )

        # Chinese -> English dictionary entry ('ce')
        if target == "en" and "ce" in data:
            raw_words = data["ce"].get("word")
            w0 = raw_words[0] if isinstance(raw_words, list) and raw_words else (
                raw_words if isinstance(raw_words, dict) else None
            )
            if w0:
                defs = []
                primary = ""
                for tr_item in w0.get("trs", [])[:4]:
                    disp, eng = self._extract_ce_entry(tr_item)
                    if disp:
                        defs.append(disp)
                    if eng and not primary:
                        primary = eng
                if defs and primary:
                    eng_phonetic = self._fetch_english_phonetic(primary)
                    return TranslationResult(
                        replace_text=primary,
                        display_text=primary,
                        is_dict=True,
                        phonetic=eng_phonetic,
                        definitions=defs,
                    )

        return None

    def close(self) -> None:
        self._client.close()


class TranslationScheduler:
    """Async translation executor with request_id race protection and LRU cache."""

    MAX_CACHE_SIZE = 256

    def __init__(self, config: AppConfig) -> None:
        self._lock = threading.Lock()
        self._config = config
        self._request_id = 0
        self._cache: OrderedDict[tuple[str, str, bool, str], TranslationResult] = OrderedDict()
        self._executor = ThreadPoolExecutor(max_workers=2, thread_name_prefix="t2t-trans")

        self._dict = YoudaoDictLookup()
        self._edge = EdgeFreeTranslator()
        self._google = GoogleFreeTranslator()
        self._llm = self._build_llm(config)

    @staticmethod
    def _build_llm(config: AppConfig) -> OpenAICompatibleTranslator:
        return OpenAICompatibleTranslator(
            api_key=config.api_key,
            base_url=config.base_url,
            model=config.model,
            system_prompt=config.system_prompt,
        )

    def update_config(self, config: AppConfig) -> None:
        with self._lock:
            self._config = config
            self._llm = self._build_llm(config)

    def _engine_signature(self, cfg: AppConfig) -> str:
        if cfg.engine_mode == "api":
            return f"api:{cfg.base_url}:{cfg.model}"
        return f"free:{cfg.free_provider}"

    def cancel_pending(self) -> int:
        """Invalidate any in-flight requests so stale results are discarded."""
        with self._lock:
            self._request_id += 1
            return self._request_id

    def translate_sync(self, text: str) -> Optional[TranslationResult]:
        """Synchronous lookup/translation helper (used by worker threads and tests)."""
        with self._lock:
            cfg = self._config
            llm = self._llm

        if should_skip_translation(text, smart_filter=cfg.smart_filter):
            return None

        target = detect_target_language(text, cfg.direction)
        if target is None:
            return None

        use_dict = bool(cfg.dict_for_single_word and is_single_word_query(text))
        cache_key = (self._engine_signature(cfg), target, use_dict, text)
        with self._lock:
            if cache_key in self._cache:
                self._cache.move_to_end(cache_key)
                return self._cache[cache_key]

        result: Optional[TranslationResult] = None

        # 1. Single-word dictionary lookup first (falls back to translator if not found)
        if use_dict:
            try:
                result = self._dict.lookup(text.strip(), target)
            except Exception:
                result = None

        # 2. Sentence translation (or fallback when word is not in dictionary)
        if result is None:
            if cfg.engine_mode == "api":
                translated = llm.translate(text, target)
            elif cfg.free_provider == "google":
                translated = self._google.translate(text, target)
            else:
                translated = self._edge.translate(text, target)
            result = TranslationResult(
                replace_text=translated,
                display_text=translated,
                is_dict=False,
            )

        with self._lock:
            self._cache[cache_key] = result
            self._cache.move_to_end(cache_key)
            while len(self._cache) > self.MAX_CACHE_SIZE:
                self._cache.popitem(last=False)

        return result

    def submit(
        self,
        text: str,
        on_success: Callable[[int, str, TranslationResult], None],
        on_error: Callable[[int, str, str], None],
    ) -> int:
        """Submit an async lookup/translation; stale responses are dropped automatically."""
        with self._lock:
            self._request_id += 1
            req_id = self._request_id

        def _worker() -> None:
            try:
                result = self.translate_sync(text)
            except Exception as exc:
                with self._lock:
                    is_latest = req_id == self._request_id
                if is_latest:
                    on_error(req_id, text, str(exc))
                return

            with self._lock:
                is_latest = req_id == self._request_id
            if is_latest and result is not None:
                on_success(req_id, text, result)

        self._executor.submit(_worker)
        return req_id

    def shutdown(self) -> None:
        self.cancel_pending()
        self._executor.shutdown(wait=False, cancel_futures=True)
        for client in (self._dict, self._edge, self._google):
            try:
                client.close()
            except Exception:
                pass
