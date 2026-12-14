//! Subscription quota and adaptive rate-limit tracking across all agent CLIs.
//!
//! Three-tier architecture:
//! - L1 (Exact): zero-token local log parsing (Codex), OAuth usage endpoint
//!   probing (Claude Code), and `agy usage --json` (Antigravity), which uses
//!   agy's own sign-in.
//! - L2 (Universal cooldown): runtime limit classification & circuit-breaker
//!   cooldowns persisted in SQLite (`runtime_quota_state`) for every runner.
//! - L3 (Self-learning envelope): EWMA-calibrated implicit quota limits learned
//!   from historical window usage at limit hits for domestic/niche CLIs.

use std::{
    cmp::Ordering,
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};

use chrono::{DateTime, Utc};
use db::models::runtime_quota_state::{RuntimeQuotaState, parse_rfc3339_utc, scope_key};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::SqlitePool;
use tokio::sync::RwLock;
use ts_rs::TS;

/// Only the end of a log is read; the newest record is always there.
const TAIL_BYTES: u64 = 512 * 1024;
const FILES_TO_CHECK: usize = 6;

const CLAUDE_OAUTH_USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";
const CLAUDE_OAUTH_BETA_HEADER: &str = "oauth-2025-04-20";
const CLAUDE_USER_AGENT: &str = "claude-code/2.1.0";
const CLAUDE_SUCCESS_CACHE_SECS: i64 = 60;
const CLAUDE_FAILURE_BACKOFF_SECS: i64 = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum QuotaSource {
    ExactLocal,
    ExactApi,
    Learned,
    ObservedCooldown,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
pub struct QuotaWindow {
    pub used_percent: f64,
    #[ts(type = "number")]
    pub window_minutes: i64,
    /// Unix seconds when the window resets.
    #[ts(type = "number | null")]
    pub resets_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
pub struct RuntimeQuota {
    pub scope_key: String,
    pub runner: String,
    pub model_name: Option<String>,
    pub source: QuotaSource,
    pub plan: Option<String>,
    pub primary: Option<QuotaWindow>,
    pub secondary: Option<QuotaWindow>,
    pub limit_reached: bool,
    pub learned_samples: u32,
    /// Unix seconds until cooldown expires, if currently circuit-broken.
    #[ts(type = "number | null")]
    pub cooldown_until: Option<i64>,
    pub last_hit_kind: Option<String>,
    pub severity_percent: f64,
    /// When the CLI recorded these numbers (its last turn or API probe).
    pub observed_at: Option<String>,
    /// A runner-level entry that only describes the runner's default model
    /// group (Antigravity's Gemini group). Models with an exact entry of their
    /// own are judged by that entry instead; runner-wide cooldowns are merged
    /// into every exact entry, so they still apply. Internal to failover.
    #[serde(skip)]
    #[ts(skip)]
    pub group_fallback: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaudeOAuthCreds {
    pub token: String,
    pub plan: Option<String>,
}

struct ClaudeQuotaCacheEntry {
    fetched_at: DateTime<Utc>,
    ttl_secs: i64,
    value: Option<RuntimeQuota>,
}

static CLAUDE_QUOTA_CACHE: LazyLock<RwLock<Option<ClaudeQuotaCacheEntry>>> =
    LazyLock::new(|| RwLock::new(None));

static HTTP_CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
});

pub fn compute_severity(
    primary: Option<&QuotaWindow>,
    secondary: Option<&QuotaWindow>,
    limit_reached: bool,
    cooldown_until: Option<i64>,
    now_unix: i64,
) -> f64 {
    if limit_reached || cooldown_until.is_some_and(|until| until > now_unix) {
        return 100.0;
    }
    let mut max_used: f64 = 0.0;
    for window in [primary, secondary].into_iter().flatten() {
        let expired = window.resets_at.is_some_and(|at| at <= now_unix);
        if !expired && window.used_percent.is_finite() {
            max_used = max_used.max(window.used_percent.clamp(0.0, 100.0));
        }
    }
    max_used
}

fn codex_home() -> Option<PathBuf> {
    std::env::var_os("CODEX_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".codex")))
}

/// Newest session logs: walks year/month/day folders from the latest down.
fn newest_logs(sessions: &Path, wanted: usize) -> Vec<PathBuf> {
    fn sorted_dirs(dir: &Path) -> Vec<PathBuf> {
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(dir)
            .map(|entries| {
                entries
                    .flatten()
                    .map(|entry| entry.path())
                    .filter(|path| path.is_dir())
                    .collect()
            })
            .unwrap_or_default();
        dirs.sort();
        dirs.reverse();
        dirs
    }
    let mut found = Vec::new();
    for year in sorted_dirs(sessions) {
        for month in sorted_dirs(&year) {
            for day in sorted_dirs(&month) {
                let mut files: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(&day)
                    .map(|entries| {
                        entries
                            .flatten()
                            .map(|entry| entry.path())
                            .filter(|path| path.extension().is_some_and(|ext| ext == "jsonl"))
                            .filter_map(|path| {
                                let modified = path.metadata().ok()?.modified().ok()?;
                                Some((modified, path))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                files.sort_by(|a, b| b.0.cmp(&a.0));
                found.extend(files.into_iter().map(|(_, path)| path));
                if found.len() >= wanted {
                    found.truncate(wanted);
                    return found;
                }
            }
        }
    }
    found
}

fn tail(path: &Path) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let length = file.metadata().ok()?.len();
    let start = length.saturating_sub(TAIL_BYTES);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn window(value: &Value) -> Option<QuotaWindow> {
    Some(QuotaWindow {
        used_percent: value.get("used_percent")?.as_f64()?,
        window_minutes: value
            .get("window_minutes")
            .and_then(Value::as_i64)
            .unwrap_or(0),
        resets_at: value.get("resets_at").and_then(Value::as_i64),
    })
}

/// Parse the newest `rate_limits` record from Codex log text.
pub fn parse_codex_log(text: &str) -> Option<RuntimeQuota> {
    let now_unix = Utc::now().timestamp();
    text.lines().rev().find_map(|line| {
        if !line.contains("\"rate_limits\"") {
            return None;
        }
        let record: Value = serde_json::from_str(line).ok()?;
        let limits = record
            .pointer("/payload/rate_limits")
            .or_else(|| record.get("rate_limits"))?;
        if limits.is_null() {
            return None;
        }
        let primary = limits.get("primary").and_then(window);
        let secondary = limits.get("secondary").and_then(window);
        let limit_reached = limits
            .get("rate_limit_reached_type")
            .is_some_and(|reached| !reached.is_null());
        let severity_percent = compute_severity(
            primary.as_ref(),
            secondary.as_ref(),
            limit_reached,
            None,
            now_unix,
        );
        Some(RuntimeQuota {
            group_fallback: false,
            scope_key: "CODEX".to_string(),
            runner: "CODEX".to_string(),
            model_name: None,
            source: QuotaSource::ExactLocal,
            plan: limits
                .get("plan_type")
                .and_then(Value::as_str)
                .map(str::to_string),
            primary,
            secondary,
            limit_reached,
            learned_samples: 0,
            cooldown_until: None,
            last_hit_kind: None,
            severity_percent,
            observed_at: record
                .get("timestamp")
                .and_then(Value::as_str)
                .map(str::to_string),
        })
    })
}

pub fn codex_quota() -> Option<RuntimeQuota> {
    let sessions = codex_home()?.join("sessions");
    newest_logs(&sessions, FILES_TO_CHECK)
        .iter()
        .find_map(|path| parse_codex_log(&tail(path)?))
}

fn read_claude_plan_type(subscription: Option<&str>, tier: Option<&str>) -> Option<String> {
    let plan = subscription.map(str::trim).filter(|s| !s.is_empty())?;
    if plan.eq_ignore_ascii_case("max")
        && let Some(tier_str) = tier.map(str::trim)
        && let Some(idx) = tier_str.to_ascii_lowercase().rfind("max_")
    {
        let mult = &tier_str[idx + 4..];
        if mult.ends_with('x') || mult.ends_with('X') {
            return Some(format!("max_{}", mult.to_ascii_lowercase()));
        }
    }
    Some(plan.to_string())
}

/// Extract Claude Code OAuth access token and plan type from `.credentials.json` or Keychain JSON.
pub fn parse_claude_credentials_json(raw: &str) -> Option<ClaudeOAuthCreds> {
    let parsed: Value = serde_json::from_str(raw).ok()?;
    let oauth = parsed.get("claudeAiOauth")?;
    let token = oauth
        .get("accessToken")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_string();
    let plan = read_claude_plan_type(
        oauth.get("subscriptionType").and_then(Value::as_str),
        oauth.get("rateLimitTier").and_then(Value::as_str),
    );
    Some(ClaudeOAuthCreds { token, plan })
}

fn claude_config_dir() -> PathBuf {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".claude")))
        .unwrap_or_else(|| PathBuf::from(".claude"))
}

#[cfg(target_os = "macos")]
fn claude_keychain_service_names() -> Vec<String> {
    use sha2::{Digest, Sha256};

    let base = "Claude Code-credentials".to_string();
    if let Some(config_dir) = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|v| !v.is_empty()) {
        let mut hasher = Sha256::new();
        hasher.update(config_dir.to_string_lossy().as_bytes());
        let digest = format!("{:x}", hasher.finalize());
        let scoped = format!("{base}-{}", &digest[..8]);
        vec![scoped, base]
    } else {
        vec![base]
    }
}

async fn read_claude_credentials() -> Option<ClaudeOAuthCreds> {
    let creds_file = claude_config_dir().join(".credentials.json");
    if let Ok(raw) = tokio::fs::read_to_string(&creds_file).await
        && let Some(creds) = parse_claude_credentials_json(&raw)
    {
        return Some(creds);
    }

    #[cfg(target_os = "macos")]
    {
        for service in claude_keychain_service_names() {
            let mut cmd = tokio::process::Command::new("security");
            cmd.args(["find-generic-password", "-s", &service, "-w"])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null())
                .kill_on_drop(true);
            if let Ok(Ok(output)) = tokio::time::timeout(Duration::from_secs(2), cmd.output()).await
                && output.status.success()
            {
                let raw = String::from_utf8_lossy(&output.stdout);
                if let Some(creds) = parse_claude_credentials_json(&raw) {
                    return Some(creds);
                }
            }
        }
    }

    None
}

fn parse_claude_reset_timestamp(value: Option<&Value>) -> Option<i64> {
    let val = value?;
    if let Some(num) = val.as_f64().filter(|n| n.is_finite()) {
        let secs = if num > 10_000_000_000.0 {
            num / 1000.0
        } else {
            num
        };
        return Some(secs.round() as i64);
    }
    if let Some(text) = val.as_str().map(str::trim).filter(|s| !s.is_empty()) {
        if let Ok(num) = text.parse::<f64>()
            && num.is_finite()
        {
            let secs = if num > 10_000_000_000.0 {
                num / 1000.0
            } else {
                num
            };
            return Some(secs.round() as i64);
        }
        if let Ok(dt) = DateTime::parse_from_rfc3339(text) {
            return Some(dt.timestamp());
        }
    }
    None
}

fn parse_claude_window(raw: Option<&Value>, window_minutes: i64) -> Option<QuotaWindow> {
    let obj = raw?.as_object()?;
    let used_percent = obj
        .get("utilization")
        .and_then(Value::as_f64)
        .or_else(|| obj.get("used_percentage").and_then(Value::as_f64))?;
    if !used_percent.is_finite() {
        return None;
    }
    Some(QuotaWindow {
        used_percent: used_percent.clamp(0.0, 100.0),
        window_minutes,
        resets_at: parse_claude_reset_timestamp(obj.get("resets_at")),
    })
}

/// Parse the JSON payload from `https://api.anthropic.com/api/oauth/usage`.
pub fn parse_claude_usage_response(
    body: &Value,
    plan: Option<String>,
    now: DateTime<Utc>,
) -> Option<RuntimeQuota> {
    let primary = parse_claude_window(body.get("five_hour"), 300);
    let secondary = parse_claude_window(body.get("seven_day"), 10_080);
    if primary.is_none() && secondary.is_none() {
        return None;
    }
    let now_unix = now.timestamp();
    let limit_reached = [&primary, &secondary]
        .into_iter()
        .flatten()
        .any(|w| w.used_percent >= 100.0 && w.resets_at.is_none_or(|reset| reset > now_unix));
    let severity_percent = compute_severity(
        primary.as_ref(),
        secondary.as_ref(),
        limit_reached,
        None,
        now_unix,
    );
    Some(RuntimeQuota {
        group_fallback: false,
        scope_key: "CLAUDE_CODE".to_string(),
        runner: "CLAUDE_CODE".to_string(),
        model_name: None,
        source: QuotaSource::ExactApi,
        plan,
        primary,
        secondary,
        limit_reached,
        learned_samples: 0,
        cooldown_until: None,
        last_hit_kind: None,
        severity_percent,
        observed_at: Some(now.to_rfc3339()),
    })
}

async fn fetch_claude_quota_uncached() -> Option<RuntimeQuota> {
    let creds = read_claude_credentials().await?;
    let response = HTTP_CLIENT
        .get(CLAUDE_OAUTH_USAGE_URL)
        .header(
            reqwest::header::AUTHORIZATION,
            format!("Bearer {}", creds.token),
        )
        .header("anthropic-beta", CLAUDE_OAUTH_BETA_HEADER)
        .header(reqwest::header::USER_AGENT, CLAUDE_USER_AGENT)
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        tracing::debug!(
            status = %response.status(),
            "Claude OAuth usage probe returned non-success status"
        );
        return None;
    }
    let body: Value = response.json().await.ok()?;
    parse_claude_usage_response(&body, creds.plan, Utc::now())
}

/// L1 exact quota for Claude Code via local OAuth credentials + cached Anthropic usage API.
pub async fn claude_quota() -> Option<RuntimeQuota> {
    let now = Utc::now();
    {
        let cache = CLAUDE_QUOTA_CACHE.read().await;
        if let Some(entry) = cache.as_ref()
            && (now - entry.fetched_at).num_seconds() < entry.ttl_secs
        {
            return entry.value.clone();
        }
    }

    let fetched = fetch_claude_quota_uncached().await;
    let ttl_secs = if fetched.is_some() {
        CLAUDE_SUCCESS_CACHE_SECS
    } else {
        CLAUDE_FAILURE_BACKOFF_SECS
    };
    let mut cache = CLAUDE_QUOTA_CACHE.write().await;
    *cache = Some(ClaudeQuotaCacheEntry {
        fetched_at: Utc::now(),
        ttl_secs,
        value: fetched.clone(),
    });
    fetched
}

fn learned_or_cooldown_quota(row: &RuntimeQuotaState, now: DateTime<Utc>) -> Option<RuntimeQuota> {
    let now_unix = now.timestamp();
    let cooldown_until = parse_rfc3339_utc(row.cooldown_until.as_deref())
        .map(|dt| dt.timestamp())
        .filter(|&ts| ts > now_unix);
    let in_cooldown = cooldown_until.is_some();

    let window_mins = row.window_minutes.max(1);
    let window_start = parse_rfc3339_utc(Some(&row.window_started_at));
    let window_expired =
        window_start.is_some_and(|start| now - start >= chrono::Duration::minutes(window_mins));

    let has_learned = row.sample_count > 0
        && (row.learned_token_limit.is_some() || row.learned_turn_limit.is_some());

    if has_learned {
        let token_ratio = if window_expired {
            0.0
        } else {
            row.learned_token_limit
                .filter(|&lim| lim > 0.0)
                .map(|lim| row.window_tokens as f64 / lim)
                .unwrap_or(0.0)
        };
        let turn_ratio = if window_expired {
            0.0
        } else {
            row.learned_turn_limit
                .filter(|&lim| lim > 0.0)
                .map(|lim| row.window_turns as f64 / lim)
                .unwrap_or(0.0)
        };
        let used_percent = (token_ratio.max(turn_ratio) * 100.0).clamp(0.0, 100.0);
        let resets_at = cooldown_until.or_else(|| {
            if window_expired {
                None
            } else {
                window_start
                    .map(|start| (start + chrono::Duration::minutes(window_mins)).timestamp())
            }
        });
        let primary = Some(QuotaWindow {
            used_percent,
            window_minutes: window_mins,
            resets_at,
        });
        let severity_percent = compute_severity(
            primary.as_ref(),
            None,
            in_cooldown,
            cooldown_until,
            now_unix,
        );
        return Some(RuntimeQuota {
            group_fallback: false,
            scope_key: row.scope_key.clone(),
            runner: row.runner.clone(),
            model_name: row.model_name.clone(),
            source: QuotaSource::Learned,
            plan: None,
            primary,
            secondary: None,
            limit_reached: in_cooldown,
            learned_samples: u32::try_from(row.sample_count.max(0)).unwrap_or(u32::MAX),
            cooldown_until,
            last_hit_kind: if in_cooldown {
                row.last_hit_kind.clone()
            } else {
                None
            },
            severity_percent,
            observed_at: Some(row.updated_at.clone()),
        });
    }

    if in_cooldown {
        return Some(RuntimeQuota {
            group_fallback: false,
            scope_key: row.scope_key.clone(),
            runner: row.runner.clone(),
            model_name: row.model_name.clone(),
            source: QuotaSource::ObservedCooldown,
            plan: None,
            primary: None,
            secondary: None,
            limit_reached: true,
            learned_samples: 0,
            cooldown_until,
            last_hit_kind: row.last_hit_kind.clone(),
            severity_percent: 100.0,
            observed_at: row
                .last_hit_at
                .clone()
                .or_else(|| Some(row.updated_at.clone())),
        });
    }

    None
}

/// Merge L1 exact quotas with L2 cooldowns and L3 self-learned envelopes from SQLite,
/// sorted with most constrained / cooling-down entries first.
pub fn merge_quotas(
    mut exact: Vec<RuntimeQuota>,
    states: &[RuntimeQuotaState],
    now: DateTime<Utc>,
) -> Vec<RuntimeQuota> {
    let now_unix = now.timestamp();
    let mut merged: Vec<RuntimeQuota> = Vec::new();

    for q in &mut exact {
        // The entry's own row and the runner-wide row both apply, so a
        // runner-wide cooldown reaches every exact entry of that runner.
        let own = states.iter().find(|row| row.scope_key == q.scope_key);
        let runner_wide = states
            .iter()
            .find(|row| row.runner == q.runner && row.model_name.is_none());
        for row in own.into_iter().chain(runner_wide) {
            let cooldown_until = parse_rfc3339_utc(row.cooldown_until.as_deref())
                .map(|dt| dt.timestamp())
                .filter(|&ts| ts > now_unix);
            if let Some(until) = cooldown_until
                && q.cooldown_until.is_none_or(|current| until > current)
            {
                q.cooldown_until = Some(until);
                q.limit_reached = true;
                q.last_hit_kind = row.last_hit_kind.clone();
            }
        }
        if let Some(row) = own.or(runner_wide) {
            q.learned_samples = u32::try_from(row.sample_count.max(0)).unwrap_or(u32::MAX);
        }
        q.severity_percent = compute_severity(
            q.primary.as_ref(),
            q.secondary.as_ref(),
            q.limit_reached,
            q.cooldown_until,
            now_unix,
        );
    }
    merged.extend(exact);

    for row in states {
        let already_exact = merged.iter().any(|q| q.scope_key == row.scope_key);
        if already_exact {
            continue;
        }
        if let Some(extra) = learned_or_cooldown_quota(row, now) {
            merged.push(extra);
        }
    }

    merged.sort_by(|a, b| {
        let a_blocked = a.limit_reached || a.cooldown_until.is_some_and(|u| u > now_unix);
        let b_blocked = b.limit_reached || b.cooldown_until.is_some_and(|u| u > now_unix);
        b_blocked
            .cmp(&a_blocked)
            .then_with(|| {
                b.severity_percent
                    .partial_cmp(&a.severity_percent)
                    .unwrap_or(Ordering::Equal)
            })
            .then_with(|| a.runner.cmp(&b.runner))
            .then_with(|| a.scope_key.cmp(&b.scope_key))
    });

    merged
}

const FIVE_HOUR_MINUTES: i64 = 300;
const WEEK_MINUTES: i64 = 10_080;

// ---------------------------------------------------------------------------
// Antigravity: `agy usage --json`
// ---------------------------------------------------------------------------

const AGY_USAGE_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, PartialEq)]
struct AgyQuotaGroup {
    name: String,
    five_hour: Option<QuotaWindow>,
    weekly: Option<QuotaWindow>,
}

/// Last `agy usage` result. It is fetched once, then again only after an
/// Antigravity run finishes or the user asks for a refresh, so idle polling
/// never starts `agy`.
#[derive(Default)]
struct AgyUsageCache {
    groups: Option<Vec<AgyQuotaGroup>>,
    /// When `groups` was read from `agy`.
    fetched_at: Option<DateTime<Utc>>,
    attempted: bool,
    stale: bool,
    /// A fetch is running; others keep serving the cached numbers.
    in_flight: bool,
}

#[derive(Debug, Clone)]
struct AgyUsageSnapshot {
    groups: Vec<AgyQuotaGroup>,
    fetched_at: DateTime<Utc>,
}

static AGY_USAGE: LazyLock<Mutex<AgyUsageCache>> =
    LazyLock::new(|| Mutex::new(AgyUsageCache::default()));

/// Ask for fresh Antigravity numbers on the next quota read (after a run).
pub fn mark_agy_usage_stale() {
    AGY_USAGE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .stale = true;
}

/// Parse `agy usage --json`: `command.data.groups[].buckets[]` with `window`
/// (`5h` or `weekly`), `remaining_fraction` and `reset_time`.
fn parse_agy_usage(text: &str) -> Option<Vec<AgyQuotaGroup>> {
    let value: Value = serde_json::from_str(text).ok()?;
    let groups = value.pointer("/command/data/groups")?.as_array()?;
    let parsed: Vec<AgyQuotaGroup> = groups
        .iter()
        .filter_map(|group| {
            let name = group.get("name")?.as_str()?.to_string();
            let mut five_hour = None;
            let mut weekly = None;
            for bucket in group.get("buckets")?.as_array()? {
                let Some(remaining) = bucket.get("remaining_fraction").and_then(Value::as_f64)
                else {
                    continue;
                };
                let resets_at = bucket
                    .get("reset_time")
                    .and_then(Value::as_str)
                    .filter(|text| !text.is_empty())
                    .and_then(|text| DateTime::parse_from_rfc3339(text).ok())
                    .map(|time| time.timestamp());
                let used_percent = ((1.0 - remaining) * 100.0).clamp(0.0, 100.0);
                match bucket.get("window").and_then(Value::as_str) {
                    Some("5h") => {
                        five_hour = Some(QuotaWindow {
                            used_percent,
                            window_minutes: FIVE_HOUR_MINUTES,
                            resets_at,
                        });
                    }
                    Some("weekly") => {
                        weekly = Some(QuotaWindow {
                            used_percent,
                            window_minutes: WEEK_MINUTES,
                            resets_at,
                        });
                    }
                    _ => {}
                }
            }
            (five_hour.is_some() || weekly.is_some()).then_some(AgyQuotaGroup {
                name,
                five_hour,
                weekly,
            })
        })
        .collect();
    (!parsed.is_empty()).then_some(parsed)
}

fn agy_executable() -> Option<PathBuf> {
    utils::shell::resolve_executable_path_blocking("agy").or_else(|| {
        dirs::home_dir()
            .map(|home| home.join(".local").join("bin").join("agy"))
            .filter(|path| path.is_file())
    })
}

fn run_agy_usage() -> Option<Vec<AgyQuotaGroup>> {
    let program = agy_executable()?;
    let mut child = std::process::Command::new(program)
        .args(["usage", "--json"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    // Drain stdout while waiting, so a large output cannot fill the pipe and
    // stall the child until the timeout.
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        stdout.read_to_string(&mut text).ok().map(|_| text)
    });
    let started = Instant::now();
    let succeeded = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Err(_) => break false,
            Ok(None) if started.elapsed() >= AGY_USAGE_TIMEOUT => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
        }
    };
    let text = reader.join().ok().flatten()?;
    if !succeeded {
        return None;
    }
    parse_agy_usage(&text)
}

fn agy_usage_cache() -> std::sync::MutexGuard<'static, AgyUsageCache> {
    AGY_USAGE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Antigravity quota groups: cached, refreshed only when marked stale. `agy`
/// runs without holding the cache lock, and a failed refresh keeps the
/// previous numbers.
fn agy_quota_groups() -> Option<AgyUsageSnapshot> {
    let should_fetch = {
        let mut cache = agy_usage_cache();
        let due = (!cache.attempted || cache.stale) && !cache.in_flight;
        if due {
            cache.in_flight = true;
            cache.stale = false;
        }
        due
    };
    if should_fetch {
        let groups = run_agy_usage();
        let mut cache = agy_usage_cache();
        if let Some(groups) = groups {
            cache.groups = Some(groups);
            cache.fetched_at = Some(Utc::now());
        }
        cache.attempted = true;
        cache.in_flight = false;
    }
    let cache = agy_usage_cache();
    Some(AgyUsageSnapshot {
        groups: cache.groups.clone()?,
        fetched_at: cache.fetched_at?,
    })
}

/// The quota group an Antigravity model draws from: Claude and GPT models
/// share one group, everything else (Gemini) the other.
fn agy_group_for_model<'a>(
    groups: &'a [AgyQuotaGroup],
    model: Option<&str>,
) -> Option<&'a AgyQuotaGroup> {
    let model = model.unwrap_or_default().to_ascii_lowercase();
    let wants_partner = ["claude", "gpt", "openai"]
        .iter()
        .any(|family| model.contains(family));
    let matches = |group: &&AgyQuotaGroup| {
        let name = group.name.to_ascii_lowercase();
        if wants_partner {
            name.contains("claude") || name.contains("gpt")
        } else {
            name.contains("gemini")
        }
    };
    groups.iter().find(matches).or_else(|| groups.first())
}

/// A window counts as exhausted only until it resets.
fn window_exhausted(window: Option<&QuotaWindow>, now_unix: i64) -> bool {
    window.is_some_and(|window| {
        window.used_percent >= 100.0 && window.resets_at.is_none_or(|at| at > now_unix)
    })
}

/// One runner-level entry for the default (Gemini) group, plus one per model
/// whose group differs from it; models in the default group fall back to the
/// runner-level entry, so the overview shows no duplicate cards. The
/// runner-level entry is marked `group_fallback`, so failover never applies
/// the Gemini limit to a model that has its own group's entry.
fn agy_quotas_from(
    groups: &[AgyQuotaGroup],
    models: &[String],
    fetched_at: DateTime<Utc>,
    now_unix: i64,
) -> Vec<RuntimeQuota> {
    let default_group = agy_group_for_model(groups, None);
    let quota = |model: Option<&str>, group: &AgyQuotaGroup| {
        let limit_reached = window_exhausted(group.five_hour.as_ref(), now_unix)
            || window_exhausted(group.weekly.as_ref(), now_unix);
        let severity_percent = compute_severity(
            group.five_hour.as_ref(),
            group.weekly.as_ref(),
            limit_reached,
            None,
            now_unix,
        );
        RuntimeQuota {
            scope_key: scope_key("ANTIGRAVITY", model),
            runner: "ANTIGRAVITY".to_string(),
            model_name: model.map(str::to_string),
            source: QuotaSource::ExactLocal,
            plan: Some(group.name.clone()),
            primary: group.five_hour.clone(),
            secondary: group.weekly.clone(),
            limit_reached,
            learned_samples: 0,
            cooldown_until: None,
            last_hit_kind: None,
            severity_percent,
            observed_at: Some(fetched_at.to_rfc3339()),
            group_fallback: model.is_none(),
        }
    };
    let mut quotas: Vec<RuntimeQuota> = default_group
        .map(|group| quota(None, group))
        .into_iter()
        .collect();
    for model in models {
        if let Some(group) = agy_group_for_model(groups, Some(model))
            && default_group != Some(group)
            && !quotas
                .iter()
                .any(|q| q.model_name.as_deref() == Some(model.as_str()))
        {
            quotas.push(quota(Some(model), group));
        }
    }
    quotas
}

pub fn agy_quotas(models: &[String]) -> Vec<RuntimeQuota> {
    agy_quota_groups()
        .map(|snapshot| {
            agy_quotas_from(
                &snapshot.groups,
                models,
                snapshot.fetched_at,
                Utc::now().timestamp(),
            )
        })
        .unwrap_or_default()
}

/// Models Antigravity can run for members, so each gets its own group's
/// quota: base Antigravity agents, members whose runner override is
/// Antigravity, and Antigravity targets in members' failover chains.
async fn antigravity_models(pool: &SqlitePool) -> Vec<String> {
    sqlx::query_scalar::<_, String>(
        r#"WITH configs AS (
               SELECT a.runner_type AS base_runner,
                      CASE WHEN json_valid(sa.execution_config)
                           THEN sa.execution_config ELSE '{}' END AS config
               FROM chat_session_agents sa
               JOIN chat_agents a ON a.id = sa.agent_id
           )
           SELECT DISTINCT model FROM (
               SELECT json_extract(config, '$.model_name') AS model
               FROM configs
               WHERE COALESCE(json_extract(config, '$.runner_type'), base_runner) = 'ANTIGRAVITY'
               UNION
               SELECT json_extract(target.value, '$.model_name') AS model
               FROM configs, json_each(configs.config, '$.failover.chain') AS target
               WHERE json_extract(target.value, '$.runner_type') = 'ANTIGRAVITY'
               UNION
               SELECT model_name AS model FROM chat_agents WHERE runner_type = 'ANTIGRAVITY'
           )
           WHERE model IS NOT NULL AND TRIM(model) != ''"#,
    )
    .fetch_all(pool)
    .await
    .unwrap_or_default()
}

/// Every runtime whose quota can be read locally (synchronous fallback).
pub fn all_quotas() -> Vec<RuntimeQuota> {
    codex_quota().into_iter().collect()
}

/// Full three-tier quota snapshot: exact numbers for Codex, Claude Code and
/// Antigravity (L1) plus all learned/cooldown scopes (L2/L3).
pub async fn all_quotas_with_db(pool: &SqlitePool) -> Vec<RuntimeQuota> {
    let models = antigravity_models(pool).await;
    let (codex_res, claude_res, agy_res, db_rows) = tokio::join!(
        tokio::task::spawn_blocking(codex_quota),
        claude_quota(),
        tokio::task::spawn_blocking(move || agy_quotas(&models)),
        RuntimeQuotaState::find_all(pool),
    );

    let mut exact = Vec::new();
    exact.extend(codex_res.ok().flatten());
    exact.extend(claude_res);
    exact.extend(agy_res.unwrap_or_default());
    let states = db_rows.unwrap_or_default();
    merge_quotas(exact, &states, Utc::now())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agy_usage_reader_handles_large_output_without_stalling() {
        // `sh -c` stands in for agy: it prints far more than a pipe buffer holds.
        let mut child = std::process::Command::new("sh")
            .args(["-c", "head -c 300000 /dev/zero | tr '\\\\0' 'x'"])
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdout = child.stdout.take().unwrap();
        let reader = std::thread::spawn(move || {
            let mut text = String::new();
            stdout.read_to_string(&mut text).map(|_| text.len())
        });
        let started = Instant::now();
        while child.try_wait().unwrap().is_none() {
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "child stalled on a full pipe"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(reader.join().unwrap().unwrap(), 300_000);
    }

    #[test]
    fn parses_agy_usage_and_picks_the_group_for_each_model() {
        let text = r#"{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[
            {"name":"Gemini Models","buckets":[
                {"id":"gemini-weekly","window":"weekly","remaining_fraction":0.55,"reset_time":"2026-12-15T01:24:37Z"},
                {"id":"gemini-5h","window":"5h","remaining_fraction":0.79,"reset_time":"2026-12-11T11:01:40Z"}]},
            {"name":"Claude and GPT models","buckets":[
                {"id":"partner-weekly","window":"weekly","remaining_fraction":1,"reset_time":""},
                {"id":"partner-5h","window":"5h","remaining_fraction":1}]}]}}}"#;
        let groups = parse_agy_usage(text).unwrap();
        assert_eq!(groups.len(), 2);
        let gemini = &groups[0];
        assert!((gemini.five_hour.as_ref().unwrap().used_percent - 21.0).abs() < 1e-6);
        assert!((gemini.weekly.as_ref().unwrap().used_percent - 45.0).abs() < 1e-6);
        assert_eq!(groups[1].weekly.as_ref().unwrap().resets_at, None);

        let fetched_at = DateTime::parse_from_rfc3339("2026-12-11T07:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let models = vec![
            "gemini-4-neon".to_string(),
            "claude-opus-5-5".to_string(),
            "claude-opus-5-5".to_string(),
        ];
        let quotas = agy_quotas_from(&groups, &models, fetched_at, 1_796_970_000);
        // Gemini models use the runner-level card; no duplicates.
        assert_eq!(quotas.len(), 2);
        assert_eq!(quotas[0].scope_key, "ANTIGRAVITY");
        assert_eq!(quotas[0].model_name, None);
        assert_eq!(quotas[0].plan.as_deref(), Some("Gemini Models"));
        assert_eq!(
            quotas[0].observed_at.as_deref(),
            Some("2026-12-11T07:00:00+00:00")
        );
        assert!(!quotas[0].limit_reached);
        assert_eq!(quotas[1].model_name.as_deref(), Some("claude-opus-5-5"));
        assert_eq!(quotas[1].plan.as_deref(), Some("Claude and GPT models"));
        assert_eq!(quotas[1].primary.as_ref().unwrap().used_percent, 0.0);

        // An exhausted window marks the limit as reached until it resets.
        let mut exhausted = groups.clone();
        exhausted[0].five_hour.as_mut().unwrap().used_percent = 100.0;
        exhausted[0].five_hour.as_mut().unwrap().resets_at = Some(1_796_980_000);
        let quotas = agy_quotas_from(&exhausted, &[], fetched_at, 1_796_970_000);
        assert!(quotas[0].limit_reached);
        let quotas = agy_quotas_from(&exhausted, &[], fetched_at, 1_796_990_000);
        assert!(!quotas[0].limit_reached);

        assert!(parse_agy_usage(r#"{"status":"ERROR"}"#).is_none());
        assert!(parse_agy_usage("not json").is_none());
    }

    #[test]
    fn only_the_runner_level_agy_card_is_a_group_fallback() {
        let text = r#"{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[
            {"name":"Gemini Models","buckets":[{"id":"g5","window":"5h","remaining_fraction":0}]},
            {"name":"Claude and GPT models","buckets":[{"id":"p5","window":"5h","remaining_fraction":1}]}]}}}"#;
        let groups = parse_agy_usage(text).unwrap();
        let quotas = agy_quotas_from(
            &groups,
            &["claude-opus-5-5".to_string()],
            Utc::now(),
            1_796_970_000,
        );
        assert!(quotas[0].group_fallback && quotas[0].limit_reached);
        assert!(!quotas[1].group_fallback && !quotas[1].limit_reached);
    }

    #[tokio::test]
    async fn antigravity_models_include_overrides_and_failover_targets() {
        let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
        for statement in [
            "CREATE TABLE chat_agents (id INTEGER PRIMARY KEY, runner_type TEXT NOT NULL, model_name TEXT)",
            "CREATE TABLE chat_session_agents (agent_id INTEGER NOT NULL, execution_config TEXT NOT NULL DEFAULT '{}')",
            "INSERT INTO chat_agents VALUES (1, 'ANTIGRAVITY', 'gemini-4-neon'), (2, 'CODEX', 'gpt-5'), (3, 'CODEX', NULL)",
            r#"INSERT INTO chat_session_agents VALUES
                (1, '{"model_name":"gemini-4-flash"}'),
                (2, '{"runner_type":"ANTIGRAVITY","model_name":"claude-sonnet-5-5"}'),
                (2, '{"failover":{"chain":[{"runner_type":"ANTIGRAVITY","model_name":"claude-opus-5-5"},{"runner_type":"CLAUDE_CODE","model_name":"claude-haiku-5-5"}]}}'),
                (3, '{"model_name":"gpt-5-mini"}'),
                (3, 'not json')"#,
        ] {
            sqlx::query(statement).execute(&pool).await.unwrap();
        }
        let mut models = antigravity_models(&pool).await;
        models.sort();
        assert_eq!(
            models,
            [
                "claude-opus-5-5",
                "claude-sonnet-5-5",
                "gemini-4-flash",
                "gemini-4-neon"
            ]
        );
    }

    #[test]
    fn runner_wide_cooldown_reaches_model_entries() {
        let now = DateTime::parse_from_rfc3339("2026-12-04T20:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let exact = |model: Option<&str>| RuntimeQuota {
            scope_key: scope_key("ANTIGRAVITY", model),
            runner: "ANTIGRAVITY".to_string(),
            model_name: model.map(str::to_string),
            source: QuotaSource::ExactLocal,
            plan: None,
            primary: None,
            secondary: None,
            limit_reached: false,
            learned_samples: 0,
            cooldown_until: None,
            last_hit_kind: None,
            severity_percent: 0.0,
            observed_at: None,
            group_fallback: model.is_none(),
        };
        let row = |model: Option<&str>, cooldown: Option<String>, samples: i64| RuntimeQuotaState {
            scope_key: scope_key("ANTIGRAVITY", model),
            runner: "ANTIGRAVITY".to_string(),
            model_name: model.map(str::to_string),
            window_minutes: 300,
            window_started_at: now.to_rfc3339(),
            window_tokens: 0,
            window_turns: 0,
            learned_token_limit: None,
            learned_turn_limit: None,
            sample_count: samples,
            cooldown_until: cooldown,
            consecutive_hits: 0,
            last_hit_kind: Some("rate_limit".to_string()),
            last_hit_message: None,
            last_hit_at: None,
            updated_at: now.to_rfc3339(),
        };
        let until = now + chrono::Duration::minutes(30);
        // The model's own row comes first and has no cooldown; the
        // runner-wide row's cooldown must still reach the model entry.
        let states = vec![
            row(Some("claude-opus-5-5"), None, 3),
            row(None, Some(until.to_rfc3339()), 1),
        ];
        let merged = merge_quotas(
            vec![exact(None), exact(Some("claude-opus-5-5"))],
            &states,
            now,
        );
        let model = merged
            .iter()
            .find(|q| q.model_name.as_deref() == Some("claude-opus-5-5"))
            .unwrap();
        assert!(model.limit_reached);
        assert_eq!(model.cooldown_until, Some(until.timestamp()));
        assert_eq!(model.learned_samples, 3);
    }

    #[test]
    fn reads_the_newest_rate_limit_record() {
        let log = r#"{"timestamp":"2026-11-27T08:00:00Z","type":"event_msg","payload":{"type":"token_count","rate_limits":{"primary":{"used_percent":12.0,"window_minutes":300,"resets_at":100},"secondary":null,"plan_type":"plus","rate_limit_reached_type":null}}}
{"timestamp":"2026-11-27T09:00:00Z","type":"event_msg","payload":{"type":"agent_message"}}
{"timestamp":"2026-11-27T09:30:00Z","type":"event_msg","payload":{"type":"token_count","rate_limits":{"primary":{"used_percent":41.0,"window_minutes":300,"resets_at":200},"secondary":{"used_percent":6.0,"window_minutes":10080,"resets_at":300},"plan_type":"plus","rate_limit_reached_type":null}}}
"#;
        let quota = parse_codex_log(log).unwrap();
        assert_eq!(quota.scope_key, "CODEX");
        assert_eq!(quota.source, QuotaSource::ExactLocal);
        assert_eq!(quota.plan.as_deref(), Some("plus"));
        assert_eq!(quota.primary.unwrap().used_percent, 41.0);
        assert_eq!(quota.secondary.unwrap().window_minutes, 10080);
        assert!(!quota.limit_reached);
        assert_eq!(quota.observed_at.as_deref(), Some("2026-11-27T09:30:00Z"));
    }

    #[test]
    fn finds_logs_newest_day_first() {
        let tmp = tempfile::tempdir().unwrap();
        for day in ["2026/11/26", "2026/11/27"] {
            let dir = tmp.path().join(day);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("a.jsonl"), "{}\n").unwrap();
        }
        let logs = newest_logs(tmp.path(), 1);
        assert!(logs[0].to_string_lossy().contains("2026/11/27"));
        assert!(parse_codex_log("{}\nnot json\n").is_none());
    }

    #[test]
    fn parses_claude_credentials_and_usage_response() {
        let creds = parse_claude_credentials_json(
            r#"{"claudeAiOauth":{"accessToken":"tok-123","subscriptionType":"max","rateLimitTier":"default_claude_max_20x"}}"#,
        )
        .unwrap();
        assert_eq!(creds.token, "tok-123");
        assert_eq!(creds.plan.as_deref(), Some("max_20x"));

        let now = DateTime::parse_from_rfc3339("2026-12-04T20:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let usage = serde_json::json!({
            "five_hour": { "utilization": 82.5, "resets_at": "2026-12-04T23:00:00Z" },
            "seven_day": { "used_percentage": 35.0, "resets_at": 1765000000 }
        });
        let quota = parse_claude_usage_response(&usage, creds.plan, now).unwrap();
        assert_eq!(quota.runner, "CLAUDE_CODE");
        assert_eq!(quota.source, QuotaSource::ExactApi);
        assert_eq!(quota.plan.as_deref(), Some("max_20x"));
        assert_eq!(quota.primary.as_ref().unwrap().used_percent, 82.5);
        assert_eq!(quota.secondary.as_ref().unwrap().used_percent, 35.0);
        assert_eq!(quota.severity_percent, 82.5);
        assert!(!quota.limit_reached);
    }

    #[test]
    fn merges_learned_and_cooldown_entries_sorted_by_severity() {
        let now = DateTime::parse_from_rfc3339("2026-12-04T20:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let exact = vec![RuntimeQuota {
            group_fallback: false,
            scope_key: "CODEX".to_string(),
            runner: "CODEX".to_string(),
            model_name: None,
            source: QuotaSource::ExactLocal,
            plan: Some("plus".to_string()),
            primary: Some(QuotaWindow {
                used_percent: 30.0,
                window_minutes: 300,
                resets_at: Some(now.timestamp() + 3600),
            }),
            secondary: None,
            limit_reached: false,
            learned_samples: 0,
            cooldown_until: None,
            last_hit_kind: None,
            severity_percent: 30.0,
            observed_at: None,
        }];
        let states = vec![
            RuntimeQuotaState {
                scope_key: "KIMI::kimi-k2".to_string(),
                runner: "KIMI".to_string(),
                model_name: Some("kimi-k2".to_string()),
                window_minutes: 300,
                window_started_at: (now - chrono::Duration::minutes(20)).to_rfc3339(),
                window_tokens: 8_000,
                window_turns: 4,
                learned_token_limit: Some(10_000.0),
                learned_turn_limit: Some(10.0),
                sample_count: 2,
                cooldown_until: None,
                consecutive_hits: 0,
                last_hit_kind: None,
                last_hit_message: None,
                last_hit_at: None,
                updated_at: now.to_rfc3339(),
            },
            RuntimeQuotaState {
                scope_key: "GEMINI".to_string(),
                runner: "GEMINI".to_string(),
                model_name: None,
                window_minutes: 300,
                window_started_at: now.to_rfc3339(),
                window_tokens: 0,
                window_turns: 1,
                learned_token_limit: None,
                learned_turn_limit: None,
                sample_count: 0,
                cooldown_until: Some((now + chrono::Duration::minutes(10)).to_rfc3339()),
                consecutive_hits: 1,
                last_hit_kind: Some("soft_rate_limit".to_string()),
                last_hit_message: Some("429".to_string()),
                last_hit_at: Some(now.to_rfc3339()),
                updated_at: now.to_rfc3339(),
            },
        ];

        let merged = merge_quotas(exact, &states, now);
        assert_eq!(merged.len(), 3);
        assert_eq!(merged[0].scope_key, "GEMINI");
        assert_eq!(merged[0].source, QuotaSource::ObservedCooldown);
        assert_eq!(merged[0].severity_percent, 100.0);

        assert_eq!(merged[1].scope_key, "KIMI::kimi-k2");
        assert_eq!(merged[1].source, QuotaSource::Learned);
        assert!((merged[1].severity_percent - 80.0).abs() < 1e-6);

        assert_eq!(merged[2].scope_key, "CODEX");
    }
}
