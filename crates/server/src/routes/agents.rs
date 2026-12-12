use std::path::PathBuf;

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    response::Json as ResponseJson,
    routing::{get, patch, post},
};
use deployment::Deployment;
use executors::executors::BaseCodingAgent;
use serde::Deserialize;
use services::services::agent_runtime::{
    AgentRuntimeDiagnostics, AgentRuntimeError, AgentRuntimeListResponse,
    AgentRuntimeRefreshResponse, AgentRuntimeStatus, UpdateAgentRuntimeConfig,
    list_runtime_statuses, refresh_runtime_discovery, refresh_runtime_statuses,
    resolve_runtime_probe_dir, runtime_diagnostics, update_runtime_config,
};
use utils::response::ApiResponse;

use crate::{DeploymentImpl, error::ApiError};

pub fn router() -> Router<DeploymentImpl> {
    Router::new()
        .route("/agents/runtime", get(get_runtime))
        .route("/agents/quota", get(get_quota))
        .route(
            "/agents/quota/{scope_key}/reset-cooldown",
            post(reset_quota_cooldown),
        )
        .route("/agents/runtime/refresh", post(refresh_runtime_heavy))
        .route("/agents/runtime/refresh/heavy", post(refresh_runtime_heavy))
        .route("/agents/runtime/refresh/light", post(refresh_runtime_light))
        .route("/agents/runtime/{runner}", patch(patch_runtime_config))
        .route(
            "/agents/runtime/{runner}/diagnostics",
            get(get_runtime_diagnostics),
        )
        .route("/agents/model-catalog/{runner}", get(get_model_catalog))
}

/// Models and thinking-effort levels this machine offers for one runner.
async fn get_model_catalog(
    Path(runner): Path<BaseCodingAgent>,
) -> Result<ResponseJson<ApiResponse<executors::model_catalog::ModelCatalog>>, ApiError> {
    Ok(ResponseJson(ApiResponse::success(
        services::services::model_choice::catalog_for(runner).await,
    )))
}

#[derive(Debug, Default, Deserialize)]
struct RuntimeDiagnosticsQuery {
    workspace_path: Option<PathBuf>,
    auth_method_id: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct RuntimeRefreshQuery {
    workspace_path: Option<PathBuf>,
}

#[derive(Debug, Default, Deserialize)]
struct QuotaQuery {
    /// Re-read quota sources that are otherwise refreshed only after a run.
    #[serde(default)]
    refresh: bool,
}

/// Three-tier subscription quota & learned rate-limit state across CLIs.
async fn get_quota(
    State(deployment): State<DeploymentImpl>,
    Query(query): Query<QuotaQuery>,
) -> Result<ResponseJson<ApiResponse<Vec<services::services::quota::RuntimeQuota>>>, ApiError> {
    if query.refresh {
        services::services::quota::mark_agy_usage_stale();
    }
    let quotas = services::services::quota::all_quotas_with_db(&deployment.db().pool).await;
    Ok(ResponseJson(ApiResponse::success(quotas)))
}

async fn reset_quota_cooldown(
    State(deployment): State<DeploymentImpl>,
    Path(scope_key): Path<String>,
) -> Result<ResponseJson<ApiResponse<bool>>, ApiError> {
    let cleared = db::models::runtime_quota_state::RuntimeQuotaState::clear_cooldown(
        &deployment.db().pool,
        &scope_key,
    )
    .await?;
    Ok(ResponseJson(ApiResponse::success(cleared)))
}

async fn get_runtime() -> Result<ResponseJson<ApiResponse<AgentRuntimeListResponse>>, ApiError> {
    let response = list_runtime_statuses()
        .await
        .map_err(api_error_from_runtime)?;
    Ok(ResponseJson(ApiResponse::success(response)))
}

async fn refresh_runtime_heavy(
    Query(query): Query<RuntimeRefreshQuery>,
) -> Result<ResponseJson<ApiResponse<AgentRuntimeRefreshResponse>>, ApiError> {
    let probe_dir = resolve_runtime_probe_dir(query.workspace_path.as_deref())
        .map_err(api_error_from_runtime)?;
    let response = refresh_runtime_discovery(&probe_dir)
        .await
        .map_err(api_error_from_runtime)?;
    Ok(ResponseJson(ApiResponse::success(response)))
}

async fn refresh_runtime_light()
-> Result<ResponseJson<ApiResponse<AgentRuntimeRefreshResponse>>, ApiError> {
    let response = refresh_runtime_statuses()
        .await
        .map_err(api_error_from_runtime)?;
    Ok(ResponseJson(ApiResponse::success(response)))
}

async fn patch_runtime_config(
    Path(runner): Path<BaseCodingAgent>,
    Json(payload): Json<UpdateAgentRuntimeConfig>,
) -> Result<ResponseJson<ApiResponse<AgentRuntimeStatus>>, ApiError> {
    let response = update_runtime_config(runner, payload).map_err(api_error_from_runtime)?;
    Ok(ResponseJson(ApiResponse::success(response)))
}

async fn get_runtime_diagnostics(
    Path(runner): Path<BaseCodingAgent>,
    Query(query): Query<RuntimeDiagnosticsQuery>,
) -> Result<ResponseJson<ApiResponse<AgentRuntimeDiagnostics>>, ApiError> {
    let probe_dir = resolve_runtime_probe_dir(query.workspace_path.as_deref())
        .map_err(api_error_from_runtime)?;
    let response = runtime_diagnostics(runner, &probe_dir, query.auth_method_id.as_deref())
        .await
        .map_err(api_error_from_runtime)?;
    Ok(ResponseJson(ApiResponse::success(response)))
}

fn api_error_from_runtime(err: AgentRuntimeError) -> ApiError {
    match err {
        AgentRuntimeError::InvalidEnvKey(_)
        | AgentRuntimeError::UnknownRunner(_)
        | AgentRuntimeError::InvalidWorkspacePath(_) => ApiError::BadRequest(err.to_string()),
        AgentRuntimeError::Io(err) => ApiError::Io(err),
        AgentRuntimeError::Json(err) => ApiError::BadRequest(err.to_string()),
        AgentRuntimeError::Profile(executors::profile::ProfileError::Io(err)) => ApiError::Io(err),
        AgentRuntimeError::Profile(err) => ApiError::BadRequest(err.to_string()),
    }
}
