use db::models::{
    member_execution_config::{FailoverTarget, MemberFailoverConfig},
    runtime_quota_state::scope_key,
};
use executors::executors::BaseCodingAgent;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::services::{
    model_choice::runner_key,
    quota::{QuotaSource, RuntimeQuota},
};

pub(super) const MAX_FAILOVER_ATTEMPTS: u32 = 3;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct FailoverOverride {
    pub runner_type: BaseCodingAgent,
    pub model_name: Option<String>,
    pub thinking_effort: Option<String>,
    pub attempt: u32,
    pub tried_keys: Vec<String>,
    pub reason: String,
    pub original_message_id: Uuid,
}

#[derive(Debug, Clone)]
pub(super) struct RunFailoverContext {
    pub effective_runner: BaseCodingAgent,
    pub effective_model: Option<String>,
    pub failover_config: Option<MemberFailoverConfig>,
    pub failover_override: Option<FailoverOverride>,
}

pub(super) fn target_key(runner: BaseCodingAgent, model: Option<&str>) -> String {
    let key = runner_key(runner);
    scope_key(&key, model)
}

pub(super) fn format_target_label(
    runner: BaseCodingAgent,
    model: Option<&str>,
    effort: Option<&str>,
) -> String {
    let base = runner_key(runner);
    let model_part = model
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(|m| format!(" ({m})"))
        .unwrap_or_default();
    let effort_part = effort
        .map(str::trim)
        .filter(|e| !e.is_empty())
        .map(|e| format!(" [{e}]"))
        .unwrap_or_default();
    format!("{base}{model_part}{effort_part}")
}

fn find_matching_quotas<'a>(
    runner: &str,
    model: Option<&str>,
    quotas: &'a [RuntimeQuota],
) -> Vec<&'a RuntimeQuota> {
    let exact_key = scope_key(runner, model);
    // A model with exact numbers of its own is not judged by a runner-level
    // entry that only covers the default model group.
    let has_own_exact = model.is_some()
        && quotas.iter().any(|q| {
            q.scope_key == exact_key
                && matches!(q.source, QuotaSource::ExactLocal | QuotaSource::ExactApi)
        });
    quotas
        .iter()
        .filter(|q| {
            q.scope_key == exact_key
                || (q.runner == runner
                    && q.model_name.is_none()
                    && !(q.group_fallback && has_own_exact))
        })
        .collect()
}

pub(super) fn is_target_blocked(
    runner: &str,
    model: Option<&str>,
    quotas: &[RuntimeQuota],
    threshold_percent: Option<u8>,
    now_unix: i64,
) -> Option<String> {
    let matches = find_matching_quotas(runner, model, quotas);
    for quota in matches {
        if let Some(until) = quota.cooldown_until
            && until > now_unix
        {
            let mins = ((until - now_unix + 59) / 60).max(1);
            return Some(format!("cooldown active ({mins}m remaining)"));
        }
        if quota.limit_reached {
            return Some("quota limit reached".to_string());
        }
        if let Some(threshold) = threshold_percent
            && quota.source != QuotaSource::ObservedCooldown
            && quota.severity_percent >= f64::from(threshold)
        {
            return Some(format!(
                "usage at {}% (>= {}%)",
                quota.severity_percent.round(),
                threshold
            ));
        }
    }
    None
}

pub(super) fn pick_next_failover_target(
    current_runner: BaseCodingAgent,
    current_model: Option<&str>,
    config: &MemberFailoverConfig,
    quotas: &[RuntimeQuota],
    tried_keys: &[String],
    preemptive: bool,
    now_unix: i64,
) -> Option<FailoverTarget> {
    let current_key = target_key(current_runner, current_model);
    let threshold = if preemptive {
        Some(config.preempt_threshold_percent)
    } else {
        None
    };

    for candidate in &config.chain {
        let candidate_key = target_key(candidate.runner_type, candidate.model_name.as_deref());
        if candidate_key == current_key || tried_keys.iter().any(|k| k == &candidate_key) {
            continue;
        }
        let candidate_runner = runner_key(candidate.runner_type);
        if is_target_blocked(
            &candidate_runner,
            candidate.model_name.as_deref(),
            quotas,
            threshold,
            now_unix,
        )
        .is_some()
        {
            continue;
        }
        return Some(candidate.clone());
    }
    None
}

#[cfg(test)]
mod tests {
    use db::models::member_execution_config::FailoverMode;

    use super::*;
    use crate::services::quota::{QuotaWindow, compute_severity};

    fn make_quota(
        runner: &str,
        model: Option<&str>,
        used_percent: f64,
        cooldown_until: Option<i64>,
        limit_reached: bool,
        now_unix: i64,
    ) -> RuntimeQuota {
        let primary = Some(QuotaWindow {
            used_percent,
            window_minutes: 300,
            resets_at: Some(now_unix + 3600),
        });
        let severity = compute_severity(primary.as_ref(), None, limit_reached, cooldown_until, now_unix);
        RuntimeQuota {
            group_fallback: false,
            scope_key: scope_key(runner, model),
            runner: runner.to_string(),
            model_name: model.map(str::to_string),
            source: QuotaSource::ExactApi,
            plan: None,
            primary,
            secondary: None,
            limit_reached,
            learned_samples: 0,
            cooldown_until,
            last_hit_kind: None,
            severity_percent: severity,
            observed_at: None,
        }
    }

    #[test]
    fn gemini_group_limit_does_not_block_other_antigravity_groups() {
        let now = 1_765_000_000;
        // Runner-level Gemini card is exhausted; the partner group is not.
        let mut gemini = make_quota("ANTIGRAVITY", None, 100.0, None, true, now);
        gemini.source = QuotaSource::ExactLocal;
        gemini.group_fallback = true;
        let mut partner = make_quota("ANTIGRAVITY", Some("claude-opus-5-5"), 10.0, None, false, now);
        partner.source = QuotaSource::ExactLocal;
        let quotas = vec![gemini.clone(), partner];

        assert!(is_target_blocked("ANTIGRAVITY", Some("claude-opus-5-5"), &quotas, None, now).is_none());
        // Gemini models (no entry of their own) are still judged by the Gemini card.
        assert!(is_target_blocked("ANTIGRAVITY", Some("gemini-4-neon"), &quotas, None, now).is_some());
        assert!(is_target_blocked("ANTIGRAVITY", None, &quotas, None, now).is_some());

        // A genuine runner-wide entry (not a group fallback) still blocks every model.
        let mut runner_wide = gemini;
        runner_wide.group_fallback = false;
        let mut partner = make_quota("ANTIGRAVITY", Some("claude-opus-5-5"), 10.0, None, false, now);
        partner.source = QuotaSource::ExactLocal;
        let quotas = vec![runner_wide, partner];
        assert!(is_target_blocked("ANTIGRAVITY", Some("claude-opus-5-5"), &quotas, None, now).is_some());
    }

    #[test]
    fn picks_same_vendor_model_downgrade_or_cross_vendor_skipping_cooldown() {
        let now = 1_765_000_000;
        let config = MemberFailoverConfig {
            mode: FailoverMode::OnLimit,
            preempt_threshold_percent: 90,
            chain: vec![
                FailoverTarget {
                    runner_type: BaseCodingAgent::ClaudeCode,
                    model_name: Some("claude-sonnet-4-6".to_string()),
                    thinking_effort: Some("medium".to_string()),
                },
                FailoverTarget {
                    runner_type: BaseCodingAgent::Codex,
                    model_name: Some("gpt-5.3-codex".to_string()),
                    thinking_effort: Some("high".to_string()),
                },
                FailoverTarget {
                    runner_type: BaseCodingAgent::Gemini,
                    model_name: None,
                    thinking_effort: None,
                },
            ],
        };

        // Case 1: Only Opus model scope cooled down -> same-vendor Sonnet downgrade works.
        let quotas = vec![make_quota(
            "CLAUDE_CODE",
            Some("claude-opus-4-6"),
            100.0,
            Some(now + 600),
            true,
            now,
        )];
        let picked = pick_next_failover_target(
            BaseCodingAgent::ClaudeCode,
            Some("claude-opus-4-6"),
            &config,
            &quotas,
            &[],
            false,
            now,
        )
        .unwrap();
        assert_eq!(picked.runner_type, BaseCodingAgent::ClaudeCode);
        assert_eq!(picked.model_name.as_deref(), Some("claude-sonnet-4-6"));

        // Case 2: Runner-level Claude Code cooled down & Codex already tried -> skips both to Gemini.
        let quotas = vec![make_quota("CLAUDE_CODE", None, 100.0, Some(now + 600), true, now)];
        let tried = vec!["CODEX::gpt-5.3-codex".to_string()];
        let picked = pick_next_failover_target(
            BaseCodingAgent::ClaudeCode,
            Some("claude-opus-4-6"),
            &config,
            &quotas,
            &tried,
            false,
            now,
        )
        .unwrap();
        assert_eq!(picked.runner_type, BaseCodingAgent::Gemini);
    }

    #[test]
    fn preemptive_threshold_blocks_and_picks_healthy_target() {
        let now = 1_765_000_000;
        let config = MemberFailoverConfig {
            mode: FailoverMode::Preemptive,
            preempt_threshold_percent: 85,
            chain: vec![
                FailoverTarget {
                    runner_type: BaseCodingAgent::Codex,
                    model_name: Some("gpt-5.3-codex".to_string()),
                    thinking_effort: None,
                },
                FailoverTarget {
                    runner_type: BaseCodingAgent::Gemini,
                    model_name: None,
                    thinking_effort: None,
                },
            ],
        };
        let quotas = vec![
            make_quota("CLAUDE_CODE", None, 88.0, None, false, now),
            make_quota("CODEX", None, 92.0, None, false, now),
            make_quota("GEMINI", None, 20.0, None, false, now),
        ];

        assert!(
            is_target_blocked("CLAUDE_CODE", None, &quotas, Some(85), now).is_some()
        );
        let picked = pick_next_failover_target(
            BaseCodingAgent::ClaudeCode,
            None,
            &config,
            &quotas,
            &[],
            true,
            now,
        )
        .unwrap();
        assert_eq!(picked.runner_type, BaseCodingAgent::Gemini);
    }
}
