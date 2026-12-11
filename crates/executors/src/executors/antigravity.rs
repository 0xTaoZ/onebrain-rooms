use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use derivative::Derivative;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use workspace_utils::msg_store::MsgStore;

use super::acp::{
    AcpAccessMode, AcpAgentHarness, AcpApprovalMode, AcpApprovalPolicy, AcpAuthSelection,
    AcpCapabilityProbe, AcpClientServicePolicy, AcpExecutionOptions, AcpResumePolicy,
    mcp::{AcpMcpPolicy, load_prepared_acp_mcp_config, prepare_acp_mcp_for_run},
};
use crate::{
    approvals::ExecutorApprovalService,
    command::{CmdOverrides, CommandBuilder, apply_overrides, command_is_available},
    env::ExecutionEnv,
    executors::{
        AcpModelFallback, AcpProbeAuthState, AcpProbeInterpretation, AppendPrompt,
        AvailabilityInfo, ExecutorError, ExecutorPrompt, SpawnedChild, StandardCodingAgentExecutor,
    },
    mcp_config::MemberMcpConfig,
    mcp_run::{McpRunContext, PreparedMcpRun},
};

#[derive(Derivative, Clone, Default, Serialize, Deserialize, TS, JsonSchema)]
#[derivative(Debug, PartialEq)]
pub struct Antigravity {
    #[serde(default)]
    pub append_prompt: AppendPrompt,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Model to use, as advertised by Antigravity CLI")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(description = "Reasoning effort level (low, medium, high, xhigh, max)")]
    pub thinking_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acp: Option<AcpExecutionOptions>,
    #[serde(flatten)]
    pub cmd: CmdOverrides,
    #[serde(skip)]
    #[ts(skip)]
    #[derivative(Debug = "ignore", PartialEq = "ignore")]
    pub acp_mcp_policy: AcpMcpPolicy,
    #[serde(skip)]
    #[ts(skip)]
    #[derivative(Debug = "ignore", PartialEq = "ignore")]
    pub approvals: Option<Arc<dyn ExecutorApprovalService>>,
}

impl Antigravity {
    const BASE_COMMAND: &'static str = "agy";
    const MODELS_COMMAND_TIMEOUT: Duration = Duration::from_secs(10);
    const AUTH_ENV_VARS: &'static [&'static str] =
        &["ANTIGRAVITY_API_KEY", "GOOGLE_API_KEY", "GEMINI_API_KEY"];

    fn local_bin_agy_in(home: Option<&Path>) -> Option<PathBuf> {
        home.map(|dir| dir.join(".local").join("bin").join(Self::BASE_COMMAND))
            .filter(|path| path.is_file())
    }

    fn effective_base_command(&self) -> String {
        if self.cmd.base_command_override.is_none()
            && !command_is_available(Self::BASE_COMMAND, &self.cmd)
            && let Some(fallback) = Self::local_bin_agy_in(dirs::home_dir().as_deref())
        {
            return fallback.to_string_lossy().into_owned();
        }
        Self::BASE_COMMAND.to_string()
    }

    fn build_command_builder(&self) -> Result<CommandBuilder, crate::command::CommandBuildError> {
        let mut builder =
            CommandBuilder::new(self.effective_base_command()).extend_params(["acp", "--stdio"]);
        if self.acp.as_ref().and_then(|options| options.approval_mode)
            == Some(AcpApprovalMode::AutoAllow)
        {
            builder = builder.extend_params(["--dangerously-skip-permissions"]);
        }
        apply_overrides(builder, &self.cmd)
    }

    fn diagnostic_command_overrides(&self) -> CmdOverrides {
        CmdOverrides {
            additional_params: None,
            ..self.cmd.clone()
        }
    }

    fn cli_auth_detected_in(home: Option<&Path>) -> bool {
        let Some(home) = home else {
            return false;
        };
        let cli_dir = home.join(".gemini").join("antigravity-cli");
        let state_file = cli_dir.join("jetski_state.pbtxt");
        if std::fs::metadata(&state_file)
            .map(|meta| meta.len() > 0)
            .unwrap_or(false)
        {
            return true;
        }
        let summary_db = cli_dir.join("conversation_summaries.db");
        std::fs::metadata(&summary_db)
            .map(|meta| meta.len() > 0)
            .unwrap_or(false)
    }

    fn is_authenticated_in(&self, env: &ExecutionEnv, home: Option<&Path>) -> bool {
        let env = env.clone().with_profile(&self.cmd);
        self.authentication_detected(&env, Self::AUTH_ENV_VARS, Self::cli_auth_detected_in(home))
    }

    async fn acp_harness(&self, env: &ExecutionEnv) -> Result<AcpAgentHarness, ExecutorError> {
        let options = self.acp.clone().unwrap_or_default();
        let approval_policy = match options.approval_mode.unwrap_or_default() {
            AcpApprovalMode::Ask => AcpApprovalPolicy::Ask,
            AcpApprovalMode::AutoAllow => AcpApprovalPolicy::AutoAllow,
            AcpApprovalMode::AutoReject => AcpApprovalPolicy::AutoReject,
        };
        let additional_directories = options
            .validated_directories()
            .await
            .map_err(ExecutorError::Io)?;
        let full_access = options.access_mode.unwrap_or_default() == AcpAccessMode::FullAccess;
        let mut harness = AcpAgentHarness::new()
            .with_approval_policy(approval_policy)
            .with_resume_policy(AcpResumePolicy::RefusalMeansInvalidSession)
            .with_additional_directories(additional_directories)
            .with_client_services(AcpClientServicePolicy {
                read_text_file: true,
                write_text_file: true,
                terminal: true,
                full_access,
                ..AcpClientServicePolicy::default()
            });
        if let Some(AcpAuthSelection::MethodId { method_id }) = options.auth {
            harness = harness.with_auth_method_id(method_id);
        }
        let config_overrides = options.config_overrides.as_deref().unwrap_or_default();
        let has_model_override = config_overrides.iter().any(|selection| {
            selection.category_snapshot.as_deref() == Some("model")
                || selection.option_id.eq_ignore_ascii_case("model")
        });
        if let Some(model) = self
            .model
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .filter(|_| !has_model_override)
        {
            harness = harness.with_model(model);
        }
        let has_thought_override = config_overrides.iter().any(|selection| {
            matches!(
                selection.category_snapshot.as_deref(),
                Some("thought_level" | "reasoning_effort")
            ) || selection.option_id.eq_ignore_ascii_case("thought_level")
                || selection.option_id.eq_ignore_ascii_case("reasoning_effort")
        });
        if let Some(effort) = self
            .thinking_effort
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .filter(|_| !has_thought_override)
        {
            harness = harness.with_native_thought_level_fallback(effort);
        }
        for selection in config_overrides {
            harness = harness.with_config_override(selection);
        }
        let effective = load_prepared_acp_mcp_config(env).await?;
        tracing::debug!(
            server_count = effective.servers.len(),
            config_hash = %effective.config_hash,
            "resolved effective Antigravity ACP MCP configuration"
        );
        Ok(harness.with_mcp_servers(effective.servers))
    }

    async fn list_cli_models(
        &self,
        current_dir: &Path,
        env: &ExecutionEnv,
    ) -> Result<Option<Vec<String>>, ExecutorError> {
        let command = apply_overrides(
            CommandBuilder::new(self.effective_base_command()).extend_params(["models"]),
            &self.diagnostic_command_overrides(),
        )?
        .build_initial()?;
        let (executable, args) = command.into_resolved().await?;
        let mut cmd = tokio::process::Command::new(executable);
        cmd.args(args)
            .current_dir(current_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let merged_env = env.clone().with_profile(&self.cmd);
        merged_env.apply_to_command(&mut cmd);
        let output = match tokio::time::timeout(Self::MODELS_COMMAND_TIMEOUT, cmd.output()).await {
            Ok(Ok(output)) => output,
            Ok(Err(_)) | Err(_) => return Ok(None),
        };
        if !output.status.success() {
            return Ok(None);
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        let models = parse_agy_models_output(&stdout);
        Ok((!models.is_empty()).then_some(models))
    }
}

pub fn parse_agy_models_output(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains("Please sign in") {
        return Vec::new();
    }
    if let Ok(json) = serde_json::from_str::<serde_json::Value>(trimmed) {
        let mut parsed = Vec::new();
        let items = json
            .as_array()
            .or_else(|| json.get("models").and_then(serde_json::Value::as_array));
        if let Some(items) = items {
            for item in items {
                let candidate = item.as_str().or_else(|| {
                    item.get("id")
                        .or_else(|| item.get("model"))
                        .or_else(|| item.get("name"))
                        .and_then(serde_json::Value::as_str)
                });
                if let Some(id) = candidate.map(str::trim).filter(|value| !value.is_empty())
                    && !parsed.contains(&id.to_string())
                {
                    parsed.push(id.to_string());
                }
            }
        }
        if !parsed.is_empty() {
            return parsed;
        }
    }

    let mut models = Vec::new();
    for line in trimmed.lines() {
        let Some(latest_frame) = line.rsplit('\r').find(|segment| !segment.trim().is_empty())
        else {
            continue;
        };
        let clean = latest_frame
            .trim()
            .trim_start_matches(['-', '*', '•', ' '])
            .trim();
        if clean.is_empty()
            || clean.starts_with("Error:")
            || clean.starts_with("Usage:")
            || clean.ends_with(':')
            || clean.chars().all(|ch| ch == '-' || ch == '=')
            || clean.eq_ignore_ascii_case("model")
            || clean.eq_ignore_ascii_case("models")
        {
            continue;
        }
        let Some(token) = clean.split_whitespace().next() else {
            continue;
        };
        let token = token.trim_matches(|ch: char| matches!(ch, ',' | ';' | '`'));
        let lower = token.to_ascii_lowercase();
        let looks_like_model = (token.contains('-') || token.contains('/') || token.contains('.'))
            && token.chars().all(|ch| {
                ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | '/' | ':' | '[' | ']')
            })
            && !matches!(lower.as_str(), "available" | "default" | "current");
        if looks_like_model && !models.contains(&token.to_string()) {
            models.push(token.to_string());
        }
    }
    models
}

#[async_trait]
impl StandardCodingAgentExecutor for Antigravity {
    async fn prepare_mcp_for_run(
        &mut self,
        canonical: &MemberMcpConfig,
        context: &McpRunContext,
        env: &mut ExecutionEnv,
    ) -> Result<PreparedMcpRun, ExecutorError> {
        prepare_acp_mcp_for_run(
            canonical,
            context,
            env,
            &mut self.cmd,
            "antigravity-acp-mcp",
        )
    }

    fn overlay_acp_execution_options(&mut self, higher_priority: &AcpExecutionOptions) {
        let inherited = self.acp.clone().unwrap_or_default();
        self.acp = Some(inherited.overlay(higher_priority));
    }

    fn acp_full_access_enabled(&self) -> bool {
        self.acp
            .as_ref()
            .and_then(|options| options.access_mode)
            .unwrap_or_default()
            == AcpAccessMode::FullAccess
    }

    fn acp_model_fallback(&self) -> AcpModelFallback {
        AcpModelFallback::Allowed
    }

    fn interpret_acp_probe(&self, probe: &AcpCapabilityProbe) -> AcpProbeInterpretation {
        AcpProbeInterpretation {
            models: probe.model_ids(),
            auth_state: Some(
                if probe.auth_methods.is_empty()
                    || self.is_authenticated(&ExecutionEnv::new(
                        Default::default(),
                        false,
                        String::new(),
                    ))
                {
                    AcpProbeAuthState::Authenticated
                } else {
                    AcpProbeAuthState::Unauthenticated
                },
            ),
            model_fallback: self.acp_model_fallback(),
        }
    }

    fn is_authenticated(&self, env: &ExecutionEnv) -> bool {
        self.is_authenticated_in(env, dirs::home_dir().as_deref())
    }

    fn use_approvals(&mut self, approvals: Arc<dyn ExecutorApprovalService>) {
        self.approvals = Some(approvals);
    }

    async fn list_models(
        &self,
        current_dir: &Path,
        env: &ExecutionEnv,
    ) -> Result<Option<Vec<String>>, ExecutorError> {
        self.list_cli_models(current_dir, env).await
    }

    async fn probe_acp(
        &self,
        current_dir: &Path,
        env: &ExecutionEnv,
        auth_method_id: Option<&str>,
    ) -> Result<Option<AcpCapabilityProbe>, ExecutorError> {
        let configured_auth_method_id = self.acp.as_ref().and_then(|options| match &options.auth {
            Some(AcpAuthSelection::MethodId { method_id }) => Some(method_id.clone()),
            _ => None,
        });
        let command = apply_overrides(
            CommandBuilder::new(self.effective_base_command()).extend_params(["acp", "--stdio"]),
            &self.cmd,
        )?
        .build_initial()?;
        Ok(Some(
            super::acp::runtime::probe_acp_command(
                command,
                current_dir,
                env,
                &self.cmd,
                auth_method_id
                    .map(str::to_string)
                    .or(configured_auth_method_id),
            )
            .await?,
        ))
    }

    async fn spawn(
        &self,
        current_dir: &Path,
        prompt: &str,
        env: &ExecutionEnv,
    ) -> Result<SpawnedChild, ExecutorError> {
        let harness = self.acp_harness(env).await?;
        let combined_prompt = self.append_prompt.combine_prompt(prompt);
        let command = self.build_command_builder()?.build_initial()?;
        harness
            .spawn_with_command(
                current_dir,
                combined_prompt,
                command,
                env,
                &self.cmd,
                self.approvals.clone(),
            )
            .await
    }

    async fn spawn_follow_up(
        &self,
        current_dir: &Path,
        prompt: &str,
        session_id: &str,
        _reset_to_message_id: Option<&str>,
        env: &ExecutionEnv,
    ) -> Result<SpawnedChild, ExecutorError> {
        let harness = self.acp_harness(env).await?;
        let combined_prompt = self.append_prompt.combine_prompt(prompt);
        let command = self.build_command_builder()?.build_follow_up(&[])?;
        harness
            .spawn_follow_up_with_command(
                current_dir,
                combined_prompt,
                session_id,
                command,
                env,
                &self.cmd,
                self.approvals.clone(),
            )
            .await
    }

    async fn spawn_structured(
        &self,
        current_dir: &Path,
        prompt: &ExecutorPrompt,
        env: &ExecutionEnv,
    ) -> Result<SpawnedChild, ExecutorError> {
        let harness = self.acp_harness(env).await?;
        let command = self.build_command_builder()?.build_initial()?;
        let mut prompt = prompt.clone();
        prompt.text = self.append_prompt.combine_prompt(&prompt.text);
        harness
            .spawn_structured_with_command(
                current_dir,
                prompt,
                command,
                env,
                &self.cmd,
                self.approvals.clone(),
            )
            .await
    }

    async fn spawn_follow_up_structured(
        &self,
        current_dir: &Path,
        prompt: &ExecutorPrompt,
        session_id: &str,
        _reset_to_message_id: Option<&str>,
        env: &ExecutionEnv,
    ) -> Result<SpawnedChild, ExecutorError> {
        let harness = self.acp_harness(env).await?;
        let command = self.build_command_builder()?.build_follow_up(&[])?;
        let mut prompt = prompt.clone();
        prompt.text = self.append_prompt.combine_prompt(&prompt.text);
        harness
            .spawn_follow_up_structured_with_command(
                current_dir,
                prompt,
                session_id,
                command,
                env,
                &self.cmd,
                self.approvals.clone(),
            )
            .await
    }

    fn normalize_logs(&self, msg_store: Arc<MsgStore>, worktree_path: &Path) {
        super::acp::normalize_logs(msg_store, worktree_path);
    }

    fn default_mcp_config_path(&self) -> Option<PathBuf> {
        dirs::home_dir().map(|home| {
            home.join(".gemini")
                .join("antigravity")
                .join("mcp_config.json")
        })
    }

    fn get_availability_info(&self) -> AvailabilityInfo {
        if command_is_available(Self::BASE_COMMAND, &self.cmd)
            || (self.cmd.base_command_override.is_none()
                && Self::local_bin_agy_in(dirs::home_dir().as_deref()).is_some())
        {
            AvailabilityInfo::InstallationFound
        } else {
            AvailabilityInfo::NotFound
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn antigravity() -> Antigravity {
        Antigravity::default()
    }

    #[test]
    fn command_builder_uses_agy_acp_stdio() {
        let mut executor = antigravity();
        executor.cmd.base_command_override = Some("agy".to_string());
        let (program, args) = executor
            .build_command_builder()
            .expect("build command")
            .build_initial()
            .expect("build initial")
            .into_parts_for_test();
        assert_eq!(program, "agy");
        assert_eq!(args, vec!["acp", "--stdio"]);
    }

    #[test]
    fn command_builder_adds_auto_allow_flag() {
        let mut executor = antigravity();
        executor.cmd.base_command_override = Some("agy".to_string());
        executor.acp = Some(AcpExecutionOptions {
            approval_mode: Some(AcpApprovalMode::AutoAllow),
            ..AcpExecutionOptions::default()
        });
        let (_, args) = executor
            .build_command_builder()
            .expect("build command")
            .build_initial()
            .expect("build initial")
            .into_parts_for_test();
        assert!(args.contains(&"--dangerously-skip-permissions".to_string()));
    }

    #[test]
    fn parses_agy_models_text_and_json_and_ignores_signin_error() {
        assert!(parse_agy_models_output(
            "Error: Please sign in to view available models. Launch the CLI without arguments to sign in."
        )
        .is_empty());

        let text_models = parse_agy_models_output(
            "Available models:\n- gemini-3.1-pro-preview (default)\n* claude-opus-4-6-thinking\n  gpt-oss-120b\n",
        );
        assert_eq!(
            text_models,
            vec![
                "gemini-3.1-pro-preview",
                "claude-opus-4-6-thinking",
                "gpt-oss-120b"
            ]
        );

        let json_models = parse_agy_models_output(
            r#"{"models":[{"id":"gemini-3-pro"},{"id":"claude-sonnet-4-6"}]}"#,
        );
        assert_eq!(json_models, vec!["gemini-3-pro", "claude-sonnet-4-6"]);

        let spinner_models = parse_agy_models_output(
            "\r⠋ Fetching available models...\r⠙ Fetching available models...\rgemini-4-neon-high             Gemini 4 Neon (High)\ngemini-4-neon-medium           Gemini 4 Neon (Medium)\nclaude-opus-5-5-high           Claude Opus 5.5 (High)\n",
        );
        assert_eq!(
            spinner_models,
            vec![
                "gemini-4-neon-high",
                "gemini-4-neon-medium",
                "claude-opus-5-5-high"
            ]
        );
    }

    #[test]
    fn auth_detection_checks_env_and_cli_state_files() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let empty_env = ExecutionEnv::new(Default::default(), false, String::new());
        assert!(!antigravity().is_authenticated_in(&empty_env, Some(tmp.path())));

        let mut env_with_key = empty_env.clone();
        env_with_key.insert("GOOGLE_API_KEY", "test-key");
        assert!(antigravity().is_authenticated_in(&env_with_key, Some(tmp.path())));

        let cli_dir = tmp.path().join(".gemini").join("antigravity-cli");
        std::fs::create_dir_all(&cli_dir).expect("cli dir");
        std::fs::write(cli_dir.join("jetski_state.pbtxt"), "state: 1\n").expect("state file");
        assert!(antigravity().is_authenticated_in(&empty_env, Some(tmp.path())));
    }
}
