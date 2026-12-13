//! Subscription quota and adaptive rate-limit tracking across all agent CLIs.
//!
//! Three-tier architecture:
//! - L1 (Exact): zero-token local sources. Codex: its session logs. Claude
//!   Code: the `rate_limit_event` lines it prints in stream-json mode while
//!   OneBrain runs it (its subscription OAuth token is never read). Antigravity:
//!   `agy usage --json`, which uses agy's own sign-in.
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
use ts_rs::TS;

/// Only the end of a log is read; the newest record is always there.
const TAIL_BYTES: u64 = 512 * 1024;
const FILES_TO_CHECK: usize = 6;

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
// Claude Code: `rate_limit_event` from its own stream-json output
// ---------------------------------------------------------------------------

const CLAUDE_RATE_LIMITS_FILE: &str = "claude_rate_limits.json";

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
struct ObservedWindow {
    used_percent: f64,
    resets_at: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct ClaudeRateLimits {
    five_hour: Option<ObservedWindow>,
    seven_day: Option<ObservedWindow>,
    limit_reached: bool,
    /// When the window that rejected requests resets. The rejection ends then,
    /// even if another window is still open. `None` for files written before
    /// this was recorded, or when the event did not say which window it was.
    #[serde(default)]
    limit_resets_at: Option<i64>,
    observed_at: Option<String>,
}

/// `None` until loaded from disk on first use.
static CLAUDE_RATE_LIMITS: LazyLock<Mutex<Option<ClaudeRateLimits>>> =
    LazyLock::new(|| Mutex::new(None));

fn claude_rate_limits_path() -> PathBuf {
    utils::assets::asset_dir().join(CLAUDE_RATE_LIMITS_FILE)
}

fn observed_window(value: &Value) -> Option<ObservedWindow> {
    let utilization = value.get("utilization")?.as_f64()?;
    Some(ObservedWindow {
        used_percent: (utilization * 100.0).clamp(0.0, 100.0),
        resets_at: value.get("resetsAt").and_then(Value::as_i64),
    })
}

/// Parse one stream-json line printed by Claude Code, such as
/// `{"type":"rate_limit_event","rate_limit_info":{"status":"allowed",
/// "unifiedWindows":{"five_hour":{"utilization":0.06,"resetsAt":...}}}}`.
fn parse_claude_rate_limit_line(line: &str, now: DateTime<Utc>) -> Option<ClaudeRateLimits> {
    if !line.contains("rate_limit_event") {
        return None;
    }
    let value: Value = serde_json::from_str(line).ok()?;
    if value.get("type").and_then(Value::as_str) != Some("rate_limit_event") {
        return None;
    }
    let info = value.get("rate_limit_info")?;
    let windows = info.get("unifiedWindows");
    let five_hour = windows
        .and_then(|windows| windows.get("five_hour"))
        .and_then(observed_window);
    let seven_day = windows
        .and_then(|windows| windows.get("seven_day"))
        .and_then(observed_window);
    if five_hour.is_none() && seven_day.is_none() {
        return None;
    }
    let rejected = |value: Option<&Value>| {
        value
            .and_then(|value| value.get("status"))
            .and_then(Value::as_str)
            == Some("rejected")
    };
    let five_rejected = rejected(windows.and_then(|windows| windows.get("five_hour")));
    let seven_rejected = rejected(windows.and_then(|windows| windows.get("seven_day")));
    let limit_reached = rejected(Some(info)) || five_rejected || seven_rejected;
    // The rejecting window: a window marked rejected, else the one the event
    // names in `rateLimitType`, else the event's own `resetsAt`.
    let named = match info.get("rateLimitType").and_then(Value::as_str) {
        Some("five_hour") => five_hour,
        Some("seven_day") => seven_day,
        _ => None,
    };
    let limit_resets_at = if !limit_reached {
        None
    } else if five_rejected || seven_rejected {
        // Both rejected: blocked until the later of the two resets.
        [
            five_rejected.then_some(five_hour),
            seven_rejected.then_some(seven_day),
        ]
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|window| window.resets_at)
        .max()
    } else {
        named
            .and_then(|window| window.resets_at)
            .or_else(|| info.get("resetsAt").and_then(Value::as_i64))
    };
    Some(ClaudeRateLimits {
        five_hour,
        seven_day,
        limit_reached,
        limit_resets_at,
        observed_at: Some(now.to_rfc3339()),
    })
}

/// A newer window (later reset) or higher usage in the same window wins, so
/// replaying an old run's output can never overwrite fresher numbers.
fn newer_window(
    old: Option<ObservedWindow>,
    new: Option<ObservedWindow>,
) -> (Option<ObservedWindow>, bool) {
    match (old, new) {
        (old, None) => (old, false),
        (None, new) => (new, true),
        (Some(old), Some(new)) => {
            let newer = new.resets_at > old.resets_at
                || (new.resets_at == old.resets_at && new.used_percent >= old.used_percent);
            if newer {
                (Some(new), new != old)
            } else {
                (Some(old), false)
            }
        }
    }
}

/// Fold a new event into the stored limits. Returns `None` when nothing the
/// user can see changes, so repeated identical events never rewrite the file.
/// The rejection flag only follows an event whose windows are current.
fn merge_claude_rate_limits(
    old: &ClaudeRateLimits,
    new: ClaudeRateLimits,
) -> Option<ClaudeRateLimits> {
    let (five_hour, five_changed) = newer_window(old.five_hour, new.five_hour);
    let (seven_day, seven_changed) = newer_window(old.seven_day, new.seven_day);
    let windows_changed = five_changed || seven_changed;
    let is_current = |stored: Option<ObservedWindow>, seen: Option<ObservedWindow>| {
        seen.is_none() || stored == seen
    };
    let event_is_current =
        is_current(five_hour, new.five_hour) && is_current(seven_day, new.seven_day);
    let limit_changed = event_is_current
        && (new.limit_reached, new.limit_resets_at) != (old.limit_reached, old.limit_resets_at);
    if !windows_changed && !limit_changed {
        return None;
    }
    Some(ClaudeRateLimits {
        five_hour,
        seven_day,
        limit_reached: if event_is_current {
            new.limit_reached
        } else {
            old.limit_reached
        },
        limit_resets_at: if event_is_current {
            new.limit_resets_at
        } else {
            old.limit_resets_at
        },
        observed_at: new.observed_at,
    })
}

fn load_claude_rate_limits(path: &Path) -> ClaudeRateLimits {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Record Claude Code's rate limits from one line of agent stdout. Lines from
/// other agents, and lines without rate limits, are ignored cheaply.
pub fn observe_agent_stdout_line(line: &str) {
    let Some(observed) = parse_claude_rate_limit_line(line, Utc::now()) else {
        return;
    };
    let path = claude_rate_limits_path();
    let mut guard = CLAUDE_RATE_LIMITS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let current = guard.get_or_insert_with(|| load_claude_rate_limits(&path));
    if let Some(merged) = merge_claude_rate_limits(current, observed) {
        *current = merged;
        if let Ok(text) = serde_json::to_string(current)
            && let Err(error) = std::fs::write(&path, text)
        {
            tracing::debug!(%error, "failed to persist Claude rate limits");
        }
    }
}

fn claude_quota_from(limits: &ClaudeRateLimits, now_unix: i64) -> Option<RuntimeQuota> {
    let to_window = |window: Option<ObservedWindow>, minutes: i64| {
        window.map(|window| QuotaWindow {
            used_percent: window.used_percent,
            window_minutes: minutes,
            resets_at: window.resets_at,
        })
    };
    let primary = to_window(limits.five_hour, FIVE_HOUR_MINUTES);
    let secondary = to_window(limits.seven_day, WEEK_MINUTES);
    if primary.is_none() && secondary.is_none() {
        return None;
    }
    // A rejection only holds until the window it came from resets. Without a
    // recorded window, fall back to holding while any window is still open.
    let limit_reached = limits.limit_reached
        && match limits.limit_resets_at {
            Some(at) => at > now_unix,
            None => [primary.as_ref(), secondary.as_ref()]
                .into_iter()
                .flatten()
                .any(|window| window.resets_at.is_none_or(|at| at > now_unix)),
        };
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
        source: QuotaSource::ExactLocal,
        plan: None,
        primary,
        secondary,
        limit_reached,
        learned_samples: 0,
        cooldown_until: None,
        last_hit_kind: None,
        severity_percent,
        observed_at: limits.observed_at.clone(),
    })
}

pub fn claude_quota() -> Option<RuntimeQuota> {
    let path = claude_rate_limits_path();
    let mut guard = CLAUDE_RATE_LIMITS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let limits = guard.get_or_insert_with(|| load_claude_rate_limits(&path));
    claude_quota_from(limits, Utc::now().timestamp())
}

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
    codex_quota().into_iter().chain(claude_quota()).collect()
}

/// Full three-tier quota snapshot: exact numbers for Codex, Claude Code and
/// Antigravity (L1) plus all learned/cooldown scopes (L2/L3).
pub async fn all_quotas_with_db(pool: &SqlitePool) -> Vec<RuntimeQuota> {
    let models = antigravity_models(pool).await;
    let (codex_res, claude_res, agy_res, db_rows) = tokio::join!(
        tokio::task::spawn_blocking(codex_quota),
        tokio::task::spawn_blocking(claude_quota),
        tokio::task::spawn_blocking(move || agy_quotas(&models)),
        RuntimeQuotaState::find_all(pool),
    );

    let mut exact = Vec::new();
    exact.extend(codex_res.ok().flatten());
    exact.extend(claude_res.ok().flatten());
    exact.extend(agy_res.unwrap_or_default());
    let states = db_rows.unwrap_or_default();
    merge_quotas(exact, &states, Utc::now())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_claude_rate_limit_events() {
        let now = Utc::now();
        let line = r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed","resetsAt":1796980800,"rateLimitType":"five_hour","unifiedWindows":{"five_hour":{"utilization":0.06,"resetsAt":1796980800,"status":"allowed"},"seven_day":{"utilization":0.33,"resetsAt":1797372000,"status":"allowed"}}},"uuid":"x"}"#;
        let limits = parse_claude_rate_limit_line(line, now).unwrap();
        assert!((limits.five_hour.unwrap().used_percent - 6.0).abs() < 1e-9);
        assert_eq!(limits.seven_day.unwrap().resets_at, Some(1797372000));
        assert!(!limits.limit_reached);
        assert!(parse_claude_rate_limit_line(r#"{"type":"assistant"}"#, now).is_none());
        assert!(parse_claude_rate_limit_line("not json rate_limit_event", now).is_none());

        let rejected = r#"{"type":"rate_limit_event","rate_limit_info":{"status":"rejected","unifiedWindows":{"five_hour":{"utilization":1.0,"resetsAt":1796980800,"status":"rejected"}}}}"#;
        assert!(
            parse_claude_rate_limit_line(rejected, now)
                .unwrap()
                .limit_reached
        );

        let quota = claude_quota_from(&limits, 1_796_970_000).unwrap();
        assert_eq!(quota.runner, "CLAUDE_CODE");
        assert_eq!(quota.source, QuotaSource::ExactLocal);
        assert_eq!(quota.primary.unwrap().window_minutes, 300);
        assert_eq!(quota.secondary.unwrap().window_minutes, 10_080);
    }

    #[test]
    fn claude_rejection_ends_when_its_own_window_resets() {
        let now = Utc::now();
        // The five-hour window rejects while the weekly window stays open.
        let line = r#"{"type":"rate_limit_event","rate_limit_info":{"status":"rejected","resetsAt":1000,"rateLimitType":"five_hour","unifiedWindows":{"five_hour":{"utilization":1.0,"resetsAt":1000,"status":"rejected"},"seven_day":{"utilization":0.4,"resetsAt":9000,"status":"allowed"}}}}"#;
        let limits = parse_claude_rate_limit_line(line, now).unwrap();
        assert_eq!(limits.limit_resets_at, Some(1000));
        assert!(claude_quota_from(&limits, 999).unwrap().limit_reached);
        assert!(!claude_quota_from(&limits, 1001).unwrap().limit_reached);

        // Only the top-level status says rejected: `rateLimitType` names the window.
        let line = r#"{"type":"rate_limit_event","rate_limit_info":{"status":"rejected","resetsAt":9000,"rateLimitType":"seven_day","unifiedWindows":{"five_hour":{"utilization":0.2,"resetsAt":1000},"seven_day":{"utilization":1.0,"resetsAt":9000}}}}"#;
        let limits = parse_claude_rate_limit_line(line, now).unwrap();
        assert_eq!(limits.limit_resets_at, Some(9000));
        assert!(claude_quota_from(&limits, 1001).unwrap().limit_reached);

        // A file written before the field existed keeps the old behaviour.
        let old: ClaudeRateLimits = serde_json::from_str(
            r#"{"five_hour":{"used_percent":100.0,"resets_at":1000},"seven_day":{"used_percent":40.0,"resets_at":9000},"limit_reached":true,"observed_at":null}"#,
        )
        .unwrap();
        assert_eq!(old.limit_resets_at, None);
        assert!(claude_quota_from(&old, 1001).unwrap().limit_reached);
    }

    #[test]
    fn older_claude_events_never_overwrite_newer_ones() {
        let window = |used: f64, resets: i64| {
            Some(ObservedWindow {
                used_percent: used,
                resets_at: Some(resets),
            })
        };
        let limits = |five, seven| ClaudeRateLimits {
            five_hour: five,
            seven_day: seven,
            limit_reached: false,
            limit_resets_at: None,
            observed_at: None,
        };
        let current = limits(window(40.0, 200), window(30.0, 900));

        // Same window, lower usage: an older event replayed from history.
        assert!(
            merge_claude_rate_limits(&current, limits(window(20.0, 200), window(25.0, 900)))
                .is_none()
        );
        // Earlier window entirely.
        assert!(merge_claude_rate_limits(&current, limits(window(90.0, 100), None)).is_none());
        // Same window, higher usage.
        let merged = merge_claude_rate_limits(&current, limits(window(55.0, 200), None)).unwrap();
        assert_eq!(merged.five_hour.unwrap().used_percent, 55.0);
        assert_eq!(merged.seven_day.unwrap().used_percent, 30.0);
        // A new window after reset starts low but wins.
        let merged = merge_claude_rate_limits(&current, limits(window(2.0, 500), None)).unwrap();
        assert_eq!(merged.five_hour.unwrap().used_percent, 2.0);

        // The same numbers again change nothing, so the file is not rewritten.
        assert!(
            merge_claude_rate_limits(&current, limits(window(40.0, 200), window(30.0, 900)))
                .is_none()
        );

        // A current rejection is recorded even with unchanged numbers...
        let mut rejected = limits(window(40.0, 200), None);
        rejected.limit_reached = true;
        let merged = merge_claude_rate_limits(&current, rejected).unwrap();
        assert!(merged.limit_reached);
        // ...but a replayed older rejection never sets or clears the flag.
        let mut old_rejection = limits(window(10.0, 200), None);
        old_rejection.limit_reached = true;
        assert!(merge_claude_rate_limits(&current, old_rejection).is_none());
        let mut blocked = current.clone();
        blocked.limit_reached = true;
        assert!(merge_claude_rate_limits(&blocked, limits(window(10.0, 200), None)).is_none());
    }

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
