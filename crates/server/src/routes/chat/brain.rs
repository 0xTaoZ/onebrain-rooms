//! The team brain as files: overview with token cost, file contents,
//! per-file history from git, old versions, restore and search.

use axum::{
    Json,
    extract::{Query, State},
    response::Json as ResponseJson,
};
use deployment::Deployment;
use serde::{Deserialize, Serialize};
use services::services::{
    brain::{self, BrainChange, BrainOverview, BrainSearchHit},
    brain_import::{
        self, AdoptDecisionRequest, AdoptDecisionResponse, BrainImportApplyRequest,
        BrainImportApplyResponse, BrainImportScanResponse,
    },
    brain_recall::{
        self, BrainRecallForgetRequest, BrainRecallForgetResponse, BrainRecallIngestResponse,
        BrainRecallPromoteRequest, BrainRecallPromoteResponse, BrainRecallSearchResponse,
        BrainRecallStats, SearchQueryOptions,
    },
};
use ts_rs::TS;
use utils::response::ApiResponse;

use crate::{DeploymentImpl, error::ApiError};

#[derive(Debug, Deserialize)]
pub struct BrainPathQuery {
    pub path: String,
    pub commit: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct BrainSearchQuery {
    pub q: String,
}

#[derive(Debug, Deserialize, TS)]
pub struct BrainRestoreRequest {
    pub path: String,
    pub commit: String,
}

#[derive(Debug, Serialize, TS)]
pub struct BrainFileContent {
    pub path: String,
    pub text: String,
    pub history: Vec<BrainChange>,
}

fn bad(err: impl std::fmt::Display) -> ApiError {
    ApiError::BadRequest(err.to_string())
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, brain::BrainError> + Send + 'static,
) -> Result<T, ApiError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(bad)?
        .map_err(bad)
}

pub async fn get_brain() -> Result<ResponseJson<ApiResponse<BrainOverview>>, ApiError> {
    let overview = blocking(|| {
        let dir = brain::brain_dir();
        brain::ensure_brain(&dir)?;
        brain::overview(&dir)
    })
    .await?;
    Ok(ResponseJson(ApiResponse::success(overview)))
}

/// A file's text (or its text at `commit`) plus who changed it and when.
pub async fn get_brain_file(
    Query(query): Query<BrainPathQuery>,
) -> Result<ResponseJson<ApiResponse<BrainFileContent>>, ApiError> {
    let file = blocking(move || {
        let dir = brain::brain_dir();
        let text = match query.commit.as_deref() {
            Some(commit) => brain::read_at(&dir, &query.path, commit)?,
            None => brain::read(&dir, &query.path)?,
        };
        let history = brain::history(&dir, &query.path, 50)?;
        Ok(BrainFileContent {
            path: query.path,
            text,
            history,
        })
    })
    .await?;
    Ok(ResponseJson(ApiResponse::success(file)))
}

pub async fn restore_brain_file(
    Json(request): Json<BrainRestoreRequest>,
) -> Result<ResponseJson<ApiResponse<()>>, ApiError> {
    blocking(move || brain::restore(&brain::brain_dir(), &request.path, &request.commit)).await?;
    Ok(ResponseJson(ApiResponse::success(())))
}

pub async fn search_brain(
    Query(query): Query<BrainSearchQuery>,
) -> Result<ResponseJson<ApiResponse<Vec<BrainSearchHit>>>, ApiError> {
    let hits = blocking(move || Ok(brain::search(&brain::brain_dir(), &query.q, 100))).await?;
    Ok(ResponseJson(ApiResponse::success(hits)))
}

pub async fn scan_brain_import()
-> Result<ResponseJson<ApiResponse<BrainImportScanResponse>>, ApiError> {
    let response = blocking(move || {
        let dir = brain::brain_dir();
        brain::ensure_brain(&dir)?;
        Ok(brain_import::scan_local_sources(&dir))
    })
    .await?;
    Ok(ResponseJson(ApiResponse::success(response)))
}

pub async fn apply_brain_import(
    Json(request): Json<BrainImportApplyRequest>,
) -> Result<ResponseJson<ApiResponse<BrainImportApplyResponse>>, ApiError> {
    let response =
        blocking(move || brain_import::apply_import(&brain::brain_dir(), request.items)).await?;
    Ok(ResponseJson(ApiResponse::success(response)))
}

pub async fn adopt_brain_decision(
    Json(request): Json<AdoptDecisionRequest>,
) -> Result<ResponseJson<ApiResponse<AdoptDecisionResponse>>, ApiError> {
    let response =
        blocking(move || brain_import::adopt_decision(&brain::brain_dir(), request)).await?;
    Ok(ResponseJson(ApiResponse::success(response)))
}

#[derive(Debug, Deserialize)]
pub struct BrainRecallSearchQuery {
    pub q: String,
    pub limit: Option<usize>,
    pub agent: Option<String>,
    pub project: Option<String>,
    pub since: Option<String>,
    pub context: Option<bool>,
    pub include_private: Option<bool>,
}

pub async fn get_brain_recall_stats()
-> Result<ResponseJson<ApiResponse<BrainRecallStats>>, ApiError> {
    let db_path = brain_recall::recall_db_path();
    let pool = brain_recall::open_recall_pool(&db_path)
        .await
        .map_err(bad)?;
    let stats = brain_recall::get_stats(&pool, &db_path)
        .await
        .map_err(bad)?;
    Ok(ResponseJson(ApiResponse::success(stats)))
}

pub async fn ingest_brain_recall(
    State(deployment): State<DeploymentImpl>,
) -> Result<ResponseJson<ApiResponse<BrainRecallIngestResponse>>, ApiError> {
    let db_path = brain_recall::recall_db_path();
    let pool = brain_recall::open_recall_pool(&db_path)
        .await
        .map_err(bad)?;
    let result = brain_recall::ingest_all(&pool, Some(&deployment.db().pool))
        .await
        .map_err(bad)?;
    Ok(ResponseJson(ApiResponse::success(result)))
}

pub async fn search_brain_recall(
    Query(query): Query<BrainRecallSearchQuery>,
) -> Result<ResponseJson<ApiResponse<BrainRecallSearchResponse>>, ApiError> {
    let db_path = brain_recall::recall_db_path();
    let pool = brain_recall::open_recall_pool(&db_path)
        .await
        .map_err(bad)?;
    let result = brain_recall::search_recall(
        &pool,
        &query.q,
        SearchQueryOptions {
            limit: query.limit.unwrap_or(10),
            agent: query.agent.as_deref(),
            project: query.project.as_deref(),
            since: query.since.as_deref(),
            include_context: query.context.unwrap_or(true),
            include_private: query.include_private.unwrap_or(false),
        },
    )
    .await
    .map_err(bad)?;
    Ok(ResponseJson(ApiResponse::success(result)))
}

pub async fn forget_brain_recall(
    Json(request): Json<BrainRecallForgetRequest>,
) -> Result<ResponseJson<ApiResponse<BrainRecallForgetResponse>>, ApiError> {
    let db_path = brain_recall::recall_db_path();
    let pool = brain_recall::open_recall_pool(&db_path)
        .await
        .map_err(bad)?;
    let result = brain_recall::forget_session(&pool, &request.session_id)
        .await
        .map_err(bad)?;
    Ok(ResponseJson(ApiResponse::success(result)))
}

pub async fn promote_brain_recall(
    Json(request): Json<BrainRecallPromoteRequest>,
) -> Result<ResponseJson<ApiResponse<BrainRecallPromoteResponse>>, ApiError> {
    let result =
        blocking(move || brain_recall::promote_to_rule(&brain::brain_dir(), request)).await?;
    Ok(ResponseJson(ApiResponse::success(result)))
}
