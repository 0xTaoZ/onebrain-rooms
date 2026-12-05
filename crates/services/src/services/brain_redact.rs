//! Secret redaction applied before any text reaches Team Brain or Brain Recall.
//!
//! Each rule replaces a matched secret with `[REDACTED:<rule>]`. Rules run from
//! most specific to most generic so provider tokens keep their provider tag.

use std::collections::HashMap;

use once_cell::sync::Lazy;
use regex::{Captures, Regex};

#[derive(Debug, Clone, Default)]
pub struct RedactionReport {
    pub total: usize,
    pub counts: HashMap<String, usize>,
}

impl RedactionReport {
    fn record(&mut self, rule: &str, count: usize) {
        if count == 0 {
            return;
        }
        self.total += count;
        *self.counts.entry(rule.to_string()).or_insert(0) += count;
    }
}

static PRIVATE_KEY_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?s)-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----.*?(?:-----END [A-Z0-9 ]*PRIVATE KEY-----|\z)",
    )
    .expect("valid private-key regex")
});
static ANTHROPIC_KEY_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\bsk-ant-[A-Za-z0-9_\-]{20,}").expect("valid anthropic regex"));
static OPENAI_KEY_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"\bsk-(?:proj-|svcacct-)?[A-Za-z0-9_\-]{32,}").expect("valid openai regex")
});
static GITHUB_TOKEN_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"\b(?:gh[pousr]_[A-Za-z0-9]{30,}|github_pat_[A-Za-z0-9_]{40,})")
        .expect("valid github regex")
});
static GITLAB_TOKEN_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\bglpat-[A-Za-z0-9_\-]{20,}").expect("valid gitlab regex"));
static SLACK_TOKEN_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\bxox[abposr]-[A-Za-z0-9\-]{10,}").expect("valid slack regex"));
static AWS_ACCESS_KEY_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b").expect("valid aws regex"));
static GOOGLE_API_KEY_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\bAIza[0-9A-Za-z_\-]{35}\b").expect("valid google regex"));
static STRIPE_KEY_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"\b(?:sk|rk)_(?:live|test)_[A-Za-z0-9]{20,}").expect("valid stripe regex")
});
static HUGGINGFACE_TOKEN_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\bhf_[A-Za-z0-9]{30,}").expect("valid hf regex"));
static NPM_TOKEN_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\bnpm_[A-Za-z0-9]{36}\b").expect("valid npm regex"));
static JWT_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"\beyJ[A-Za-z0-9_\-]{10,}\.eyJ[A-Za-z0-9_\-]{10,}\.[A-Za-z0-9_\-]{10,}")
        .expect("valid jwt regex")
});
static URL_CREDENTIALS_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(://)([^/\s:@]{1,64}:[^/\s@]{1,128})(@)").expect("valid url-credentials regex")
});
static BEARER_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)(\bbearer )([A-Za-z0-9_\-\.=+/]{16,})").expect("valid bearer regex")
});
static COOKIE_LINE_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?im)(^cookie:\s*)(.+)$").expect("valid cookie line regex"));
static COOKIE_JSON_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"("cookie":\s*")([^"]+)(")"#).expect("valid cookie json regex"));
static ASSIGNMENT_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r#"(?i)\b((?:[A-Za-z0-9]+[_\-])*(?:password|passwd|pass|pwd|secret|token|api[_\-]?key|access[_\-]?key|private[_\-]?key|client[_\-]?secret))(\s*[:=]\s*["']?)([^\s"',;]{8,})"#,
    )
    .expect("valid assignment regex")
});
static PLACEHOLDER_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?i)^(?:\$\{?[A-Z_]+\}?|<[^>]+>|x{4,}|\*{4,}|\.{3}|your[_\-].*|example.*|changeme|none|null|true|false)$",
    )
    .expect("valid placeholder regex")
});

fn replace_direct(text: &str, rule: &str, regex: &Regex, report: &mut RedactionReport) -> String {
    let mut hits = 0usize;
    let marker = format!("[REDACTED:{rule}]");
    let out = regex.replace_all(text, |_caps: &Captures<'_>| {
        hits += 1;
        marker.clone()
    });
    report.record(rule, hits);
    out.into_owned()
}

fn looks_like_placeholder(value: &str) -> bool {
    if value
        .chars()
        .any(|c| matches!(c, '(' | ')' | '[' | ']' | '{' | '}' | '%'))
    {
        return true;
    }
    if PLACEHOLDER_RE.is_match(value) {
        return true;
    }
    value.contains('_')
        && !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        && value
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c == '_')
}

/// Redact secrets from `text`, returning `(redacted_text, report)`.
pub fn redact(text: &str) -> (String, RedactionReport) {
    let mut report = RedactionReport::default();
    let mut current = text.to_string();

    for (rule, regex) in [
        ("private-key", &*PRIVATE_KEY_RE),
        ("anthropic-key", &*ANTHROPIC_KEY_RE),
        ("openai-key", &*OPENAI_KEY_RE),
        ("github-token", &*GITHUB_TOKEN_RE),
        ("gitlab-token", &*GITLAB_TOKEN_RE),
        ("slack-token", &*SLACK_TOKEN_RE),
        ("aws-access-key", &*AWS_ACCESS_KEY_RE),
        ("google-api-key", &*GOOGLE_API_KEY_RE),
        ("stripe-key", &*STRIPE_KEY_RE),
        ("huggingface-token", &*HUGGINGFACE_TOKEN_RE),
        ("npm-token", &*NPM_TOKEN_RE),
        ("jwt", &*JWT_RE),
    ] {
        current = replace_direct(&current, rule, regex, &mut report);
    }

    // url-credentials
    let mut url_hits = 0usize;
    current = URL_CREDENTIALS_RE
        .replace_all(&current, |caps: &Captures<'_>| {
            if caps[2].contains("[REDACTED:") {
                return caps[0].to_string();
            }
            url_hits += 1;
            format!("{}[REDACTED:url-credentials]{}", &caps[1], &caps[3])
        })
        .into_owned();
    report.record("url-credentials", url_hits);

    // bearer
    let mut bearer_hits = 0usize;
    current = BEARER_RE
        .replace_all(&current, |caps: &Captures<'_>| {
            if caps[2].starts_with("[REDACTED:") {
                return caps[0].to_string();
            }
            bearer_hits += 1;
            format!("{}[REDACTED:bearer]", &caps[1])
        })
        .into_owned();
    report.record("bearer", bearer_hits);

    // cookie-header
    let mut cookie_hits = 0usize;
    current = COOKIE_LINE_RE
        .replace_all(&current, |caps: &Captures<'_>| {
            if caps[2].starts_with("[REDACTED:") {
                return caps[0].to_string();
            }
            cookie_hits += 1;
            format!("{}[REDACTED:cookie-header]", &caps[1])
        })
        .into_owned();
    current = COOKIE_JSON_RE
        .replace_all(&current, |caps: &Captures<'_>| {
            if caps[2].starts_with("[REDACTED:") {
                return caps[0].to_string();
            }
            cookie_hits += 1;
            format!("{}[REDACTED:cookie-header]{}", &caps[1], &caps[3])
        })
        .into_owned();
    report.record("cookie-header", cookie_hits);

    // assignment
    let mut assign_hits = 0usize;
    current = ASSIGNMENT_RE
        .replace_all(&current, |caps: &Captures<'_>| {
            let value = &caps[3];
            if value.starts_with("[REDACTED:") || looks_like_placeholder(value) {
                return caps[0].to_string();
            }
            assign_hits += 1;
            format!("{}{}[REDACTED:assignment]", &caps[1], &caps[2])
        })
        .into_owned();
    report.record("assignment", assign_hits);

    (current, report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_all_provider_canaries_and_assignments() {
        let canaries = [
            (
                "anthropic-key",
                format!("sk-ant-api03-{}", "Zq7".repeat(12)),
            ),
            ("openai-key", format!("sk-proj-{}", "Ab9x".repeat(10))),
            ("github-token", format!("ghp_{}", "K2m".repeat(12))),
            ("gitlab-token", format!("glpat-{}", "Xy8z".repeat(8))),
            (
                "slack-token",
                format!("xoxb-{}-{}", "1234567890", "abcdefghij"),
            ),
            ("aws-access-key", format!("AKIA{}", "QX7Z".repeat(4))),
            ("google-api-key", format!("AIzaSy{}x", "b7Kd".repeat(8))),
            ("stripe-key", format!("sk_live_{}", "4eC39H".repeat(4))),
            (
                "huggingface-token",
                format!("hf_{}kl", "aBcDeFgHiJ".repeat(3)),
            ),
            ("npm-token", format!("npm_{}", "a1B2c3".repeat(6))),
            (
                "jwt",
                format!(
                    "{}.{}.{}",
                    "eyJhbGciOiJIUzI1NiJ9",
                    "eyJzdWIiOiIxMjM0NTY3ODkwIn0",
                    "SflKxwRJSMeKKF2QT4fwpMeJf36P"
                ),
            ),
            (
                "private-key",
                format!(
                    "-----BEGIN {} PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAA\n-----END {} PRIVATE KEY-----",
                    "OPENSSH", "OPENSSH"
                ),
            ),
        ];

        for (rule, secret) in &canaries {
            let input = format!("before {secret} after");
            let (out, report) = redact(&input);
            assert!(!out.contains(secret), "{rule} leaked in {out}");
            assert!(
                out.contains(&format!("[REDACTED:{rule}]")),
                "expected tag for {rule}, got {out}"
            );
            assert!(report.total >= 1);
        }

        for line in [
            "DB_PASSWORD=hunter2hunter2",
            "api_key: \"9f8e7d6c5b4a39281706\"",
            "curl https://admin:S3cretPass!@example.com/x",
            "Authorization: Bearer abcdefghijklmnop1234567890",
            "Cookie: session=abcd1234567890xyz",
            "LAB_PASS=S3cr3tValue9",
        ] {
            let (out, report) = redact(line);
            assert!(out.contains("[REDACTED:"), "expected redaction for: {line}");
            assert!(report.total >= 1);
        }
    }

    #[test]
    fn preserves_placeholders_and_code_expressions() {
        for line in [
            "password=${DB_PASSWORD}",
            "token: <your-token>",
            "the auth flow uses a token",
            "ghp_ prefix means personal token",
            "api_key=changeme",
            "token = config['settings']['app']",
            "auth = auth:ilias",
            "PASS=%s-suffix-value",
        ] {
            let (out, report) = redact(line);
            assert_eq!(report.total, 0, "unexpected redaction on: {out}");
        }
    }
}
