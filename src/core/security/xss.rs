// ============================================================
// XSS Protection - الحماية من XSS
// ============================================================
// Sanitizes user input to prevent Cross-Site Scripting attacks.
// Escapes HTML entities and removes dangerous content.
//
// all regex patterns are compiled once via `once_cell::sync::Lazy`
// instead of being recompiled on every `sanitize()` call. This is a
// significant performance win for request-heavy workloads.
//
// يعقم المدخلات لمنع هجمات XSS.
// ============================================================

use once_cell::sync::Lazy;
use regex::Regex;

/// Pre-compiled regex patterns for XSS sanitization.
///
/// `once_cell::sync::Lazy` compiles each regex exactly once on first
/// access and stores it in a `static`. Subsequent calls reuse the
/// compiled regex without any allocation or parsing overhead.
static SCRIPT_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?is)<script[^>]*>.*?</script>").unwrap());
static SCRIPT_TAG_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)<script[^>]*>").unwrap());
static EVENT_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"(?i)\s+on\w+\s*=\s*["'][^"']*["']"#).unwrap());
static UNQUOTED_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)\s+on\w+\s*=\s*[^\s>]+").unwrap());
static JS_URL_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)javascript:").unwrap());
static DATA_URL_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"(?i)data:text/html"#).unwrap());
static VBSCRIPT_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)vbscript:").unwrap());

/// XSS sanitizer
/// معقم XSS
pub struct Xss {
    // Configurable allowed tags for rich text
    allowed_tags: Vec<&'static str>,
    strip_scripts: bool,
    strip_event_handlers: bool,
}

impl Default for Xss {
    fn default() -> Self {
        Self::new()
    }
}

impl Xss {
    pub fn new() -> Self {
        Self {
            allowed_tags: vec![],
            strip_scripts: true,
            strip_event_handlers: true,
        }
    }

    /// Allow specific tags (for rich text editors)
    /// السماح بـ tags محددة
    pub fn allow_tags(mut self, tags: Vec<&'static str>) -> Self {
        self.allowed_tags = tags;
        self
    }

    /// Escape HTML entities in a string
    /// تحويل HTML entities في النص
    pub fn escape(input: &str) -> String {
        let mut output = String::with_capacity(input.len());
        for c in input.chars() {
            match c {
                '&' => output.push_str("&amp;"),
                '<' => output.push_str("&lt;"),
                '>' => output.push_str("&gt;"),
                '"' => output.push_str("&quot;"),
                '\'' => output.push_str("&#x27;"),
                '/' => output.push_str("&#x2F;"),
                _ => output.push(c),
            }
        }
        output
    }

    /// Unescape HTML entities
    /// عكس تحويل HTML entities
    pub fn unescape(input: &str) -> String {
        input
            .replace("&amp;", "&")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&#x27;", "'")
            .replace("&#x2F;", "/")
    }

    /// Sanitize input by removing dangerous content.
    ///
    /// uses pre-compiled `Lazy<Regex>` statics instead of
    /// `Regex::new(...).unwrap()` on every call. This eliminates
    /// 7 regex compilations per invocation — a major perf win for
    /// high-traffic endpoints that sanitize user input.
    pub fn sanitize(&self, input: &str) -> String {
        let mut result = input.to_string();

        if self.strip_scripts {
            // Remove <script> tags and their content
            result = SCRIPT_RE.replace_all(&result, "").to_string();

            // Remove standalone <script> tags
            result = SCRIPT_TAG_RE.replace_all(&result, "").to_string();
        }

        if self.strip_event_handlers {
            // Remove on* event handlers (onclick, onload, etc.)
            result = EVENT_RE.replace_all(&result, "").to_string();

            // Remove unquoted event handlers
            result = UNQUOTED_RE.replace_all(&result, "").to_string();
        }

        // Remove javascript: URLs
        result = JS_URL_RE.replace_all(&result, "").to_string();

        // Remove data: URLs that could be malicious
        result = DATA_URL_RE.replace_all(&result, "").to_string();

        // Remove vbscript: URLs
        result = VBSCRIPT_RE.replace_all(&result, "").to_string();

        result
    }

    /// Sanitize and escape - the safest option
    /// تعقيم وتحويل - الخيار الأكثر أماناً
    pub fn clean(&self, input: &str) -> String {
        Self::escape(&self.sanitize(input))
    }

    /// Validate that input doesn't contain XSS patterns
    /// التحقق من أن المدخلات لا تحتوي على أنماط XSS
    pub fn is_safe(input: &str) -> bool {
        let dangerous_patterns = [
            "<script", "</script", "javascript:", "onerror=", "onload=",
            "onclick=", "onmouseover=", "<iframe", "<object", "<embed",
            "vbscript:", "data:text/html",
        ];

        let lower = input.to_lowercase();
        !dangerous_patterns.iter().any(|p| lower.contains(p))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_escape() {
        assert_eq!(
            Xss::escape("<script>alert('xss')</script>"),
            "&lt;script&gt;alert(&#x27;xss&#x27;)&lt;&#x2F;script&gt;"
        );
    }

    #[test]
    fn test_sanitize() {
        let xss = Xss::new();
        let input = "<script>alert('xss')</script><p>hello</p>";
        let result = xss.sanitize(input);
        assert!(!result.contains("<script>"));
        assert!(result.contains("<p>hello</p>"));
    }

    #[test]
    fn test_is_safe() {
        assert!(Xss::is_safe("hello world"));
        assert!(!Xss::is_safe("<script>alert(1)</script>"));
        assert!(!Xss::is_safe("javascript:alert(1)"));
    }

    // verify the Lazy regexes work correctly across multiple calls.
    #[test]
    fn test_sanitize_multiple_calls() {
        let xss = Xss::new();
        for _ in 0..10 {
            let result = xss.sanitize("<script>alert(1)</script>safe");
            assert!(!result.contains("<script>"));
            assert!(result.contains("safe"));
        }
    }

    #[test]
    fn test_sanitize_event_handlers() {
        let xss = Xss::new();
        let result = xss.sanitize(r#"<div onclick="alert(1)">text</div>"#);
        assert!(!result.contains("onclick"));
        assert!(result.contains("text"));
    }

    #[test]
    fn test_sanitize_javascript_urls() {
        let xss = Xss::new();
        let result = xss.sanitize(r#"<a href="javascript:alert(1)">link</a>"#);
        assert!(!result.contains("javascript:"));
    }

    #[test]
    fn test_clean_does_both() {
        let xss = Xss::new();
        let result = xss.clean("<script>alert(1)</script>");
        // clean = sanitize + escape, so < should be escaped
        assert!(!result.contains("<script"));
    }
}
