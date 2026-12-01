//! Smart noise filtering, language direction detection, and word vs. sentence classification.

use regex::Regex;
use std::sync::OnceLock;

fn cjk_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"[\u{4e00}-\u{9fff}]").unwrap())
}

fn pure_zh_word_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[\u{4e00}-\u{9fff}]{1,4}$").unwrap())
}

fn pure_en_word_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[A-Za-z][A-Za-z'-]{1,31}$").unwrap())
}

fn latin_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"[A-Za-z]").unwrap())
}

fn url_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)^(?:https?://|ftp://|www\.|localhost:\d+|[\w.-]+\.(?:com|cn|org|net|io|dev|ai|gov|edu)(?:/\S*)?)$")
            .unwrap()
    })
}

fn email_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[\w.+-]+@[\w-]+\.[\w.-]+$").unwrap())
}

fn win_path_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[a-zA-Z]:[\\/]").unwrap())
}

fn unix_path_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^/(?:usr|etc|var|home|opt|tmp|mnt|Users|bin|dev|proc)/").unwrap())
}

fn pure_num_sym_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"^[\d\s.,:;!?@#$%^&*()_+\-=\[\]{}|\\/<>~`'"vV]+$"#).unwrap())
}

fn code_prefix_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)^\s*(?:def |class |import |from \S+ import |async def |const |let |var |function |return |fn |pub fn |struct |impl |use |public |private |protected |static |void |int |float |double |enum |template\s*<|#include\b|SELECT |INSERT |UPDATE |DELETE |CREATE |ALTER |DROP |git |pip |npm |yarn |pnpm |cargo |python |cd |ls |dir |kubectl )",
        )
        .unwrap()
    })
}

fn code_token_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?:=>|->|::|!=|==|<=|>=|\+=|-=|&&|\|\||/\*|\*/|//)").unwrap())
}

fn ident_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[A-Za-z_][A-Za-z0-9_]*$").unwrap())
}

fn camel_or_snake_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?:[a-z][A-Z]|_[a-zA-Z0-9])").unwrap())
}

/// Uncommitted Chinese IME pinyin composition strings like "ce'sh", "ni'hao", "da'jia'hao".
fn ime_pinyin_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[a-z]{1,6}(?:'[a-z]{1,6})+$").unwrap())
}

pub fn has_chinese(text: &str) -> bool {
    cjk_re().is_match(text)
}

pub fn is_single_english_word(text: &str) -> bool {
    pure_en_word_re().is_match(text.trim())
}

pub fn is_single_word_query(text: &str) -> bool {
    let s = text.trim();
    if s.is_empty() || s.contains([' ', '\t', '\n', '\r']) {
        return false;
    }
    pure_en_word_re().is_match(s) || pure_zh_word_re().is_match(s)
}

pub fn should_skip_translation(text: &str, smart_filter: bool) -> bool {
    let s = text.trim();
    if s.is_empty() {
        return true;
    }
    if pure_num_sym_re().is_match(s) {
        return true;
    }
    let contains_zh = has_chinese(s);
    if !contains_zh && s.chars().count() < 2 {
        return true;
    }
    if !smart_filter {
        return false;
    }

    if url_re().is_match(s) || email_re().is_match(s) {
        return true;
    }
    if win_path_re().is_match(s) || unix_path_re().is_match(s) {
        return true;
    }
    if !s.contains(' ') && (s.matches('/').count() >= 2 || s.matches('\\').count() >= 2) {
        return true;
    }
    if contains_zh {
        return false;
    }

    // Skip uncommitted Chinese IME pinyin composition (e.g. "ce'sh", "ni'hao")
    if ime_pinyin_re().is_match(s) {
        return true;
    }

    if code_prefix_re().is_match(s) || code_token_re().is_match(s) {
        return true;
    }
    if ident_re().is_match(s) && camel_or_snake_re().is_match(s) {
        return true;
    }

    let char_len = s.chars().count();
    let code_chars = s
        .chars()
        .filter(|ch| "{}[]();=<>_\\/*|`~$^".contains(*ch))
        .count();
    if char_len >= 4 && (code_chars as f64 / char_len as f64) >= 0.22 {
        return true;
    }

    false
}

pub fn detect_target_language(text: &str, direction: &str) -> Option<&'static str> {
    let contains_zh = has_chinese(text);
    let contains_latin = latin_re().is_match(text);

    match direction {
        "zh2en" => contains_zh.then_some("en"),
        "en2zh" => (!contains_zh && contains_latin).then_some("zh-Hans"),
        _ => {
            if contains_zh {
                Some("en")
            } else if contains_latin {
                Some("zh-Hans")
            } else {
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_skip_noise() {
        for sample in [
            "",
            "   ",
            "123456",
            "2026-12-01",
            "v1.2.3",
            "a",
            "https://github.com/openai/openai-python",
            "www.google.com",
            "user@example.com",
            r"D:\MySofeware\Type2translate\main.py",
            "/usr/local/bin/python",
            "def get_user_info(uid):",
            "const result = items.map(x => x.id);",
            "fn main() {",
            "getUserProfile",
            "user_auth_token",
            "a == b && c != d",
            "git commit -m 'fix'",
        ] {
            assert!(
                should_skip_translation(sample, true),
                "expected skip for {sample:?}"
            );
        }
    }

    #[test]
    fn test_keep_natural_language() {
        for sample in [
            "你好，请问今天有空吗？",
            "帮我把这段代码重构一下",
            "Hello, how are you doing today?",
            "Please review this pull request.",
            "今天天气不错",
        ] {
            assert!(
                !should_skip_translation(sample, true),
                "expected keep for {sample:?}"
            );
        }
    }

    #[test]
    fn test_word_vs_sentence_and_direction() {
        for w in ["apple", "serendipity", "well-known", "don't", "测试", "苹果", "机器学习"] {
            assert!(is_single_word_query(w), "expected word: {w}");
        }
        for s in ["Hello world", "今天天气不错，我们走吧", "这是一个长句子测试"] {
            assert!(!is_single_word_query(s), "expected sentence: {s}");
        }
        assert_eq!(detect_target_language("你好世界", "auto"), Some("en"));
        assert_eq!(detect_target_language("Hello world", "auto"), Some("zh-Hans"));
        assert_eq!(detect_target_language("Hello world", "zh2en"), None);
        assert_eq!(detect_target_language("你好世界", "en2zh"), None);
    }
}
