//! Keyless dictionary (Youdao), free translators (Bing/Google), OpenAI-compatible API,
//! and Tokio-based async anti-race scheduler with LRU caching.

use crate::config::AppConfig;
use crate::filter::{
    detect_target_language, is_single_english_word, is_single_word_query, should_skip_translation,
};
use lru::LruCache;
use regex::Regex;
use reqwest::Client;
use serde_json::{json, Value};
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

const UA_EDGE: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36 Edg/131.0.0.0";

#[derive(Debug, Clone)]
pub struct TranslationResult {
    pub replace_text: String,
    pub display_text: String,
    pub is_dict: bool,
    pub phonetic: String,
    pub definitions: Vec<String>,
}

fn pos_prefix_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)^(?:[a-z]+\.\s*)+").unwrap())
}

fn split_gloss_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"[；;，,（(]").unwrap())
}

fn bing_ig_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"IG:"([A-Za-z0-9]+)""#).unwrap())
}

fn bing_iid_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"data-iid="([^"]+)""#).unwrap())
}

fn bing_token_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"params_AbusePreventionHelper\s*=\s*\[(\d+),"([^"]+)""#).unwrap())
}

// ============================================================================
// 1. Youdao Dictionary (Keyless, single-word lookup with US/UK phonetics)
// ============================================================================
pub struct YoudaoDictLookup {
    client: Client,
}

impl YoudaoDictLookup {
    const URL: &'static str = "https://dict.youdao.com/jsonapi";

    pub fn new() -> Self {
        let client = Client::builder()
            .timeout(Duration::from_secs(6))
            .user_agent(UA_EDGE)
            .build()
            .expect("reqwest client");
        Self { client }
    }

    fn clean_en2zh_primary(first_def: &str) -> String {
        let cleaned = pos_prefix_re().replace(first_def, "").trim().to_string();
        let primary = split_gloss_re()
            .split(&cleaned)
            .next()
            .unwrap_or(&cleaned)
            .trim();
        if primary.is_empty() {
            cleaned
        } else {
            primary.to_string()
        }
    }

    fn first_word_obj<'a>(section: Option<&'a Value>) -> Option<&'a Value> {
        let word = section?.get("word")?;
        if let Some(arr) = word.as_array() {
            arr.first()
        } else if word.is_object() {
            Some(word)
        } else {
            None
        }
    }

    fn extract_phonetic(data: &Value, word_obj: Option<&Value>) -> String {
        let mut candidates = Vec::new();
        if let Some(w) = word_obj {
            candidates.push(w);
        }
        if let Some(sw) = Self::first_word_obj(data.get("simple")) {
            candidates.push(sw);
        }

        let mut us = String::new();
        let mut uk = String::new();
        let mut fallback = String::new();

        for obj in candidates {
            if us.is_empty() {
                if let Some(s) = obj.get("usphone").and_then(Value::as_str) {
                    us = s.trim().to_string();
                }
            }
            if uk.is_empty() {
                if let Some(s) = obj.get("ukphone").and_then(Value::as_str) {
                    uk = s.trim().to_string();
                }
            }
            if fallback.is_empty() {
                if let Some(s) = obj.get("phone").and_then(Value::as_str) {
                    fallback = s.trim().to_string();
                }
            }
        }

        let mut parts = Vec::new();
        if !us.is_empty() {
            parts.push(format!("美 /{us}/"));
        }
        if !uk.is_empty() && uk != us {
            parts.push(format!("英 /{uk}/"));
        }
        if !parts.is_empty() {
            parts.join("  ")
        } else if !fallback.is_empty() {
            format!("/{fallback}/")
        } else {
            String::new()
        }
    }

    fn extract_ce_entry(tr_item: &Value) -> (String, String) {
        let Some(items) = tr_item
            .get("tr")
            .and_then(|v| v.get(0))
            .and_then(|v| v.get("l"))
            .and_then(|v| v.get("i"))
            .and_then(Value::as_array)
        else {
            return (String::new(), String::new());
        };

        let mut parts = Vec::new();
        let mut primary = String::new();
        for elem in items {
            if let Some(s) = elem.as_str() {
                parts.push(s.to_string());
            } else if let Some(s) = elem.get("#text").and_then(Value::as_str) {
                let t = s.trim();
                if !t.is_empty() {
                    parts.push(t.to_string());
                    if primary.is_empty() {
                        primary = t.to_string();
                    }
                }
            }
        }
        (parts.concat().trim().to_string(), primary)
    }

    async fn fetch_english_phonetic(&self, english_word: &str) -> String {
        let word = english_word.trim();
        if !is_single_english_word(word) {
            return String::new();
        }
        let Ok(resp) = self
            .client
            .get(Self::URL)
            .query(&[("q", word), ("doctype", "json"), ("le", "en")])
            .send()
            .await
        else {
            return String::new();
        };
        let Ok(data) = resp.json::<Value>().await else {
            return String::new();
        };
        let w0 = Self::first_word_obj(data.get("ec"));
        Self::extract_phonetic(&data, w0)
    }

    pub async fn lookup(&self, word: &str, target: &str) -> Result<Option<TranslationResult>, String> {
        let resp = self
            .client
            .get(Self::URL)
            .query(&[("q", word), ("doctype", "json"), ("le", "en")])
            .send()
            .await
            .map_err(|e| e.to_string())?
            .error_for_status()
            .map_err(|e| e.to_string())?;
        let data: Value = resp.json().await.map_err(|e| e.to_string())?;

        // English -> Chinese ('ec')
        if target != "en" {
            if let Some(w0) = Self::first_word_obj(data.get("ec")) {
                let phonetic = Self::extract_phonetic(&data, Some(w0));
                let mut defs = Vec::new();
                if let Some(trs) = w0.get("trs").and_then(Value::as_array) {
                    for tr_item in trs.iter().take(4) {
                        if let Some(line) = tr_item
                            .get("tr")
                            .and_then(|v| v.get(0))
                            .and_then(|v| v.get("l"))
                            .and_then(|v| v.get("i"))
                            .and_then(|v| v.get(0))
                            .and_then(Value::as_str)
                        {
                            let trimmed = line.trim();
                            if !trimmed.is_empty() {
                                defs.push(trimmed.to_string());
                            }
                        }
                    }
                }
                if !defs.is_empty() {
                    let primary = Self::clean_en2zh_primary(&defs[0]);
                    return Ok(Some(TranslationResult {
                        replace_text: primary,
                        display_text: defs[0].clone(),
                        is_dict: true,
                        phonetic,
                        definitions: defs,
                    }));
                }
            }
        }

        // Chinese -> English ('ce')
        if target == "en" {
            if let Some(w0) = Self::first_word_obj(data.get("ce")) {
                let mut defs = Vec::new();
                let mut primary = String::new();
                if let Some(trs) = w0.get("trs").and_then(Value::as_array) {
                    for tr_item in trs.iter().take(4) {
                        let (disp, eng) = Self::extract_ce_entry(tr_item);
                        if !disp.is_empty() {
                            defs.push(disp);
                        }
                        if primary.is_empty() && !eng.is_empty() {
                            primary = eng;
                        }
                    }
                }
                if !defs.is_empty() && !primary.is_empty() {
                    let eng_phonetic = self.fetch_english_phonetic(&primary).await;
                    return Ok(Some(TranslationResult {
                        replace_text: primary.clone(),
                        display_text: primary,
                        is_dict: true,
                        phonetic: eng_phonetic,
                        definitions: defs,
                    }));
                }
            }
        }

        Ok(None)
    }
}

// ============================================================================
// 2. Bing / Edge Free Translator (cn.bing.com/translator -> /ttranslatev3)
// ============================================================================
#[derive(Clone)]
struct BingSession {
    base_url: String,
    referer: String,
    ig: String,
    iid: String,
    key: String,
    token: String,
    counter: u32,
    fetched_at: Instant,
}

pub struct BingFreeTranslator {
    client: Client,
    session: Mutex<Option<BingSession>>,
}

impl BingFreeTranslator {
    const ENTRY_URL: &'static str = "https://cn.bing.com/translator";
    const SESSION_TTL: Duration = Duration::from_secs(900);

    pub fn new() -> Self {
        let client = Client::builder()
            .timeout(Duration::from_secs(7))
            .cookie_store(true)
            .user_agent(UA_EDGE)
            .build()
            .expect("reqwest client");
        Self {
            client,
            session: Mutex::new(None),
        }
    }

    async fn ensure_session(&self, force_refresh: bool) -> Result<(BingSession, String), String> {
        if !force_refresh {
            let mut guard = self.session.lock().unwrap();
            if let Some(sess) = guard.as_mut() {
                if sess.fetched_at.elapsed() < Self::SESSION_TTL {
                    sess.counter += 1;
                    let iid_full = format!("{}.{}", sess.iid, sess.counter);
                    return Ok((sess.clone(), iid_full));
                }
            }
        }

        let resp = self
            .client
            .get(Self::ENTRY_URL)
            .send()
            .await
            .map_err(|e| e.to_string())?
            .error_for_status()
            .map_err(|e| e.to_string())?;

        let final_url = resp.url().to_string();
        let html = resp.text().await.map_err(|e| e.to_string())?;

        let ig = bing_ig_re()
            .captures(&html)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str().to_string())
            .ok_or_else(|| "Bing 会话初始化失败 (IG)".to_string())?;
        let tok_cap = bing_token_re()
            .captures(&html)
            .ok_or_else(|| "Bing 会话初始化失败 (Token)".to_string())?;
        let key = tok_cap.get(1).unwrap().as_str().to_string();
        let token = tok_cap.get(2).unwrap().as_str().to_string();
        let iid = bing_iid_re()
            .captures(&html)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str().to_string())
            .unwrap_or_else(|| "translator.5028".to_string());
        let base_url = final_url
            .split("/translator")
            .next()
            .unwrap_or("https://www.bing.com")
            .to_string();

        let sess = BingSession {
            base_url,
            referer: final_url,
            ig,
            iid: iid.clone(),
            key,
            token,
            counter: 1,
            fetched_at: Instant::now(),
        };
        *self.session.lock().unwrap() = Some(sess.clone());
        Ok((sess, format!("{iid}.1")))
    }

    pub async fn translate(&self, text: &str, target: &str) -> Result<String, String> {
        let bing_target = if target == "en" { "en" } else { "zh-Hans" };

        for attempt in 0..2 {
            let (sess, iid_full) = self.ensure_session(attempt == 1).await?;
            let url = format!("{}/ttranslatev3", sess.base_url);
            let resp = self
                .client
                .post(&url)
                .query(&[
                    ("isVertical", "1"),
                    ("IG", sess.ig.as_str()),
                    ("IID", iid_full.as_str()),
                ])
                .header("Origin", &sess.base_url)
                .header("Referer", &sess.referer)
                .form(&[
                    ("fromLang", "auto-detect"),
                    ("text", text),
                    ("to", bing_target),
                    ("token", sess.token.as_str()),
                    ("key", sess.key.as_str()),
                    ("tryFetchingGenderDebiasedTranslations", "true"),
                ])
                .send()
                .await
                .map_err(|e| e.to_string())?;

            if (resp.status().as_u16() == 401 || resp.status().as_u16() == 403) && attempt == 0 {
                continue;
            }
            let resp = resp.error_for_status().map_err(|e| e.to_string())?;
            let data: Value = resp.json().await.map_err(|e| e.to_string())?;
            if let Some(translated) = data
                .get(0)
                .and_then(|v| v.get("translations"))
                .and_then(|v| v.get(0))
                .and_then(|v| v.get("text"))
                .and_then(Value::as_str)
            {
                return Ok(translated.trim().to_string());
            }
            if attempt == 0 {
                continue;
            }
            return Err(format!("Bing 返回异常: {}", data));
        }

        Err("Bing 翻译失败".to_string())
    }
}

// ============================================================================
// 3. Google Free Translator (3-tier endpoint fallback to avoid 429)
// ============================================================================
pub struct GoogleFreeTranslator {
    client: Client,
}

impl GoogleFreeTranslator {
    const CLIENTS5_URL: &'static str = "https://clients5.google.com/translate_a/t";
    const SINGLE_URL: &'static str = "https://translate.googleapis.com/translate_a/single";

    pub fn new() -> Self {
        let client = Client::builder()
            .timeout(Duration::from_secs(7))
            .user_agent(UA_EDGE)
            .build()
            .expect("reqwest client");
        Self { client }
    }

    async fn translate_clients5(&self, text: &str, google_target: &str) -> Result<String, String> {
        let resp = self
            .client
            .get(Self::CLIENTS5_URL)
            .query(&[
                ("client", "dict-chrome-ex"),
                ("sl", "auto"),
                ("tl", google_target),
                ("q", text),
            ])
            .send()
            .await
            .map_err(|e| e.to_string())?
            .error_for_status()
            .map_err(|e| e.to_string())?;

        let data: Value = resp.json().await.map_err(|e| e.to_string())?;
        if let Some(arr) = data.as_array() {
            if let Some(first) = arr.first() {
                if let Some(s) = first.get(0).and_then(Value::as_str) {
                    return Ok(s.trim().to_string());
                }
                if let Some(s) = first.as_str() {
                    return Ok(s.trim().to_string());
                }
            }
        }
        Err("Google clients5 解析失败".into())
    }

    async fn translate_single(
        &self,
        text: &str,
        google_target: &str,
        client_name: &str,
    ) -> Result<String, String> {
        let resp = self
            .client
            .get(Self::SINGLE_URL)
            .query(&[
                ("client", client_name),
                ("sl", "auto"),
                ("tl", google_target),
                ("dt", "t"),
                ("q", text),
            ])
            .send()
            .await
            .map_err(|e| e.to_string())?
            .error_for_status()
            .map_err(|e| e.to_string())?;

        let data: Value = resp.json().await.map_err(|e| e.to_string())?;
        let mut out = String::new();
        if let Some(segs) = data.get(0).and_then(Value::as_array) {
            for seg in segs {
                if let Some(piece) = seg.get(0).and_then(Value::as_str) {
                    out.push_str(piece);
                }
            }
        }
        let trimmed = out.trim().to_string();
        if trimmed.is_empty() {
            Err("Google 返回空译文".into())
        } else {
            Ok(trimmed)
        }
    }

    pub async fn translate(&self, text: &str, target: &str) -> Result<String, String> {
        let google_target = if target == "en" { "en" } else { "zh-CN" };

        let mut last_err = String::new();
        match self.translate_clients5(text, google_target).await {
            Ok(res) if !res.is_empty() => return Ok(res),
            Ok(_) => {}
            Err(e) => last_err = e,
        }
        for client_name in ["dict-chrome-ex", "at"] {
            match self.translate_single(text, google_target, client_name).await {
                Ok(res) if !res.is_empty() => return Ok(res),
                Ok(_) => {}
                Err(e) => last_err = e,
            }
        }
        Err(format!("Google 翻译失败: {last_err}"))
    }
}

// ============================================================================
// 4. OpenAI-Compatible API Translator (DeepSeek / Qwen / OpenAI / Ollama)
// ============================================================================
pub struct OpenAITranslator {
    client: Client,
}

impl OpenAITranslator {
    pub fn new() -> Self {
        let client = Client::builder()
            .timeout(Duration::from_secs(12))
            .build()
            .expect("reqwest client");
        Self { client }
    }

    pub async fn translate(&self, cfg: &AppConfig, text: &str, target: &str) -> Result<String, String> {
        let base = cfg.base_url.trim().trim_end_matches('/');
        let key = cfg.api_key.trim();
        let is_local = base.to_lowercase().contains("localhost") || base.contains("127.0.0.1");

        if key.is_empty() && !is_local {
            return Err("请先在设置中填写 API Key".into());
        }
        let url = if base.is_empty() {
            "https://api.openai.com/v1/chat/completions".to_string()
        } else if base.ends_with("/chat/completions") {
            base.to_string()
        } else {
            format!("{base}/chat/completions")
        };

        let lang_hint = if target == "en" { "英文" } else { "中文" };
        let sys_prompt = if cfg.system_prompt.trim().is_empty() {
            format!("请将以下文本准确、地道地翻译为{lang_hint}，只输出译文：")
        } else {
            format!("{}\n目标语言：{lang_hint}。", cfg.system_prompt.trim())
        };

        let model = if cfg.model.trim().is_empty() {
            "deepseek-chat"
        } else {
            cfg.model.trim()
        };

        let body = json!({
            "model": model,
            "messages": [
                {"role": "system", "content": sys_prompt},
                {"role": "user", "content": text}
            ],
            "temperature": 0.3,
            "max_tokens": 500
        });

        let auth = if key.is_empty() { "ollama" } else { key };
        let resp = self
            .client
            .post(&url)
            .bearer_auth(auth)
            .json(&body)
            .send()
            .await
            .map_err(|e| e.to_string())?
            .error_for_status()
            .map_err(|e| e.to_string())?;

        let data: Value = resp.json().await.map_err(|e| e.to_string())?;
        let content = data
            .get("choices")
            .and_then(|v| v.get(0))
            .and_then(|v| v.get("message"))
            .and_then(|v| v.get("content"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();

        if content.is_empty() {
            Err("大模型返回空内容".into())
        } else {
            Ok(content)
        }
    }
}

// ============================================================================
// 5. Async Scheduler with RequestID Race Protection & LRU Cache
// ============================================================================
type CacheKey = (String, String, bool, String);

pub struct TranslationScheduler {
    request_id: AtomicU64,
    cache: Mutex<LruCache<CacheKey, TranslationResult>>,
    youdao: YoudaoDictLookup,
    bing: BingFreeTranslator,
    google: GoogleFreeTranslator,
    openai: OpenAITranslator,
}

impl TranslationScheduler {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            request_id: AtomicU64::new(0),
            cache: Mutex::new(LruCache::new(NonZeroUsize::new(256).unwrap())),
            youdao: YoudaoDictLookup::new(),
            bing: BingFreeTranslator::new(),
            google: GoogleFreeTranslator::new(),
            openai: OpenAITranslator::new(),
        })
    }

    pub fn cancel_pending(&self) -> u64 {
        self.request_id.fetch_add(1, Ordering::SeqCst) + 1
    }

    pub fn next_request_id(&self) -> u64 {
        self.request_id.fetch_add(1, Ordering::SeqCst) + 1
    }

    pub fn is_latest(&self, req_id: u64) -> bool {
        self.request_id.load(Ordering::SeqCst) == req_id
    }

    fn engine_signature(cfg: &AppConfig) -> String {
        if cfg.engine_mode == "api" {
            format!("api:{}:{}", cfg.base_url, cfg.model)
        } else {
            format!("free:{}", cfg.free_provider)
        }
    }

    pub async fn translate(
        &self,
        cfg: &AppConfig,
        text: &str,
    ) -> Result<Option<TranslationResult>, String> {
        if should_skip_translation(text, cfg.smart_filter) {
            return Ok(None);
        }
        let Some(target) = detect_target_language(text, &cfg.direction) else {
            return Ok(None);
        };

        let use_dict = cfg.dict_for_single_word && is_single_word_query(text);
        let cache_key: CacheKey = (
            Self::engine_signature(cfg),
            target.to_string(),
            use_dict,
            text.to_string(),
        );

        if let Some(hit) = self.cache.lock().unwrap().get(&cache_key).cloned() {
            return Ok(Some(hit));
        }

        let mut result: Option<TranslationResult> = None;
        if use_dict {
            if let Ok(Some(dict_res)) = self.youdao.lookup(text.trim(), target).await {
                result = Some(dict_res);
            }
        }

        let final_res = match result {
            Some(r) => r,
            None => {
                let translated = if cfg.engine_mode == "api" {
                    self.openai.translate(cfg, text, target).await?
                } else if cfg.free_provider == "google" {
                    self.google.translate(text, target).await?
                } else {
                    self.bing.translate(text, target).await?
                };
                TranslationResult {
                    replace_text: translated.clone(),
                    display_text: translated,
                    is_dict: false,
                    phonetic: String::new(),
                    definitions: Vec::new(),
                }
            }
        };

        self.cache
            .lock()
            .unwrap()
            .put(cache_key, final_res.clone());
        Ok(Some(final_res))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_live_youdao_en_and_zh_with_phonetics() {
        let yd = YoudaoDictLookup::new();
        let en = yd.lookup("serendipity", "zh-Hans").await.unwrap().unwrap();
        assert!(en.is_dict);
        assert!(!en.phonetic.is_empty());
        assert!(!en.definitions.is_empty());
        assert!(!en.replace_text.contains("n."));

        let zh = yd.lookup("苹果", "en").await.unwrap().unwrap();
        assert!(zh.is_dict);
        assert_eq!(zh.replace_text.to_lowercase(), "apple");
        assert!(!zh.phonetic.is_empty());
    }

    #[tokio::test]
    async fn test_live_bing_free_zh_and_en() {
        let bing = BingFreeTranslator::new();
        let en = bing.translate("你好，世界", "en").await.unwrap();
        let zh = bing
            .translate("Good morning, how are you?", "zh-Hans")
            .await
            .unwrap();
        assert!(en.to_lowercase().contains("hello") || en.to_lowercase().contains("world"));
        assert!(crate::filter::has_chinese(&zh));
    }

    #[tokio::test]
    async fn test_live_google_free_zh_and_en() {
        let google = GoogleFreeTranslator::new();
        let en = google.translate("你好，世界", "en").await.unwrap();
        let zh = google
            .translate("Good morning, how are you?", "zh-Hans")
            .await
            .unwrap();
        assert!(en.to_lowercase().contains("hello") || en.to_lowercase().contains("world"));
        assert!(crate::filter::has_chinese(&zh));
    }
}
