//! API error detection utilities for various AI providers.
//!
//! This module provides centralized error detection for:
//! - Anthropic/Claude
//! - OpenAI/Codex
//! - Alibaba Cloud/QWen
//! - Azure OpenAI
//! - Google AI/Gemini
//! - DeepSeek
//!
//! The detection logic matches error patterns in API responses and logs
//! to identify quota exhaustion, rate limiting, server overload, and auth failures.
//!
//! Supports both plain text and JSON error formats:
//! - `{"Error": "message"}` (Gemini style)
//! - `{"error": "message"}` or `{"error": {"message": "..."}}`
//! - `{"code": "QuotaExhausted", "message": "..."}`

use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

use super::NormalizedEntryError;

const MAX_RETRY_AFTER_SECS: u64 = 7 * 86_400;

static HTTP_RETRY_AFTER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)retry[- ]after\s*[:=]?\s*(\d+)\s*(h|hr|hrs|hours?|m|min|mins|minutes?|s|sec|secs|seconds?)?")
        .expect("valid retry-after regex")
});

static EN_RELATIVE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:resets?\s+in|try\s+again\s+in|retry\s+in|wait(?:\s+for)?)\s+(?:(\d+)\s*d(?:ays?)?\s*)?(?:(\d+)\s*h(?:ours?|rs?)?\s*)?(?:(\d+)\s*m(?:in(?:ute)?s?)?\s*)?(?:(\d+)\s*s(?:ec(?:ond)?s?)?)?",
    )
    .expect("valid english relative duration regex")
});

static ZH_RELATIVE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(\d+)\s*(秒钟?|分钟|分|小时|天)\s*(?:后|再)?(?:重试|重置|恢复|再试)")
        .expect("valid chinese relative duration regex")
});

static ISO_TIMESTAMP_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:?\d{2})")
        .expect("valid iso8601 timestamp regex")
});

static WORD_429_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b429\b").expect("valid 429 regex"));

/// Fine-grained classification of rate-limit and quota signals emitted by agent CLIs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LimitSignalKind {
    SoftRateLimit,
    WindowQuotaExhausted,
    HardExhausted,
}

impl LimitSignalKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SoftRateLimit => "soft_rate_limit",
            Self::WindowQuotaExhausted => "window_quota_exhausted",
            Self::HardExhausted => "hard_exhausted",
        }
    }
}

/// Structured limit/quota signal extracted from a failed run's error metadata or message text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedLimitSignal {
    pub kind: LimitSignalKind,
    pub retry_after_secs: Option<u64>,
    pub provider: Option<String>,
    pub reason: String,
}

/// Extract a retry/reset delay in seconds from English, Chinese, HTTP header, or ISO-8601 hints.
pub fn extract_retry_after_secs(content: &str, now: chrono::DateTime<chrono::Utc>) -> Option<u64> {
    if let Some(caps) = HTTP_RETRY_AFTER_RE.captures(content)
        && let Some(num) = caps.get(1).and_then(|m| m.as_str().parse::<u64>().ok())
        && num > 0
    {
        let unit = caps
            .get(2)
            .map(|m| m.as_str().to_ascii_lowercase())
            .unwrap_or_default();
        let mult = if unit.starts_with('h') {
            3_600
        } else if unit.starts_with('m') {
            60
        } else {
            1
        };
        return Some(num.saturating_mul(mult).clamp(1, MAX_RETRY_AFTER_SECS));
    }

    if let Some(caps) = EN_RELATIVE_RE.captures(content) {
        let days = caps
            .get(1)
            .and_then(|m| m.as_str().parse::<u64>().ok())
            .unwrap_or(0);
        let hours = caps
            .get(2)
            .and_then(|m| m.as_str().parse::<u64>().ok())
            .unwrap_or(0);
        let mins = caps
            .get(3)
            .and_then(|m| m.as_str().parse::<u64>().ok())
            .unwrap_or(0);
        let secs = caps
            .get(4)
            .and_then(|m| m.as_str().parse::<u64>().ok())
            .unwrap_or(0);
        let total = days
            .saturating_mul(86_400)
            .saturating_add(hours.saturating_mul(3_600))
            .saturating_add(mins.saturating_mul(60))
            .saturating_add(secs);
        if total > 0 {
            return Some(total.clamp(1, MAX_RETRY_AFTER_SECS));
        }
    }

    if let Some(caps) = ZH_RELATIVE_RE.captures(content)
        && let Some(num) = caps.get(1).and_then(|m| m.as_str().parse::<u64>().ok())
        && num > 0
    {
        let unit = caps.get(2).map(|m| m.as_str()).unwrap_or_default();
        let mult = match unit {
            "天" => 86_400,
            "小时" => 3_600,
            "分钟" | "分" => 60,
            _ => 1,
        };
        return Some(num.saturating_mul(mult).clamp(1, MAX_RETRY_AFTER_SECS));
    }

    for matched in ISO_TIMESTAMP_RE.find_iter(content) {
        if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(matched.as_str()) {
            let delta = (dt.with_timezone(&chrono::Utc) - now).num_seconds();
            if delta > 0 {
                return Some((delta as u64).clamp(1, MAX_RETRY_AFTER_SECS));
            }
        }
    }

    None
}

fn provider_from_error_type(error_type: Option<&NormalizedEntryError>) -> Option<String> {
    match error_type {
        Some(NormalizedEntryError::QuotaExceeded { provider })
        | Some(NormalizedEntryError::RateLimitExceeded { provider })
        | Some(NormalizedEntryError::ServerOverloaded { provider })
        | Some(NormalizedEntryError::AuthenticationFailed { provider })
        | Some(NormalizedEntryError::ContextLimitExceeded { provider }) => provider.clone(),
        _ => None,
    }
}

/// Classify a failed run into a structured quota/rate-limit signal for circuit-breaking and failover.
pub fn classify_limit_signal(
    error_type: Option<&NormalizedEntryError>,
    content: &str,
) -> Option<DetectedLimitSignal> {
    let lowered = content.to_lowercase();
    let detected = if content.trim().is_empty() {
        None
    } else {
        detect_api_error(content)
    };
    let provider = provider_from_error_type(error_type).or_else(|| {
        detected
            .as_ref()
            .and_then(|d| provider_from_error_type(Some(&d.error_type)))
    });

    let is_hard = lowered.contains("insufficient_quota")
        || lowered.contains("insufficient credit")
        || lowered.contains("credit balance")
        || lowered.contains("credit exhausted")
        || lowered.contains("billing hard limit")
        || lowered.contains("account balance")
        || lowered.contains("quota has been exhausted")
        || lowered.contains("余额不足")
        || lowered.contains("欠费")
        || lowered.contains("资源包已用完");

    let is_window = lowered.contains("hit your limit")
        || lowered.contains("usage limit")
        || lowered.contains("session limit")
        || lowered.contains("5-hour")
        || lowered.contains("weekly limit")
        || lowered.contains("daily limit")
        || lowered.contains("quota exceeded")
        || lowered.contains("quota_exhausted")
        || lowered.contains("resource_exhausted")
        || lowered.contains("exceeded your current quota")
        || lowered.contains("额度已用完")
        || lowered.contains("额度已用尽")
        || lowered.contains("今日额度")
        || lowered.contains("超出配额")
        || matches!(error_type, Some(NormalizedEntryError::QuotaExceeded { .. }))
        || matches!(
            detected.as_ref().map(|d| &d.error_type),
            Some(NormalizedEntryError::QuotaExceeded { .. })
        );

    let is_soft = WORD_429_RE.is_match(content)
        || lowered.contains("too many requests")
        || lowered.contains("rate limit")
        || lowered.contains("rate_limit")
        || lowered.contains("throttl")
        || lowered.contains("rpm")
        || lowered.contains("tpm")
        || lowered.contains("频率限制")
        || lowered.contains("请求过于频繁")
        || lowered.contains("并发超限")
        || matches!(
            error_type,
            Some(NormalizedEntryError::RateLimitExceeded { .. })
        )
        || matches!(
            detected.as_ref().map(|d| &d.error_type),
            Some(NormalizedEntryError::RateLimitExceeded { .. })
        );

    let (kind, default_reason) = if is_hard {
        (
            LimitSignalKind::HardExhausted,
            "Account credit or hard quota exhausted",
        )
    } else if is_window {
        (
            LimitSignalKind::WindowQuotaExhausted,
            "Usage window quota exhausted",
        )
    } else if is_soft {
        (LimitSignalKind::SoftRateLimit, "Rate limit exceeded")
    } else {
        return None;
    };

    let reason = detected
        .map(|d| d.message)
        .unwrap_or_else(|| default_reason.to_string());

    Some(DetectedLimitSignal {
        kind,
        retry_after_secs: extract_retry_after_secs(content, chrono::Utc::now()),
        provider,
        reason,
    })
}

/// Detected API error with categorization
#[derive(Debug, Clone, PartialEq)]
pub struct DetectedApiError {
    pub error_type: NormalizedEntryError,
    pub message: String,
}

/// Detect API errors from message content.
///
/// Returns a categorized error if a known error pattern is detected,
/// or None if the content doesn't match any known error patterns.
///
/// Supports JSON error formats in addition to plain text.
pub fn detect_api_error(content: &str) -> Option<DetectedApiError> {
    let trimmed = content.trim();

    tracing::debug!(
        content_len = trimmed.len(),
        content_preview = %trimmed.chars().take(100).collect::<String>(),
        "[api_errors] Starting API error detection"
    );

    // Try to parse as JSON first
    if let Ok(json) = serde_json::from_str::<serde_json::Value>(trimmed) {
        tracing::debug!("[api_errors] Content parsed as JSON, checking formats");

        // Format 1: {"Error": "message"} (Gemini style)
        if let Some(msg) = json.get("Error").and_then(|v| v.as_str())
            && let Some(detected) = detect_api_error_from_string(msg, Some("Google"))
        {
            tracing::debug!(
                error_type = ?detected.error_type,
                "[api_errors] Detected Gemini-style JSON error"
            );
            return Some(detected);
        }

        // Format 2: {"error": "message"} or {"error": {"message": "..."}}
        if let Some(error) = json.get("error") {
            let msg = error
                .as_str()
                .or_else(|| error.get("message").and_then(|v| v.as_str()));
            if let Some(msg) = msg
                && let Some(detected) = detect_api_error_from_string(msg, None)
            {
                tracing::debug!(
                    error_type = ?detected.error_type,
                    "[api_errors] Detected standard JSON error format"
                );
                return Some(detected);
            }
        }

        // Format 3: {"code": "QuotaExhausted", "message": "..."}
        if let Some(code) = json.get("code").and_then(|v| v.as_str())
            && let Some(detected) = detect_from_error_code(code)
        {
            tracing::debug!(
                error_type = ?detected.error_type,
                code = %code,
                "[api_errors] Detected error from code field"
            );
            return Some(detected);
        }
    }

    // Fallback to string matching
    tracing::debug!(
        "[api_errors] JSON parsing failed or no match, falling back to string matching"
    );
    let result = detect_api_error_from_string(trimmed, None);
    if let Some(ref detected) = result {
        tracing::debug!(
            error_type = ?detected.error_type,
            "[api_errors] Detected error via string matching"
        );
    } else {
        tracing::debug!("[api_errors] No API error detected");
    }
    result
}

/// Detect API error from error code string.
fn detect_from_error_code(code: &str) -> Option<DetectedApiError> {
    let lowered = code.to_lowercase();

    if lowered.contains("quota")
        || lowered.contains("exhausted")
        || lowered.contains("insufficient")
    {
        return Some(DetectedApiError {
            error_type: NormalizedEntryError::QuotaExceeded { provider: None },
            message: "API quota exceeded".to_string(),
        });
    }

    if lowered.contains("rate") || lowered.contains("limit") || lowered.contains("throttl") {
        return Some(DetectedApiError {
            error_type: NormalizedEntryError::RateLimitExceeded { provider: None },
            message: "API rate limit exceeded".to_string(),
        });
    }

    if lowered.contains("auth") || lowered.contains("unauthorized") || lowered.contains("forbidden")
    {
        return Some(DetectedApiError {
            error_type: NormalizedEntryError::AuthenticationFailed { provider: None },
            message: "API authentication failed".to_string(),
        });
    }

    if lowered.contains("overload") || lowered.contains("unavailable") {
        return Some(DetectedApiError {
            error_type: NormalizedEntryError::ServerOverloaded { provider: None },
            message: "API server is overloaded".to_string(),
        });
    }

    if lowered.contains("context") || lowered.contains("token") || lowered.contains("length") {
        return Some(DetectedApiError {
            error_type: NormalizedEntryError::ContextLimitExceeded { provider: None },
            message: "Context or token limit exceeded".to_string(),
        });
    }

    None
}

/// Detect API error from string content with optional provider hint.
fn detect_api_error_from_string(
    content: &str,
    _provider_hint: Option<&str>,
) -> Option<DetectedApiError> {
    let lowered = content.to_lowercase();

    // === Anthropic/Claude specific errors ===
    if lowered.contains("anthropic") || lowered.contains("claude") {
        if lowered.contains("credit balance") || lowered.contains("credit exhausted") {
            return Some(DetectedApiError {
                error_type: NormalizedEntryError::QuotaExceeded {
                    provider: Some("Anthropic".to_string()),
                },
                message: "Claude credit balance exhausted".to_string(),
            });
        }
        if lowered.contains("rate limit") || lowered.contains("rate_limit") {
            return Some(DetectedApiError {
                error_type: NormalizedEntryError::RateLimitExceeded {
                    provider: Some("Anthropic".to_string()),
                },
                message: "Claude API rate limit exceeded".to_string(),
            });
        }
        if lowered.contains("overloaded") {
            return Some(DetectedApiError {
                error_type: NormalizedEntryError::ServerOverloaded {
                    provider: Some("Anthropic".to_string()),
                },
                message: "Claude API is overloaded".to_string(),
            });
        }
    }

    // === OpenAI/Codex specific errors ===
    if lowered.contains("openai")
        || lowered.contains("codex")
        || lowered.contains("gpt-4")
        || lowered.contains("gpt-3")
        || lowered.contains("o1-")
        || lowered.contains("o3-")
    {
        if lowered.contains("billing hard limit")
            || lowered.contains("exceeded your current quota")
            || lowered.contains("insufficient_quota")
        {
            return Some(DetectedApiError {
                error_type: NormalizedEntryError::QuotaExceeded {
                    provider: Some("OpenAI".to_string()),
                },
                message: "OpenAI quota exceeded".to_string(),
            });
        }
        if lowered.contains("rate limit") || lowered.contains("rate_limit_exceeded") {
            return Some(DetectedApiError {
                error_type: NormalizedEntryError::RateLimitExceeded {
                    provider: Some("OpenAI".to_string()),
                },
                message: "OpenAI API rate limit exceeded".to_string(),
            });
        }
        if lowered.contains("context_length_exceeded") || lowered.contains("maximum context length")
        {
            return Some(DetectedApiError {
                error_type: NormalizedEntryError::ContextLimitExceeded {
                    provider: Some("OpenAI".to_string()),
                },
                message: "OpenAI context length exceeded".to_string(),
            });
        }
        if lowered.contains("invalid_api_key") || lowered.contains("incorrect api key") {
            return Some(DetectedApiError {
                error_type: NormalizedEntryError::AuthenticationFailed {
                    provider: Some("OpenAI".to_string()),
                },
                message: "OpenAI API key invalid".to_string(),
            });
        }
    }

    // === Alibaba Cloud / QWen Coder specific errors ===
    if lowered.contains("qwen")
        || lowered.contains("tongyi")
        || lowered.contains("dashscope")
        || lowered.contains("aliyun")
        || lowered.contains("alibaba")
    {
        if lowered.contains("quota")
            || lowered.contains("余额不足")
            || lowered.contains("账户余额")
            || lowered.contains("免费额度")
        {
            return Some(DetectedApiError {
                error_type: NormalizedEntryError::QuotaExceeded {
                    provider: Some("Alibaba".to_string()),
                },
                message: "QWen API 额度已用尽".to_string(),
            });
        }
        if lowered.contains("rate limit")
            || lowered.contains("限流")
            || lowered.contains("请求过于频繁")
            || lowered.contains("qps")
        {
            return Some(DetectedApiError {
                error_type: NormalizedEntryError::RateLimitExceeded {
                    provider: Some("Alibaba".to_string()),
                },
                message: "QWen API 请求频率超限".to_string(),
            });
        }
        if lowered.contains("accessdenied") || lowered.contains("invalidaccesskey") {
            return Some(DetectedApiError {
                error_type: NormalizedEntryError::AuthenticationFailed {
                    provider: Some("Alibaba".to_string()),
                },
                message: "QWen API 密钥无效".to_string(),
            });
        }
    }

    // === Azure OpenAI specific errors ===
    if lowered.contains("azure") && lowered.contains("openai") {
        if lowered.contains("quota") || lowered.contains("tokens per minute") {
            return Some(DetectedApiError {
                error_type: NormalizedEntryError::QuotaExceeded {
                    provider: Some("Azure".to_string()),
                },
                message: "Azure OpenAI quota exceeded".to_string(),
            });
        }
        if lowered.contains("rate limit") || lowered.contains("429") {
            return Some(DetectedApiError {
                error_type: NormalizedEntryError::RateLimitExceeded {
                    provider: Some("Azure".to_string()),
                },
                message: "Azure OpenAI rate limit exceeded".to_string(),
            });
        }
    }

    // === Google AI / Gemini specific errors ===
    if lowered.contains("google")
        || lowered.contains("gemini")
        || lowered.contains("palm")
        || lowered.contains("vertex")
    {
        if lowered.contains("quota") || lowered.contains("resource_exhausted") {
            return Some(DetectedApiError {
                error_type: NormalizedEntryError::QuotaExceeded {
                    provider: Some("Google".to_string()),
                },
                message: "Google AI quota exceeded".to_string(),
            });
        }
        if lowered.contains("rate limit") || lowered.contains("429") {
            return Some(DetectedApiError {
                error_type: NormalizedEntryError::RateLimitExceeded {
                    provider: Some("Google".to_string()),
                },
                message: "Google AI rate limit exceeded".to_string(),
            });
        }
    }

    // === DeepSeek specific errors ===
    if lowered.contains("deepseek") {
        if lowered.contains("quota") || lowered.contains("balance") {
            return Some(DetectedApiError {
                error_type: NormalizedEntryError::QuotaExceeded {
                    provider: Some("DeepSeek".to_string()),
                },
                message: "DeepSeek quota or credit limit reached".to_string(),
            });
        }
        if lowered.contains("rate limit") || lowered.contains("429") {
            return Some(DetectedApiError {
                error_type: NormalizedEntryError::RateLimitExceeded {
                    provider: Some("DeepSeek".to_string()),
                },
                message: "DeepSeek API rate limit exceeded".to_string(),
            });
        }
    }

    // === Generic quota/credit exhaustion (fallback) ===
    if lowered.contains("quota exceeded")
        || lowered.contains("quota_exhausted")
        || lowered.contains("resource_exhausted")
        || lowered.contains("hit your limit")
        || lowered.contains("usage limit")
        || lowered.contains("session limit")
        || lowered.contains("5-hour")
        || lowered.contains("weekly limit")
        || lowered.contains("daily limit")
        || lowered.contains("credit balance")
        || lowered.contains("credit exhausted")
        || lowered.contains("insufficient credit")
        || lowered.contains("insufficient_quota")
        || lowered.contains("reached your usage limit")
        || (lowered.contains("usage limit") && lowered.contains("billing cycle"))
        || (lowered.contains("billing") && lowered.contains("limit"))
        || lowered.contains("余额不足")
        || lowered.contains("欠费")
        || lowered.contains("资源包已用完")
        || lowered.contains("额度已用完")
        || lowered.contains("今日额度")
        || lowered.contains("超出配额")
        || (lowered.contains("额度") && (lowered.contains("用尽") || lowered.contains("不足")))
        || (lowered.contains("exhausted") && lowered.contains("quota"))
    {
        return Some(DetectedApiError {
            error_type: NormalizedEntryError::QuotaExceeded { provider: None },
            message: "API quota or credit limit reached".to_string(),
        });
    }

    // === Generic rate limiting (fallback) ===
    if lowered.contains("rate limit")
        || lowered.contains("rate_limit")
        || lowered.contains("too many requests")
        || lowered.contains("status 429")
        || lowered.contains("status: 429")
        || lowered.contains("http 429")
        || lowered.contains("error 429")
        || lowered.contains("频率限制")
        || lowered.contains("请求过于频繁")
        || lowered.contains("并发超限")
        || lowered.contains("限流")
    {
        return Some(DetectedApiError {
            error_type: NormalizedEntryError::RateLimitExceeded { provider: None },
            message: "API rate limit exceeded".to_string(),
        });
    }

    // === Generic server overload (fallback) ===
    if lowered.contains("overloaded")
        || lowered.contains("server is busy")
        || lowered.contains("503")
        || lowered.contains("service unavailable")
        || lowered.contains("服务繁忙")
        || lowered.contains("系统繁忙")
    {
        return Some(DetectedApiError {
            error_type: NormalizedEntryError::ServerOverloaded { provider: None },
            message: "API server is overloaded".to_string(),
        });
    }

    // === Generic authentication errors (fallback) ===
    if lowered.contains("invalid api key")
        || lowered.contains("invalid_api_key")
        || lowered.contains("authentication failed")
        || lowered.contains("unauthorized")
        || lowered.contains("401")
        || lowered.contains("密钥无效")
        || lowered.contains("认证失败")
    {
        return Some(DetectedApiError {
            error_type: NormalizedEntryError::AuthenticationFailed { provider: None },
            message: "API authentication failed".to_string(),
        });
    }

    // === Context/token limit errors (fallback) ===
    if lowered.contains("context length")
        || lowered.contains("context_length")
        || lowered.contains("token limit")
        || lowered.contains("maximum tokens")
        || lowered.contains("上下文长度")
        || lowered.contains("超出最大")
    {
        return Some(DetectedApiError {
            error_type: NormalizedEntryError::ContextLimitExceeded { provider: None },
            message: "Context or token limit exceeded".to_string(),
        });
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_detect_claude_quota() {
        let msg = "Error: Anthropic API returned: credit balance exhausted";
        let result = detect_api_error(msg);
        assert!(result.is_some());
        let err = result.unwrap();
        assert!(matches!(
            err.error_type,
            NormalizedEntryError::QuotaExceeded { provider: Some(p) } if p == "Anthropic"
        ));
    }

    #[test]
    fn test_detect_openai_rate_limit() {
        let msg = "OpenAI API error: rate limit exceeded";
        let result = detect_api_error(msg);
        assert!(result.is_some());
        let err = result.unwrap();
        assert!(matches!(
            err.error_type,
            NormalizedEntryError::RateLimitExceeded { provider: Some(p) } if p == "OpenAI"
        ));
    }

    #[test]
    fn test_detect_qwen_quota_chinese() {
        let msg = "DashScope 返回错误: 账户余额不足";
        let result = detect_api_error(msg);
        assert!(result.is_some());
        let err = result.unwrap();
        assert!(matches!(
            err.error_type,
            NormalizedEntryError::QuotaExceeded { provider: Some(p) } if p == "Alibaba"
        ));
    }

    #[test]
    fn test_detect_generic_overload() {
        let msg = "Error: The server is overloaded, please try again later";
        let result = detect_api_error(msg);
        assert!(result.is_some());
        let err = result.unwrap();
        assert!(matches!(
            err.error_type,
            NormalizedEntryError::ServerOverloaded { .. }
        ));
    }

    #[test]
    fn test_no_error_detected() {
        let msg = "Hello, how can I help you today?";
        let result = detect_api_error(msg);
        assert!(result.is_none());
    }

    #[test]
    fn test_detect_gemini_json_error() {
        let msg = r#"{"Error":"You have exhausted your daily quota on this model."}"#;
        let result = detect_api_error(msg);
        assert!(result.is_some());
        let err = result.unwrap();
        assert!(matches!(
            err.error_type,
            NormalizedEntryError::QuotaExceeded { .. }
        ));
    }

    #[test]
    fn test_detect_json_error_with_message() {
        let msg = r#"{"error": {"message": "Rate limit exceeded. Please try again later."}}"#;
        let result = detect_api_error(msg);
        assert!(result.is_some());
        let err = result.unwrap();
        assert!(matches!(
            err.error_type,
            NormalizedEntryError::RateLimitExceeded { .. }
        ));
    }

    #[test]
    fn test_detect_json_error_code() {
        let msg = r#"{"code": "QuotaExhausted", "message": "You have exceeded your quota"}"#;
        let result = detect_api_error(msg);
        assert!(result.is_some());
        let err = result.unwrap();
        assert!(matches!(
            err.error_type,
            NormalizedEntryError::QuotaExceeded { .. }
        ));
    }

    #[test]
    fn test_detect_json_simple_error() {
        let msg = r#"{"error": "Authentication failed. Invalid API key."}"#;
        let result = detect_api_error(msg);
        assert!(result.is_some());
        let err = result.unwrap();
        assert!(matches!(
            err.error_type,
            NormalizedEntryError::AuthenticationFailed { .. }
        ));
    }

    #[test]
    fn test_detect_billing_cycle_usage_limit_in_nested_tool_output() {
        let msg = r#"{"subagents":[{"status":"failed","error":"[provider.api_error] 403 You've reached your usage limit for this billing cycle"}]}"#;
        let result = detect_api_error(msg).expect("usage limit should be detected");
        assert!(matches!(
            result.error_type,
            NormalizedEntryError::QuotaExceeded { .. }
        ));
    }

    #[test]
    fn test_extract_retry_after_formats() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-12-04T20:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);

        assert_eq!(
            extract_retry_after_secs("HTTP 429, Retry-After: 90", now),
            Some(90)
        );
        assert_eq!(
            extract_retry_after_secs("You've hit your limit, resets in 2h 15m", now),
            Some(2 * 3600 + 15 * 60)
        );
        assert_eq!(
            extract_retry_after_secs("Please try again in 45 minutes.", now),
            Some(45 * 60)
        );
        assert_eq!(
            extract_retry_after_secs("请求过于频繁，请30分钟后重试", now),
            Some(30 * 60)
        );
        assert_eq!(
            extract_retry_after_secs("额度已用完，2小时后重置", now),
            Some(2 * 3600)
        );
        assert_eq!(
            extract_retry_after_secs("Quota resets at 2026-12-04T22:00:00Z", now),
            Some(2 * 3600)
        );
        assert_eq!(extract_retry_after_secs("no timing hint here", now), None);
    }

    #[test]
    fn test_classify_limit_signal_tiers() {
        let hard = classify_limit_signal(None, "Kimi error: 账户余额不足，请充值").unwrap();
        assert_eq!(hard.kind, LimitSignalKind::HardExhausted);

        let window = classify_limit_signal(
            None,
            "You've hit your 5-hour usage limit. Resets in 1h 30m.",
        )
        .unwrap();
        assert_eq!(window.kind, LimitSignalKind::WindowQuotaExhausted);
        assert_eq!(window.retry_after_secs, Some(5400));

        let soft = classify_limit_signal(
            Some(&NormalizedEntryError::RateLimitExceeded {
                provider: Some("Anthropic".to_string()),
            }),
            "429 Too Many Requests; Retry-After: 45s",
        )
        .unwrap();
        assert_eq!(soft.kind, LimitSignalKind::SoftRateLimit);
        assert_eq!(soft.retry_after_secs, Some(45));
        assert_eq!(soft.provider.as_deref(), Some("Anthropic"));

        let domestic_soft = classify_limit_signal(None, "MiniMax 并发超限，60秒后重试").unwrap();
        assert_eq!(domestic_soft.kind, LimitSignalKind::SoftRateLimit);
        assert_eq!(domestic_soft.retry_after_secs, Some(60));

        assert!(classify_limit_signal(None, "syntax error on line 42").is_none());
    }
}
