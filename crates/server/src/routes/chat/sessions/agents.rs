#[derive(Debug, Deserialize, TS)]
pub struct CreateChatSessionAgentRequest {
    pub agent_id: Uuid,
    #[serde(default)]
    #[ts(optional)]
    pub member_name: Option<String>,
    pub workspace_path: Option<String>,
    pub allowed_skill_ids: Option<Vec<String>>,
}

#[derive(Debug, Deserialize, TS)]
pub struct UpdateChatSessionAgentRequest {
    #[serde(default)]
    #[ts(optional)]
    pub member_name: Option<String>,
    pub workspace_path: Option<String>,
    pub allowed_skill_ids: Option<Vec<String>>,
    /// Model and thinking effort for this member, used from its next run on.
    #[serde(default)]
    #[ts(optional)]
    pub model: Option<MemberModelChoice>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "serde_with::rust::double_option"
    )]
    #[ts(optional, type = "MemberFailoverConfig | null")]
    pub failover: Option<Option<db::models::member_execution_config::MemberFailoverConfig>>,
}

/// Empty or missing values mean the CLI's own default.
#[derive(Debug, Deserialize, TS)]
pub struct MemberModelChoice {
    #[serde(default)]
    pub model_name: Option<String>,
    #[serde(default)]
    pub thinking_effort: Option<String>,
}


pub async fn create_session_agent(
    Extension(session): Extension<ChatSession>,
    State(deployment): State<DeploymentImpl>,
    Json(payload): Json<CreateChatSessionAgentRequest>,
) -> Result<ResponseJson<ApiResponse<ChatSessionAgent>>, ApiError> {
    if session.status != ChatSessionStatus::Active {
        return Err(ApiError::Conflict("Chat session is archived".to_string()));
    }

    let workspace_path =
        normalize_or_inherit_workspace_path(&session, payload.workspace_path).await?;
    let allowed_skill_ids = normalize_allowed_skill_ids(payload.allowed_skill_ids.clone());

    let Some(agent) = ChatAgent::find_by_id(&deployment.db().pool, payload.agent_id).await? else {
        return Err(ApiError::BadRequest("Chat agent not found".to_string()));
    };

    let project_name = session.title.as_deref().map(str::trim).unwrap_or("");
    let requested_member_name = payload.member_name.as_deref().unwrap_or(&agent.name);
    let member_name = utils::text::sanitize_member_handle(requested_member_name);
    if member_name.is_empty() {
        return Err(ApiError::BadRequest(
            "Member name cannot be empty".to_string(),
        ));
    }
    let agent_name = member_name.as_str();
    if !project_name.is_empty() && project_name.to_lowercase() == agent_name.to_lowercase() {
        return Err(ApiError::BadRequest(
            "AI member name cannot match the project name.".to_string(),
        ));
    }

    if let Some(existing) = ChatSessionAgent::find_by_session_and_member_name(
        &deployment.db().pool,
        session.id,
        &member_name,
    )
    .await?
    {
        if existing.agent_id != payload.agent_id {
            return Err(ApiError::BadRequest(
                "An AI member with this name already exists in this session.".to_string(),
            ));
        }
        let mut updated = existing.clone();
        let mut changed = false;
        if workspace_path.is_some() {
            updated = ChatSessionAgent::update_workspace_path(
                &deployment.db().pool,
                existing.id,
                workspace_path,
            )
            .await?;
            changed = true;
        }
        if payload.allowed_skill_ids.is_some() {
            updated = ChatSessionAgent::update_allowed_skill_ids(
                &deployment.db().pool,
                existing.id,
                allowed_skill_ids,
            )
            .await?;
            changed = true;
        }
        return Ok(ResponseJson(ApiResponse::success(if changed {
            updated
        } else {
            existing
        })));
    }

    if session_has_duplicate_member_name(&deployment.db().pool, session.id, None, agent_name)
        .await?
    {
        return Err(ApiError::BadRequest(
            "An AI member with this name already exists in this session.".to_string(),
        ));
    }

    let created = ChatSessionAgent::create(
        &deployment.db().pool,
        &CreateChatSessionAgent {
            session_id: session.id,
            agent_id: payload.agent_id,
            member_name: Some(member_name.clone()),
            workspace_path,
            allowed_skill_ids,
            project_member_id: None,
            execution_config: MemberExecutionConfig {
                mcp: Some(Default::default()),
                ..Default::default()
            },
        },
        Uuid::new_v4(),
    )
    .await?;
    Ok(ResponseJson(ApiResponse::success(created)))
}

pub async fn update_session_agent(
    Extension(session): Extension<ChatSession>,
    State(deployment): State<DeploymentImpl>,
    axum::extract::Path((_session_id, session_agent_id)): axum::extract::Path<(Uuid, Uuid)>,
    Json(payload): Json<UpdateChatSessionAgentRequest>,
) -> Result<ResponseJson<ApiResponse<ChatSessionAgent>>, ApiError> {
    if session.status != ChatSessionStatus::Active {
        return Err(ApiError::Conflict("Chat session is archived".to_string()));
    }

    let Some(existing) =
        ChatSessionAgent::find_by_id(&deployment.db().pool, session_agent_id).await?
    else {
        return Err(ApiError::BadRequest(
            "Chat session agent not found".to_string(),
        ));
    };

    if existing.session_id != session.id {
        return Err(ApiError::Forbidden(
            "Chat session agent does not belong to this session".to_string(),
        ));
    }

    let workspace_path = match payload.workspace_path {
        Some(raw_path) => normalize_workspace_path(Some(raw_path)).await?,
        None => existing.workspace_path.clone(),
    };

    let allowed_skill_ids = payload
        .allowed_skill_ids
        .map(|skill_ids| normalize_allowed_skill_ids(Some(skill_ids)))
        .unwrap_or_else(|| existing.allowed_skill_ids.0.clone());

    if payload.member_name.is_some() && existing.project_member_id.is_some() {
        return Err(ApiError::BadRequest(
            "Project-linked member names must be changed through the project member API."
                .to_string(),
        ));
    }

    let workspace_changed = workspace_path != existing.workspace_path;
    let allowed_skills_changed = allowed_skill_ids != existing.allowed_skill_ids.0;
    let member_name = payload
        .member_name
        .as_deref()
        .map(utils::text::sanitize_member_handle)
        .filter(|name| !name.is_empty());
    let member_name_changed = member_name
        .as_deref()
        .is_some_and(|name| name != existing.member_name);

    if let Some(member_name) = member_name.as_deref()
        && session_has_duplicate_member_name(
            &deployment.db().pool,
            session.id,
            Some(existing.id),
            member_name,
        )
        .await?
    {
        return Err(ApiError::BadRequest(
            "An AI member with this name already exists in this session.".to_string(),
        ));
    }

    let updated = if workspace_changed {
        ChatSessionAgent::update_workspace_path(&deployment.db().pool, existing.id, workspace_path)
            .await?
    } else {
        existing.clone()
    };

    let updated = if allowed_skills_changed {
        ChatSessionAgent::update_allowed_skill_ids(
            &deployment.db().pool,
            updated.id,
            allowed_skill_ids,
        )
        .await?
    } else {
        updated
    };
    let updated = if member_name_changed {
        ChatSessionAgent::update_member_name(
            &deployment.db().pool,
            updated.id,
            member_name.expect("member name checked above"),
        )
        .await?
    } else {
        updated
    };

    let updated = if payload.model.is_some() || payload.failover.is_some() {
        if existing.project_member_id.is_some() {
            return Err(ApiError::BadRequest(
                "Project-linked members change their model or failover through the project member API."
                    .to_string(),
            ));
        }
        let current = updated.execution_config.0.clone().normalized();
        let mut next = if let Some(choice) = payload.model {
            let agent = db::models::chat_agent::ChatAgent::find_by_id(
                &deployment.db().pool,
                existing.agent_id,
            )
            .await?
            .ok_or_else(|| ApiError::BadRequest("Agent not found".to_string()))?;
            services::services::model_choice::config_with_choice(
                &agent,
                &current,
                choice.model_name,
                choice.thinking_effort,
            )
            .map_err(|err| ApiError::BadRequest(err.to_string()))?
        } else {
            current.clone()
        };
        let model_changed = next.model_name != current.model_name
            || next.thinking_effort != current.thinking_effort;
        if let Some(failover) = payload.failover {
            next.failover = failover.map(|f| f.normalized());
        }
        let next = next.normalized();
        if next == current {
            updated
        } else if model_changed {
            // Clearing the CLI session makes the next run start fresh with
            // the new model instead of resuming the old one.
            match ChatSessionAgent::update_execution_config_for_next_run(
                &deployment.db().pool,
                updated.id,
                None,
                next,
            )
            .await
            {
                Ok(row) => row,
                Err(sqlx::Error::RowNotFound) => {
                    return Err(ApiError::Conflict(
                        "This member is working. Change its model after the current run."
                            .to_string(),
                    ));
                }
                Err(err) => return Err(err.into()),
            }
        } else {
            ChatSessionAgent::update_execution_config(&deployment.db().pool, updated.id, next)
                .await?
        }
    } else {
        updated
    };

    Ok(ResponseJson(ApiResponse::success(updated)))
}

pub async fn delete_session_agent(
    Extension(session): Extension<ChatSession>,
    State(deployment): State<DeploymentImpl>,
    axum::extract::Path((_session_id, session_agent_id)): axum::extract::Path<(Uuid, Uuid)>,
) -> Result<ResponseJson<ApiResponse<()>>, ApiError> {
    let Some(existing) =
        ChatSessionAgent::find_by_id(&deployment.db().pool, session_agent_id).await?
    else {
        return Err(ApiError::BadRequest(
            "Chat session agent not found".to_string(),
        ));
    };

    if existing.session_id != session.id {
        return Err(ApiError::Forbidden(
            "Chat session agent does not belong to this session".to_string(),
        ));
    }

    services::services::approvals::executor_approvals::ExecutorApprovalBridge::cancel_for_session_agent(
        &deployment.db().pool,
        existing.id,
    )
    .await?;

    let rows = ChatSessionAgent::delete(&deployment.db().pool, existing.id).await?;
    if rows == 0 {
        return Err(ApiError::BadRequest(
            "Chat session agent not found".to_string(),
        ));
    }

    // If the removed member was the lead, reset both compatibility and authoritative IDs.
    if session.lead_session_agent_id == Some(existing.id)
        || (session.lead_session_agent_id.is_none()
            && session.lead_agent_id == Some(existing.agent_id))
    {
        let remaining_agents =
            ChatSessionAgent::find_all_for_session(&deployment.db().pool, session.id).await?;
        let new_lead_agent_id = remaining_agents.first().map(|sa| sa.agent_id);

        let update = UpdateChatSession {
            title: None,
            status: None,
            lead_agent_id: Some(new_lead_agent_id),
            lead_session_agent_id: Some(remaining_agents.first().map(|sa| sa.id)),
            summary_text: None,
            archive_ref: None,
            last_seen_diff_key: None,
            default_workspace_path: None,
            chat_input_mode: None,
            worktree_mode: None,
        };
        ChatSession::update(&deployment.db().pool, session.id, &update).await?;
    }

    Ok(ResponseJson(ApiResponse::success(())))
}

/// Stop a running agent
pub async fn stop_session_agent(
    Extension(session): Extension<ChatSession>,
    State(deployment): State<DeploymentImpl>,
    axum::extract::Path((_session_id, session_agent_id)): axum::extract::Path<(Uuid, Uuid)>,
) -> Result<ResponseJson<ApiResponse<()>>, ApiError> {
    // Check that session agent exists and belongs to this session
    let Some(existing) =
        ChatSessionAgent::find_by_id(&deployment.db().pool, session_agent_id).await?
    else {
        return Err(ApiError::BadRequest(
            "Chat session agent not found".to_string(),
        ));
    };

    if existing.session_id != session.id {
        return Err(ApiError::Forbidden(
            "Chat session agent does not belong to this session".to_string(),
        ));
    }

    // Stop the agent
    deployment
        .chat_runner()
        .stop_agent(session.id, session_agent_id)
        .await?;

    Ok(ResponseJson(ApiResponse::success(())))
}

/// Start a member's next run in a fresh CLI session, dropping the resumed
/// one. The chat history is kept, and the member still reads it from the
/// session context files; only the runtime's own accumulated context goes.
/// Refused while the member is running, so a run is never cut off.
pub async fn reset_session_agent_context(
    Extension(session): Extension<ChatSession>,
    State(deployment): State<DeploymentImpl>,
    axum::extract::Path((_session_id, session_agent_id)): axum::extract::Path<(Uuid, Uuid)>,
) -> Result<ResponseJson<ApiResponse<()>>, ApiError> {
    let Some(existing) =
        ChatSessionAgent::find_by_id(&deployment.db().pool, session_agent_id).await?
    else {
        return Err(ApiError::BadRequest(
            "Chat session agent not found".to_string(),
        ));
    };

    if existing.session_id != session.id {
        return Err(ApiError::Forbidden(
            "Chat session agent does not belong to this session".to_string(),
        ));
    }

    if !matches!(
        existing.state,
        ChatSessionAgentState::Idle | ChatSessionAgentState::Dead
    ) {
        return Err(ApiError::Conflict(
            "The member is busy; reset its context after the run ends".to_string(),
        ));
    }

    ChatSessionAgent::reset_runtime_state(
        &deployment.db().pool,
        session_agent_id,
        existing.state,
    )
    .await?;

    Ok(ResponseJson(ApiResponse::success(())))
}

/// Which CLI's conversations a member can continue, from its runner.
async fn member_cli_source(
    pool: &sqlx::SqlitePool,
    session_agent: &ChatSessionAgent,
) -> Result<Option<services::services::cli_sessions::CliSessionSource>, ApiError> {
    use executors::executors::BaseCodingAgent;
    use services::services::cli_sessions::CliSessionSource;
    let Some(agent) = ChatAgent::find_by_id(pool, session_agent.agent_id).await? else {
        return Err(ApiError::BadRequest("Agent not found".to_string()));
    };
    let config = services::services::member_execution::resolve_effective_member_execution_config(
        &agent,
        session_agent,
    )
    .map_err(|err| ApiError::BadRequest(err.to_string()))?;
    Ok(match config.runner_type {
        BaseCodingAgent::ClaudeCode => Some(CliSessionSource::ClaudeCode),
        BaseCodingAgent::Codex => Some(CliSessionSource::Codex),
        _ => None,
    })
}

async fn member_in_session(
    pool: &sqlx::SqlitePool,
    session: &ChatSession,
    session_agent_id: Uuid,
) -> Result<ChatSessionAgent, ApiError> {
    let Some(existing) = ChatSessionAgent::find_by_id(pool, session_agent_id).await? else {
        return Err(ApiError::BadRequest(
            "Chat session agent not found".to_string(),
        ));
    };
    if existing.session_id != session.id {
        return Err(ApiError::Forbidden(
            "Chat session agent does not belong to this session".to_string(),
        ));
    }
    Ok(existing)
}

/// The directory a member works in: its own, else the chat's default.
fn member_workspace(session: &ChatSession, member: &ChatSessionAgent) -> Option<String> {
    member
        .workspace_path
        .clone()
        .or_else(|| session.default_workspace_path.clone())
        .filter(|path| !path.trim().is_empty())
}

/// Both directories exist and resolve to the same place. A conversation
/// without a known folder, or a member without a workspace, never matches:
/// resuming would run one project's conversation in another's folder.
fn same_directory(a: Option<&str>, b: Option<&str>) -> bool {
    let (Some(a), Some(b)) = (a, b) else {
        return false;
    };
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// The member's CLI conversations that ran in its own workspace.
async fn cli_sessions_for_member(
    source: services::services::cli_sessions::CliSessionSource,
    workspace: Option<String>,
) -> Result<Vec<services::services::cli_sessions::CliSession>, ApiError> {
    tokio::task::spawn_blocking(move || {
        services::services::cli_sessions::list_local_sessions(source)
            .into_iter()
            .filter(|found| same_directory(found.cwd.as_deref(), workspace.as_deref()))
            .collect()
    })
    .await
    .map_err(|err| ApiError::BadRequest(err.to_string()))
}

#[derive(Debug, Serialize)]
pub struct MemberCliSessionsResponse {
    /// Claude Code or Codex; `None` when the member's CLI cannot resume.
    pub source: Option<services::services::cli_sessions::CliSessionSource>,
    pub workspace_path: Option<String>,
    pub sessions: Vec<services::services::cli_sessions::CliSession>,
}

/// Recent terminal conversations this member could continue.
pub async fn list_member_cli_sessions(
    Extension(session): Extension<ChatSession>,
    State(deployment): State<DeploymentImpl>,
    axum::extract::Path((_session_id, session_agent_id)): axum::extract::Path<(Uuid, Uuid)>,
) -> Result<ResponseJson<ApiResponse<MemberCliSessionsResponse>>, ApiError> {
    let pool = &deployment.db().pool;
    let member = member_in_session(pool, &session, session_agent_id).await?;
    let source = member_cli_source(pool, &member).await?;
    let workspace_path = member_workspace(&session, &member);
    let sessions = match source {
        Some(source) => cli_sessions_for_member(source, workspace_path.clone()).await?,
        None => Vec::new(),
    };
    Ok(ResponseJson(ApiResponse::success(MemberCliSessionsResponse {
        source,
        workspace_path,
        sessions,
    })))
}

#[derive(Debug, Deserialize)]
pub struct ResumeCliSessionRequest {
    pub id: String,
}

/// Point a member at a terminal conversation: its next run resumes it.
pub async fn resume_member_cli_session(
    Extension(session): Extension<ChatSession>,
    State(deployment): State<DeploymentImpl>,
    axum::extract::Path((_session_id, session_agent_id)): axum::extract::Path<(Uuid, Uuid)>,
    Json(payload): Json<ResumeCliSessionRequest>,
) -> Result<ResponseJson<ApiResponse<()>>, ApiError> {
    let pool = &deployment.db().pool;
    let member = member_in_session(pool, &session, session_agent_id).await?;
    if !matches!(
        member.state,
        ChatSessionAgentState::Idle | ChatSessionAgentState::Dead
    ) {
        return Err(ApiError::Conflict(
            "The member is busy; continue a conversation after the run ends".to_string(),
        ));
    }
    let Some(source) = member_cli_source(pool, &member).await? else {
        return Err(ApiError::BadRequest(
            "This member's CLI cannot continue terminal conversations".to_string(),
        ));
    };
    // Only an id the CLI itself lists for this member's workspace.
    let wanted = payload.id.trim().to_string();
    let found = cli_sessions_for_member(source, member_workspace(&session, &member))
        .await?
        .into_iter()
        .find(|candidate| candidate.id == wanted);
    let Some(found) = found else {
        return Err(ApiError::BadRequest(
            "That conversation is not a recent one from this member's workspace".to_string(),
        ));
    };
    // One conditional update: if the member started a run meanwhile,
    // nothing changes.
    if ChatSessionAgent::bind_agent_session_if_idle(pool, session_agent_id, &found.id)
        .await?
        .is_none()
    {
        return Err(ApiError::Conflict(
            "The member is busy; continue a conversation after the run ends".to_string(),
        ));
    }
    Ok(ResponseJson(ApiResponse::success(())))
}
