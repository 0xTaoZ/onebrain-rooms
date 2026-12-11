//! The model and thinking effort a group member runs with.
//!
//! The catalog lists what this machine can actually run (see
//! `executors::model_catalog`), and a member's choice is validated against the
//! runner before it is stored, so a value the CLI would ignore is rejected with
//! a message instead of being dropped silently at run time.

use std::path::PathBuf;

use db::models::{chat_agent::ChatAgent, member_execution_config::MemberExecutionConfig};
use executors::{
    executors::BaseCodingAgent,
    model_catalog::{
        ModelCatalog, ModelChoice, effort_is_supported, local_catalog, plain_catalog,
        supported_efforts_for,
    },
};

use super::{
    agent_runtime::{discover_models_for_runner_if_empty, list_runtime_statuses},
    member_execution::parse_runner_type,
};

/// Wire name of a runner, e.g. `CLAUDE_CODE`.
pub fn runner_key(runner: BaseCodingAgent) -> String {
    serde_json::to_value(runner)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_default()
}

/// Models and effort levels for one runner on this machine. Merges local catalogs
/// with models discovered by live runtime checks so exact model IDs are never lost.
pub async fn catalog_for(runner: BaseCodingAgent) -> ModelCatalog {
    let key = runner_key(runner);
    let lookup = key.clone();
    let local = tokio::task::spawn_blocking(move || local_catalog(&lookup))
        .await
        .ok()
        .flatten();
    let mut discovered = list_runtime_statuses()
        .await
        .ok()
        .and_then(|response| {
            response
                .runners
                .into_iter()
                .find(|status| status.runner_type == runner)
                .map(|status| status.discovered_models)
        })
        .unwrap_or_default();

    if local.is_none() && discovered.is_empty() {
        let current_dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        discovered = discover_models_for_runner_if_empty(runner, &current_dir).await;
    }

    if let Some(mut catalog) = local {
        let efforts: Vec<String> = supported_efforts_for(&key)
            .iter()
            .map(|e| (*e).to_string())
            .collect();
        for model_id in discovered {
            let clean = model_id.trim();
            if !clean.is_empty() && !catalog.models.iter().any(|m| m.id == clean) {
                catalog.models.push(ModelChoice {
                    id: clean.to_string(),
                    label: clean.to_string(),
                    efforts: efforts.clone(),
                    default_effort: None,
                });
            }
        }
        return catalog;
    }
    plain_catalog(&key, &discovered, "last runtime check")
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ModelChoiceError {
    #[error("{runner} has no thinking-effort setting; leave it on the default")]
    EffortNotSupported { runner: String },
    #[error("{runner} does not accept the thinking effort \"{effort}\"")]
    EffortRejected { runner: String, effort: String },
    #[error("unknown runner \"{0}\"")]
    UnknownRunner(String),
}

fn non_empty(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// The member's next execution config with `model_name` and `thinking_effort`
/// replaced; everything else (runner, ACP, MCP) is kept. Empty values mean the
/// CLI default.
pub fn config_with_choice(
    agent: &ChatAgent,
    current: &MemberExecutionConfig,
    model_name: Option<String>,
    thinking_effort: Option<String>,
) -> Result<MemberExecutionConfig, ModelChoiceError> {
    let runner = match current.runner_type {
        Some(runner) => runner,
        None => parse_runner_type(&agent.runner_type)
            .map_err(|_| ModelChoiceError::UnknownRunner(agent.runner_type.clone()))?,
    };
    let key = runner_key(runner);
    let effort = non_empty(thinking_effort).map(|effort| effort.to_ascii_lowercase());
    if let Some(effort) = &effort
        && !effort_is_supported(&key, effort)
    {
        let any_level = ["low", "medium", "high"]
            .iter()
            .any(|level| effort_is_supported(&key, level));
        return Err(if any_level {
            ModelChoiceError::EffortRejected {
                runner: key,
                effort: effort.clone(),
            }
        } else {
            ModelChoiceError::EffortNotSupported { runner: key }
        });
    }
    let mut next = current.clone();
    next.model_name = non_empty(model_name);
    next.thinking_effort = effort;
    Ok(next.normalized())
}

#[cfg(test)]
mod tests {
    use sqlx::types::Json;
    use uuid::Uuid;

    use super::*;

    fn agent(runner: &str) -> ChatAgent {
        ChatAgent {
            id: Uuid::new_v4(),
            name: "member".to_string(),
            runner_type: runner.to_string(),
            system_prompt: String::new(),
            tools_enabled: Json(serde_json::json!({})),
            model_name: None,
            owner_project_id: None,
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
        }
    }

    #[test]
    fn stores_a_valid_choice_and_keeps_other_settings() {
        let current = MemberExecutionConfig {
            model_variant: Some("keep".to_string()),
            ..Default::default()
        };
        let next = config_with_choice(
            &agent("CLAUDE_CODE"),
            &current,
            Some(" sonnet ".to_string()),
            Some("Medium".to_string()),
        )
        .expect("valid");
        assert_eq!(next.model_name.as_deref(), Some("sonnet"));
        assert_eq!(next.thinking_effort.as_deref(), Some("medium"));
        assert_eq!(next.model_variant.as_deref(), Some("keep"));
    }

    #[test]
    fn empty_values_mean_cli_default() {
        let current = MemberExecutionConfig {
            model_name: Some("opus".to_string()),
            thinking_effort: Some("high".to_string()),
            ..Default::default()
        };
        let next = config_with_choice(&agent("CLAUDE_CODE"), &current, Some(String::new()), None)
            .expect("valid");
        assert_eq!(next.model_name, None);
        assert_eq!(next.thinking_effort, None);
    }

    #[test]
    fn rejects_effort_the_cli_would_ignore() {
        let current = MemberExecutionConfig::default();
        assert_eq!(
            config_with_choice(
                &agent("CLAUDE_CODE"),
                &current,
                None,
                Some("ultra".to_string())
            ),
            Err(ModelChoiceError::EffortRejected {
                runner: "CLAUDE_CODE".to_string(),
                effort: "ultra".to_string()
            })
        );
        assert_eq!(
            config_with_choice(
                &agent("DEEPSEEK_HARNESS"),
                &current,
                Some("deepseek-v4-pro".to_string()),
                Some("high".to_string())
            ),
            Err(ModelChoiceError::EffortNotSupported {
                runner: "DEEPSEEK_HARNESS".to_string()
            })
        );
        assert!(
            config_with_choice(&agent("CODEX"), &current, None, Some("ultra".to_string())).is_ok()
        );
    }
}
