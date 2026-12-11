//! Subscription quota and adaptive rate-limit tracking across all agent CLIs.
//!
//! Three-tier architecture:
//! - L1 (Exact): zero-token local log parsing (Codex). Claude Code has no L1
//!   source: reading its subscription OAuth token from a third-party app is not
//!   permitted, so Claude relies on L2/L3 (check exact numbers with `/usage`).
//! - L2 (Universal cooldown): runtime limit classification & circuit-breaker
//!   cooldowns persisted in SQLite (`runtime_quota_state`) for every runner.
//! - L3 (Self-learning envelope): EWMA-calibrated implicit quota limits learned
//!   from historical window usage at limit hits for domestic/niche CLIs.

use std::{
    cmp::Ordering,
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

use chrono::{DateTime, Utc};
use db::models::runtime_quota_state::{RuntimeQuotaState, parse_rfc3339_utc};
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
        if let Some(runner_state) = states.iter().find(|row| {
            row.scope_key == q.scope_key || (row.runner == q.runner && row.model_name.is_none())
        }) {
            let cooldown_until = parse_rfc3339_utc(runner_state.cooldown_until.as_deref())
                .map(|dt| dt.timestamp())
                .filter(|&ts| ts > now_unix);
            if cooldown_until.is_some() {
                q.cooldown_until = cooldown_until;
                q.limit_reached = true;
                q.last_hit_kind = runner_state.last_hit_kind.clone();
            }
            q.learned_samples = u32::try_from(runner_state.sample_count.max(0)).unwrap_or(u32::MAX);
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

/// Every runtime whose quota can be read locally (synchronous fallback).
pub fn all_quotas() -> Vec<RuntimeQuota> {
    codex_quota().into_iter().collect()
}

/// Full three-tier quota snapshot across Codex (L1) and all learned/cooldown scopes (L2/L3).
pub async fn all_quotas_with_db(pool: &SqlitePool) -> Vec<RuntimeQuota> {
    let (codex_res, db_rows) = tokio::join!(
        tokio::task::spawn_blocking(codex_quota),
        RuntimeQuotaState::find_all(pool),
    );

    let mut exact = Vec::new();
    if let Ok(Some(codex)) = codex_res {
        exact.push(codex);
    }
    let states = db_rows.unwrap_or_default();
    merge_quotas(exact, &states, Utc::now())
}

#[cfg(test)]
mod tests {
    use super::*;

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
