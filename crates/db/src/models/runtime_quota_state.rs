use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, SqlitePool};

const DEFAULT_WINDOW_MINUTES: i64 = 300;
const MAX_COOLDOWN_SECS: i64 = 7 * 86_400;

#[derive(Debug, Clone, FromRow, Serialize, Deserialize, PartialEq)]
pub struct RuntimeQuotaState {
    pub scope_key: String,
    pub runner: String,
    pub model_name: Option<String>,
    pub window_minutes: i64,
    pub window_started_at: String,
    pub window_tokens: i64,
    pub window_turns: i64,
    pub learned_token_limit: Option<f64>,
    pub learned_turn_limit: Option<f64>,
    pub sample_count: i64,
    pub cooldown_until: Option<String>,
    pub consecutive_hits: i64,
    pub last_hit_kind: Option<String>,
    pub last_hit_message: Option<String>,
    pub last_hit_at: Option<String>,
    pub updated_at: String,
}

pub fn scope_key(runner: &str, model_name: Option<&str>) -> String {
    let runner = runner.trim();
    match model_name.map(str::trim).filter(|m| !m.is_empty()) {
        Some(model) => format!("{runner}::{model}"),
        None => runner.to_string(),
    }
}

pub fn parse_rfc3339_utc(value: Option<&str>) -> Option<DateTime<Utc>> {
    value
        .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
        .map(|dt| dt.with_timezone(&Utc))
}

fn ewma_limit(existing: Option<f64>, observed: i64) -> Option<f64> {
    if observed <= 0 {
        return existing;
    }
    let observed = observed as f64;
    Some(match existing {
        None => 0.90 * observed,
        Some(prev) => 0.35 * observed + 0.65 * prev,
    })
}

fn backoff_cooldown_secs(kind: &str, consecutive_hits: i64) -> i64 {
    let idx = consecutive_hits.saturating_sub(1).min(3) as usize;
    match kind {
        "soft_rate_limit" => [60, 180, 600, 900][idx],
        "window_quota_exhausted" => [300, 900, 1800, 3600][idx],
        "hard_exhausted" => 3600,
        _ => 300,
    }
}

impl RuntimeQuotaState {
    pub async fn find_all(pool: &SqlitePool) -> Result<Vec<Self>, sqlx::Error> {
        sqlx::query_as::<_, Self>(
            r#"SELECT scope_key, runner, model_name, window_minutes, window_started_at,
                      window_tokens, window_turns, learned_token_limit, learned_turn_limit,
                      sample_count, cooldown_until, consecutive_hits, last_hit_kind,
                      last_hit_message, last_hit_at, updated_at
               FROM runtime_quota_state
               ORDER BY runner ASC, scope_key ASC"#,
        )
        .fetch_all(pool)
        .await
    }

    pub async fn find_by_key(pool: &SqlitePool, key: &str) -> Result<Option<Self>, sqlx::Error> {
        sqlx::query_as::<_, Self>(
            r#"SELECT scope_key, runner, model_name, window_minutes, window_started_at,
                      window_tokens, window_turns, learned_token_limit, learned_turn_limit,
                      sample_count, cooldown_until, consecutive_hits, last_hit_kind,
                      last_hit_message, last_hit_at, updated_at
               FROM runtime_quota_state
               WHERE scope_key = ?1"#,
        )
        .bind(key)
        .fetch_optional(pool)
        .await
    }

    pub async fn record_success_usage(
        pool: &SqlitePool,
        runner: &str,
        model_name: Option<&str>,
        tokens: i64,
        now: DateTime<Utc>,
    ) -> Result<Self, sqlx::Error> {
        let runner = runner.trim();
        let normalized_model = model_name
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .map(str::to_string);
        let key = scope_key(runner, normalized_model.as_deref());
        let now_str = now.to_rfc3339();
        let tokens = tokens.max(0);

        let mut tx = pool.begin().await?;
        let existing = sqlx::query_as::<_, Self>(
            r#"SELECT scope_key, runner, model_name, window_minutes, window_started_at,
                      window_tokens, window_turns, learned_token_limit, learned_turn_limit,
                      sample_count, cooldown_until, consecutive_hits, last_hit_kind,
                      last_hit_message, last_hit_at, updated_at
               FROM runtime_quota_state
               WHERE scope_key = ?1"#,
        )
        .bind(&key)
        .fetch_optional(&mut *tx)
        .await?;

        let next = match existing {
            None => Self {
                scope_key: key,
                runner: runner.to_string(),
                model_name: normalized_model,
                window_minutes: DEFAULT_WINDOW_MINUTES,
                window_started_at: now_str.clone(),
                window_tokens: tokens,
                window_turns: 1,
                learned_token_limit: None,
                learned_turn_limit: None,
                sample_count: 0,
                cooldown_until: None,
                consecutive_hits: 0,
                last_hit_kind: None,
                last_hit_message: None,
                last_hit_at: None,
                updated_at: now_str,
            },
            Some(mut row) => {
                let window_mins = row.window_minutes.max(1);
                let window_expired = parse_rfc3339_utc(Some(&row.window_started_at))
                    .is_some_and(|start| now - start >= Duration::minutes(window_mins));
                let cooldown_expired = parse_rfc3339_utc(row.cooldown_until.as_deref())
                    .is_some_and(|until| until <= now);

                if window_expired || cooldown_expired {
                    row.window_started_at = now_str.clone();
                    row.window_tokens = 0;
                    row.window_turns = 0;
                }

                row.window_tokens = row.window_tokens.saturating_add(tokens);
                row.window_turns = row.window_turns.saturating_add(1);
                row.consecutive_hits = 0;
                row.cooldown_until = None;

                if let Some(limit) = row.learned_token_limit
                    && (row.window_tokens as f64) > limit
                {
                    row.learned_token_limit = Some((row.window_tokens as f64 * 1.05).max(limit));
                }
                if let Some(limit) = row.learned_turn_limit
                    && (row.window_turns as f64) > limit
                {
                    row.learned_turn_limit = Some((row.window_turns as f64 * 1.05).max(limit));
                }
                row.updated_at = now_str;
                row
            }
        };

        Self::upsert_in_tx(&mut tx, &next).await?;
        tx.commit().await?;
        Ok(next)
    }

    pub async fn record_limit_hit(
        pool: &SqlitePool,
        runner: &str,
        model_name: Option<&str>,
        kind: &str,
        retry_after_secs: Option<u64>,
        message: Option<&str>,
        now: DateTime<Utc>,
    ) -> Result<Self, sqlx::Error> {
        let runner = runner.trim();
        let normalized_model = model_name
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .map(str::to_string);
        let key = scope_key(runner, normalized_model.as_deref());
        let now_str = now.to_rfc3339();
        let trimmed_msg = message
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .map(|m| m.chars().take(300).collect::<String>());

        let mut tx = pool.begin().await?;
        let existing = sqlx::query_as::<_, Self>(
            r#"SELECT scope_key, runner, model_name, window_minutes, window_started_at,
                      window_tokens, window_turns, learned_token_limit, learned_turn_limit,
                      sample_count, cooldown_until, consecutive_hits, last_hit_kind,
                      last_hit_message, last_hit_at, updated_at
               FROM runtime_quota_state
               WHERE scope_key = ?1"#,
        )
        .bind(&key)
        .fetch_optional(&mut *tx)
        .await?;

        let mut row = existing.unwrap_or_else(|| Self {
            scope_key: key,
            runner: runner.to_string(),
            model_name: normalized_model,
            window_minutes: DEFAULT_WINDOW_MINUTES,
            window_started_at: now_str.clone(),
            window_tokens: 0,
            window_turns: 0,
            learned_token_limit: None,
            learned_turn_limit: None,
            sample_count: 0,
            cooldown_until: None,
            consecutive_hits: 0,
            last_hit_kind: None,
            last_hit_message: None,
            last_hit_at: None,
            updated_at: now_str.clone(),
        });

        row.consecutive_hits = row.consecutive_hits.saturating_add(1);
        let cooldown_secs = retry_after_secs
            .filter(|secs| *secs > 0)
            .map(|secs| (secs as i64).min(MAX_COOLDOWN_SECS))
            .unwrap_or_else(|| backoff_cooldown_secs(kind, row.consecutive_hits));
        row.cooldown_until = Some((now + Duration::seconds(cooldown_secs)).to_rfc3339());

        if kind == "window_quota_exhausted" && (row.window_tokens > 0 || row.window_turns > 0) {
            if row.window_tokens > 0 {
                row.learned_token_limit = ewma_limit(
                    if row.sample_count == 0 {
                        None
                    } else {
                        row.learned_token_limit
                    },
                    row.window_tokens,
                );
            }
            if row.window_turns > 0 {
                row.learned_turn_limit = ewma_limit(
                    if row.sample_count == 0 {
                        None
                    } else {
                        row.learned_turn_limit
                    },
                    row.window_turns,
                );
            }
            row.sample_count = row.sample_count.saturating_add(1);
        }

        row.last_hit_kind = Some(kind.to_string());
        row.last_hit_message = trimmed_msg;
        row.last_hit_at = Some(now_str.clone());
        row.updated_at = now_str;

        Self::upsert_in_tx(&mut tx, &row).await?;
        tx.commit().await?;
        Ok(row)
    }

    pub async fn clear_cooldown(pool: &SqlitePool, key: &str) -> Result<bool, sqlx::Error> {
        let now_str = Utc::now().to_rfc3339();
        let result = sqlx::query(
            r#"UPDATE runtime_quota_state
               SET cooldown_until = NULL,
                   consecutive_hits = 0,
                   updated_at = ?2
               WHERE scope_key = ?1"#,
        )
        .bind(key)
        .bind(now_str)
        .execute(pool)
        .await?;
        Ok(result.rows_affected() > 0)
    }

    async fn upsert_in_tx(
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        row: &Self,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            r#"INSERT INTO runtime_quota_state (
                   scope_key, runner, model_name, window_minutes, window_started_at,
                   window_tokens, window_turns, learned_token_limit, learned_turn_limit,
                   sample_count, cooldown_until, consecutive_hits, last_hit_kind,
                   last_hit_message, last_hit_at, updated_at
               ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)
               ON CONFLICT(scope_key) DO UPDATE SET
                   runner = excluded.runner,
                   model_name = excluded.model_name,
                   window_minutes = excluded.window_minutes,
                   window_started_at = excluded.window_started_at,
                   window_tokens = excluded.window_tokens,
                   window_turns = excluded.window_turns,
                   learned_token_limit = excluded.learned_token_limit,
                   learned_turn_limit = excluded.learned_turn_limit,
                   sample_count = excluded.sample_count,
                   cooldown_until = excluded.cooldown_until,
                   consecutive_hits = excluded.consecutive_hits,
                   last_hit_kind = excluded.last_hit_kind,
                   last_hit_message = excluded.last_hit_message,
                   last_hit_at = excluded.last_hit_at,
                   updated_at = excluded.updated_at"#,
        )
        .bind(&row.scope_key)
        .bind(&row.runner)
        .bind(&row.model_name)
        .bind(row.window_minutes)
        .bind(&row.window_started_at)
        .bind(row.window_tokens)
        .bind(row.window_turns)
        .bind(row.learned_token_limit)
        .bind(row.learned_turn_limit)
        .bind(row.sample_count)
        .bind(&row.cooldown_until)
        .bind(row.consecutive_hits)
        .bind(&row.last_hit_kind)
        .bind(&row.last_hit_message)
        .bind(&row.last_hit_at)
        .bind(&row.updated_at)
        .execute(&mut **tx)
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use sqlx::sqlite::SqlitePoolOptions;

    use super::*;

    async fn setup_pool() -> SqlitePool {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("connect in-memory sqlite");
        sqlx::query(include_str!(
            "../../migrations/20261204120000_add_quota_learning_state.sql"
        ))
        .execute(&pool)
        .await
        .expect("create runtime_quota_state table");
        pool
    }

    #[test]
    fn scope_key_formats_runner_and_optional_model() {
        assert_eq!(scope_key("CLAUDE_CODE", None), "CLAUDE_CODE");
        assert_eq!(scope_key("CLAUDE_CODE", Some("  ")), "CLAUDE_CODE");
        assert_eq!(scope_key("KIMI", Some("kimi-k2")), "KIMI::kimi-k2");
    }

    #[tokio::test]
    async fn ewma_learns_from_hits_and_relaxes_upward_on_safe_usage() {
        let pool = setup_pool().await;
        let t0 = DateTime::parse_from_rfc3339("2026-12-04T10:00:00Z")
            .unwrap()
            .with_timezone(&Utc);

        let after_ok =
            RuntimeQuotaState::record_success_usage(&pool, "KIMI", Some("kimi-k2"), 10_000, t0)
                .await
                .unwrap();
        assert_eq!(after_ok.window_tokens, 10_000);
        assert_eq!(after_ok.window_turns, 1);

        // First window limit hit sets conservative 0.9 * observed limit.
        let hit1 = RuntimeQuotaState::record_limit_hit(
            &pool,
            "KIMI",
            Some("kimi-k2"),
            "window_quota_exhausted",
            Some(120),
            Some("额度已用完"),
            t0 + Duration::minutes(10),
        )
        .await
        .unwrap();
        assert_eq!(hit1.sample_count, 1);
        assert!((hit1.learned_token_limit.unwrap() - 9_000.0).abs() < 1e-6);
        assert!((hit1.learned_turn_limit.unwrap() - 0.9).abs() < 1e-6);
        assert_eq!(hit1.consecutive_hits, 1);

        // After cooldown expires, new success usage rolls window & recovers circuit breaker.
        let recovered = RuntimeQuotaState::record_success_usage(
            &pool,
            "KIMI",
            Some("kimi-k2"),
            12_000,
            t0 + Duration::minutes(15),
        )
        .await
        .unwrap();
        assert_eq!(recovered.window_tokens, 12_000);
        assert_eq!(recovered.window_turns, 1);
        assert!(recovered.cooldown_until.is_none());
        assert_eq!(recovered.consecutive_hits, 0);
        // Safe usage above 9_000 relaxes learned limit upward to 12_000 * 1.05.
        assert!((recovered.learned_token_limit.unwrap() - 12_600.0).abs() < 1e-6);

        // Second hit applies 0.35 * observed + 0.65 * previous.
        let hit2 = RuntimeQuotaState::record_limit_hit(
            &pool,
            "KIMI",
            Some("kimi-k2"),
            "window_quota_exhausted",
            None,
            None,
            t0 + Duration::minutes(20),
        )
        .await
        .unwrap();
        assert_eq!(hit2.sample_count, 2);
        let expected_ewma = 0.35 * 12_000.0 + 0.65 * 12_600.0;
        assert!((hit2.learned_token_limit.unwrap() - expected_ewma).abs() < 1e-6);

        assert!(
            RuntimeQuotaState::clear_cooldown(&pool, "KIMI::kimi-k2")
                .await
                .unwrap()
        );
        let cleared = RuntimeQuotaState::find_by_key(&pool, "KIMI::kimi-k2")
            .await
            .unwrap()
            .unwrap();
        assert!(cleared.cooldown_until.is_none());
        assert_eq!(cleared.consecutive_hits, 0);
    }
}
