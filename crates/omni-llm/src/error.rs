//! Errors from LLM calls, with retry classification.
//!
//! Principle: the upstream error is shown to the user *verbatim*. `details`
//! always carries the full error JSON (or raw text) exactly as received.

use std::borrow::Cow;
use std::fmt;
use std::sync::LazyLock;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    /// Non-2xx HTTP response before streaming started.
    Http,
    /// Error reported inside a 200 response / stream.
    InBand,
    /// Connection failed, reset, or the stream ended without a terminal event.
    Network,
    /// No data within the idle timeout.
    Timeout,
    /// The response could not be parsed.
    Decode,
    /// The request could not be built (bad options, unsupported input...).
    Request,
    /// Cancelled by the user or shutdown.
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type", content = "secs")]
pub enum Retry {
    /// Retrying cannot help (bad request, auth, policy, ...).
    Never,
    /// Transient: retry with the normal backoff.
    Backoff,
    /// Retry after at least this many seconds (e.g. `Retry-After`).
    After(u64),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LlmError {
    pub kind: ErrorKind,
    pub retry: Retry,
    /// HTTP status (or in-band numeric code), if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    /// Canonical error type when the provider supplies one (e.g. OpenRouter `error_type`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_type: Option<String>,
    /// Short human-readable summary.
    pub message: String,
    /// Verbatim error payload (JSON) or raw body text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
    /// Whether some output had already been received when the error happened.
    #[serde(default)]
    pub partial_output: bool,
}

impl LlmError {
    pub fn new(kind: ErrorKind, retry: Retry, message: impl Into<String>) -> Self {
        Self {
            kind,
            retry,
            status: None,
            error_type: None,
            message: message.into(),
            details: None,
            partial_output: false,
        }
    }

    pub fn request(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Request, Retry::Never, message)
    }

    pub fn network(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Network, Retry::Backoff, message)
    }

    pub fn cancelled() -> Self {
        Self::new(ErrorKind::Cancelled, Retry::Never, "cancelled")
    }

    pub fn with_details(mut self, d: Value) -> Self {
        self.details = Some(d);
        self
    }

    /// The request did not fit the context window (prompt + max_tokens).
    pub fn is_context_overflow(&self) -> bool {
        if matches!(
            self.error_type.as_deref(),
            Some("context_length_exceeded" | "max_tokens_exceeded" | "token_limit_exceeded")
        ) {
            return true;
        }
        let m = self.message.to_ascii_lowercase();
        [
            "maximum context length",
            "context window",
            "context length",
            "too many tokens",
            "prompt is too long",
            "max_tokens",
        ]
        .iter()
        .any(|k| m.contains(k))
            && matches!(self.kind, ErrorKind::Http | ErrorKind::InBand)
    }

    pub fn is_retryable(&self) -> bool {
        !matches!(self.retry, Retry::Never)
    }

    pub fn retry_delay(&self, base: Duration) -> Option<Duration> {
        match self.retry {
            Retry::Never => None,
            Retry::Backoff => Some(base),
            Retry::After(s) => Some(base.max(Duration::from_secs(s))),
        }
    }
}

/// How users read an error: the bot's own checks are just their message; the
/// rest say where it happened (`HTTP 429 [rate_limit]: …`, `provider error
/// [content_filter]: …`, `network error: …`).
impl fmt::Display for LlmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let what = match self.kind {
            ErrorKind::Request => return f.write_str(&self.message),
            ErrorKind::Cancelled => return f.write_str(&self.message),
            ErrorKind::Http => "HTTP",
            ErrorKind::InBand => "provider error",
            ErrorKind::Network => "network error",
            ErrorKind::Timeout => "timeout",
            ErrorKind::Decode => "unreadable response",
        };
        f.write_str(what)?;
        if let Some(s) = self.status {
            write!(f, " {s}")?;
        }
        if let Some(t) = &self.error_type {
            write!(f, " [{t}]")?;
        }
        write!(f, ": {}", self.message)
    }
}

impl std::error::Error for LlmError {}

/// The retry for an error no status or known type classifies, from its own
/// words (a code, a type or the message): rate limits wait, overload, server
/// trouble and timeouts can pass; anything else is not retried (owner,
/// 2026-11-22: only what can pass by itself is retried automatically, never a
/// refusal, an unknown model or a bad request). `None`: the text says neither.
pub fn transient(text: &str) -> Option<Retry> {
    let t = text.to_ascii_lowercase();
    let any = |ks: &[&str]| ks.iter().any(|k| t.contains(k));
    if any(&["rate_limit", "rate limit", "rate-limit", "ratelimit", "too many requests", "throttl"]) {
        Some(Retry::After(20))
    } else if any(&[
        "overload",
        "server_error",
        "server error",
        "internal_error",
        "internal error",
        "internalerror",
        "timeout",
        "timed out",
        "unavailable",
        "bad gateway",
        "temporarily",
        "try again later",
    ]) {
        Some(Retry::Backoff)
    } else {
        None
    }
}

/// Whether an error is about money (credits used up, arrears, a billing
/// problem): never retried automatically, since a top-up does not happen within
/// the retry window; the 🔁 Retry button is there for later (owner, 2026-11-22).
pub fn about_money(text: &str) -> bool {
    let t = text.to_lowercase();
    ["credit", "balance", "billing", "payment", "insufficient_quota", "arrear", "prepay", "余额", "欠费", "充值"]
        .iter()
        .any(|k| t.contains(k))
}

/// [`transient`] over several texts (code, type, message), else `Never`; also
/// `Never` when one of them names a zero limit ([`zero_limit`]).
pub fn transient_or_never(texts: &[Option<&str>]) -> Retry {
    if texts.iter().flatten().any(|t| zero_limit(t)) {
        return Retry::Never;
    }
    texts.iter().flatten().find_map(|t| transient(t)).unwrap_or(Retry::Never)
}

/// Whether an error's text names a limit of zero: `rate limit of 0 fast mode
/// input tokens per minute` (Anthropic), `limit: 0` (Google's quota errors),
/// `Limit 0, Used 0` (OpenAI's rate-limit errors). A zero limit is a quota the
/// account does not have at all, so waiting cannot help: such an error is not
/// retried automatically (owner, 2026-12-12), not even when the server says
/// `x-should-retry: true` (Anthropic does); the 🔁 Retry button stays.
pub fn zero_limit(text: &str) -> bool {
    let text = text.to_ascii_lowercase();
    let mut rest = text.as_str();
    while let Some(at) = rest.find("limit") {
        rest = &rest[at + "limit".len()..];
        // `limit of 0`, `limit is 0`, `limit: 0`, `limit = 0`, `limit 0`.
        let value = rest.trim_start_matches([' ', ':', '=']);
        let value = ["of ", "is "].iter().find_map(|w| value.strip_prefix(w)).unwrap_or(value).trim_start();
        if is_zero(value) {
            return true;
        }
    }
    false
}

/// Whether `s` starts with a number that is zero (`0`, `0.0`; not `0.5`, `10`).
/// A `,` or `.` belongs to the number only with a digit after it (`0, Used 0`).
fn is_zero(s: &str) -> bool {
    let b = s.as_bytes();
    let mut digits = 0;
    for (i, &c) in b.iter().enumerate() {
        if c.is_ascii_digit() {
            if c != b'0' {
                return false;
            }
            digits += 1;
        } else if !(matches!(c, b',' | b'.') && b.get(i + 1).is_some_and(u8::is_ascii_digit)) {
            break;
        }
    }
    digits > 0
}

/// The retry for a rate-limit error: after `retry-after` (at least 20 s
/// without it), unless its message names a zero limit ([`zero_limit`]), which
/// is never retried.
pub fn rate_limit_retry(message: &str, retry_after: Option<u64>) -> Retry {
    if zero_limit(message) { Retry::Never } else { Retry::After(retry_after.unwrap_or(20)) }
}

/// Retry classification for HTTP statuses (used when no canonical error type
/// is available), for an error without a text, such as a failed download;
/// errors with one use [`retry_for_status_and_text`].
pub fn retry_for_status(status: u16, retry_after: Option<u64>) -> Retry {
    match status {
        408 | 409 | 425 | 500 | 502 | 503 | 504 | 520..=529 => match retry_after {
            Some(s) => Retry::After(s),
            None => Retry::Backoff,
        },
        429 => Retry::After(retry_after.unwrap_or(20)),
        _ => Retry::Never,
    }
}

/// [`retry_for_status`] for an error with a text (its message, or the body):
/// a 429 whose text names a zero limit is never retried ([`rate_limit_retry`]).
pub fn retry_for_status_and_text(status: u16, retry_after: Option<u64>, text: &str) -> Retry {
    match status {
        429 => rate_limit_retry(text, retry_after),
        s => retry_for_status(s, retry_after),
    }
}

// ------------------------------------------------------------------ provider reasons
//
// The reason a provider gives (its category or code) belongs in the error's
// title (owner, 2026-11-22/23); its explanation texts stay in the fold, which
// shows the whole payload. No wording per reason: the codes go as they were
// sent, whatever they are.

/// Fields that carry a provider's reason as a code: types, categories,
/// codes, statuses and finish or block reasons.
const CODE_FIELDS: &[&str] = &[
    "type",
    "category",
    "code",
    "status",
    "reason",
    "reasons",
    "error_type",
    "provider_code",
    "provider_error_code",
    "limit_source",
    "blockReason",
    "block_reason",
    "finishReason",
    "finish_reason",
    "native_finish_reason",
    "respect_moderation",
];

/// Objects whose code fields count too: an error inside a stop, OpenRouter's
/// `metadata`, a refusal's `stop_details`.
const CODE_OBJECTS: &[&str] = &["error", "metadata", "stop_details"];

/// A value that reads as a code (one word, not a sentence): `cyber`,
/// `bio_policy`, `SAFETY`, `429`, `false`.
fn as_code(v: &Value) -> Option<String> {
    let token = |s: &str| (!s.is_empty() && s.len() <= 64 && !s.contains(char::is_whitespace)).then(|| s.to_string());
    match v {
        Value::String(s) => token(s.trim()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        Value::Array(a) if !a.is_empty() => {
            let codes: Option<Vec<String>> = a.iter().map(|x| x.as_str().and_then(token)).collect();
            codes.map(|c| c.join(", "))
        }
        _ => None,
    }
}

/// The reason codes of a provider's payload that `title` does not show yet,
/// as `name: value` in the payload's order, exactly as sent.
pub fn reason_codes(v: &Value, title: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = title.to_lowercase();
    collect_codes(v, &mut seen, &mut out, 0);
    out
}

fn collect_codes(v: &Value, seen: &mut String, out: &mut Vec<String>, depth: usize) {
    let Some(o) = v.as_object() else { return };
    for (k, val) in o {
        if CODE_OBJECTS.contains(&k.as_str()) && val.is_object() {
            if depth < 3 {
                collect_codes(val, seen, out, depth + 1);
            }
            continue;
        }
        if !CODE_FIELDS.contains(&k.as_str()) {
            continue;
        }
        let Some(code) = as_code(val) else { continue };
        if seen.contains(&code.to_lowercase()) {
            continue;
        }
        seen.push(' ');
        seen.push_str(&code.to_lowercase());
        out.push(format!("{k}: {code}"));
    }
}

/// Organization IDs in error texts: Anthropic's `(org: 6d98…, model: …)` and
/// OpenAI's `… in organization org-AbC123 on tokens per min …` or `Your
/// organization org-AbC123 must be verified …`. They are removed from what the
/// bot shows, stores and logs (owner, 2026-12-15), like the requester's
/// `user_id` and Ark's account number; only the raw log keeps them.
pub fn hide_org_ids(e: &mut LlmError) {
    if let Cow::Owned(m) = without_org_ids(&e.message) {
        e.message = m;
    }
    if let Some(d) = e.details.as_mut() {
        hide_org_ids_in(d);
    }
}

fn hide_org_ids_in(v: &mut Value) {
    match v {
        Value::String(s) => {
            if let Cow::Owned(n) = without_org_ids(s) {
                *s = n;
            }
        }
        Value::Array(a) => a.iter_mut().for_each(hide_org_ids_in),
        Value::Object(o) => o.values_mut().for_each(hide_org_ids_in),
        _ => {}
    }
}

fn without_org_ids(s: &str) -> Cow<'_, str> {
    const UUID: &str = r"[0-9a-fA-F]{8}(?:-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}";
    static RULES: LazyLock<Vec<regex::Regex>> = LazyLock::new(|| {
        [
            // Anthropic: `(org: <uuid>)` goes whole; `(org: <uuid>, model: x)` keeps `(model: x)`.
            format!(r"\s*\(org: {UUID}\)"),
            format!(r"\borg: {UUID}(?:,\s*)?"),
            // OpenAI: ` in organization org-…` goes whole, any other ` org-…` alone.
            r"(?:\s+in organization)?\s+org-[A-Za-z0-9]{8,}\b".to_string(),
        ]
        .iter()
        .map(|r| regex::Regex::new(r).expect("valid regex"))
        .collect()
    });
    let mut out = Cow::Borrowed(s);
    for re in RULES.iter() {
        if let Cow::Owned(n) = re.replace_all(&out, "") {
            out = Cow::Owned(n);
        }
    }
    out
}

#[cfg(test)]
mod org_id_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn organization_ids_are_hidden() {
        // Anthropic, live 2026-12-12 (Opus 5 fast mode without access); the id made up.
        let anthropic = "This request would exceed your organization's rate limit of 0 fast mode input tokens per minute \
                         (org: 0f1e2d3c-4b5a-6978-8a9b-0c1d2e3f4a5b, model: claude-opus-5). For details, refer to: …";
        let mut e = LlmError::new(ErrorKind::Http, Retry::Never, format!("HTTP 429 [rate_limit_error]: {anthropic}"));
        e.details = Some(json!({"type": "error", "error": {"type": "rate_limit_error", "message": anthropic}}));
        hide_org_ids(&mut e);
        let want = "This request would exceed your organization's rate limit of 0 fast mode input tokens per minute \
                    (model: claude-opus-5). For details, refer to: …";
        assert_eq!(e.message, format!("HTTP 429 [rate_limit_error]: {want}"));
        assert_eq!(e.details.as_ref().unwrap()["error"]["message"], want);
        assert_eq!(without_org_ids("limit (org: 0f1e2d3c-4b5a-6978-8a9b-0c1d2e3f4a5b)."), "limit.");
        // OpenAI's wordings.
        assert_eq!(
            without_org_ids(
                "Rate limit reached for gpt-x in organization org-AbCdEf123456 on tokens per min (TPM): Limit 0"
            ),
            "Rate limit reached for gpt-x on tokens per min (TPM): Limit 0"
        );
        assert_eq!(
            without_org_ids("Your organization org-AbCdEf123456 must be verified to use the model `x`."),
            "Your organization must be verified to use the model `x`."
        );
        // Nothing else changes, and an unchanged text is not copied.
        for s in ["organization's rate limit", "org: abc", "an org-chart", "the org-1 id"] {
            assert!(matches!(without_org_ids(s), Cow::Borrowed(_)), "{s}");
        }
    }
}

#[cfg(test)]
mod retry_tests {
    use super::*;

    #[test]
    fn zero_limits_are_never_retried() {
        // Anthropic, live 2026-12-12: an organization without fast mode access.
        let fast =
            "This request would exceed your organization's rate limit of 0 fast mode input tokens per minute (…)";
        assert!(zero_limit(fast));
        assert_eq!(rate_limit_retry(fast, Some(7)), Retry::Never);
        // Google's and OpenAI's wording of the same thing.
        assert!(zero_limit("Quota exceeded for metric: generate_content_free_tier_requests, limit: 0, model: x"));
        assert!(zero_limit(
            "Rate limit reached for gpt-x in organization org-1 on tokens per min (TPM): Limit 0, Used 0"
        ));
        assert!(zero_limit("the limit is 0."));
        // Limits above zero wait as before.
        for text in [
            "This request would exceed your organization's rate limit of 10 requests per minute",
            "rate limit of 0.5 requests per second",
            "rate limit of 1,000,000 input tokens per minute",
            "Number of requests has exceeded your per-minute rate limit",
            "",
        ] {
            assert!(!zero_limit(text), "{text}");
        }
        assert_eq!(rate_limit_retry("rate limited", Some(7)), Retry::After(7));
        assert_eq!(rate_limit_retry("rate limited", None), Retry::After(20));
        // The generic rules: by status with the error's text, and by the text alone.
        assert_eq!(retry_for_status_and_text(429, Some(7), fast), Retry::Never);
        assert_eq!(retry_for_status_and_text(429, Some(7), "rate limited"), Retry::After(7));
        assert_eq!(retry_for_status_and_text(503, None, fast), Retry::Backoff);
        assert_eq!(retry_for_status_and_text(400, Some(7), "rate limited"), Retry::Never);
        assert_eq!(transient_or_never(&[Some("rate_limit_exceeded"), Some(fast)]), Retry::Never);
        assert_eq!(transient_or_never(&[Some("rate_limit_exceeded"), Some("slow down")]), Retry::After(20));
    }
}

#[cfg(test)]
mod reason_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn codes_the_title_lacks_as_sent() {
        // Claude through OpenRouter (a test in the test group): the category, not the explanation.
        let d = json!({"type": "refusal", "category": "cyber", "explanation": "Cyber safeguards flagged this message. API integrators: …"});
        assert_eq!(reason_codes(&d, "stopped (finish_reason: content_filter / refusal"), ["category: cyber"]);
        // OpenAI through OpenRouter's Responses API.
        let e = json!({"code": "bio_policy", "message": "This content was flagged for possible biological risk.", "error_type": "refusal"});
        assert_eq!(
            reason_codes(&e, "refusal This content was flagged for possible biological risk."),
            ["code: bio_policy"]
        );
        // What the title says already is not repeated; prose and names are no codes.
        let g = json!({"code": 403, "message": "Gemini blocked the request: OTHER", "metadata": {"error_type": "content_policy_violation", "provider_code": "OTHER", "provider_name": "Google AI Studio"}});
        assert!(reason_codes(&g, "403 content_policy_violation Gemini blocked the request: OTHER").is_empty());
        let m = json!({"code": 403, "message": "Your input was flagged.", "metadata": {"reasons": ["violence", "harassment"], "flagged_input": "…"}});
        assert_eq!(reason_codes(&m, "403 Your input was flagged."), ["reasons: violence, harassment"]);
        let r = json!({"code": 429, "message": "Provider returned error", "metadata": {"raw": "upstream text, any length", "provider_error_code": "429", "limit_source": "upstream_provider_shared_pool"}});
        assert_eq!(reason_codes(&r, "429 Provider returned error"), ["limit_source: upstream_provider_shared_pool"]);
        assert!(reason_codes(&json!({"reason": "a long sentence, not a code"}), "").is_empty());
    }
}
