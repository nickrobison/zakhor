//! Project API endpoints

use axum::{Json, extract::State};
use serde::Serialize;
use utoipa::ToSchema;
use zakhor_common::vocab::{ProjectUri, RepositoryUri};
use zakhor_model::ranking::ScoredEntity;

use super::ApiState;
use crate::api::error::{ApiError, ApiResult};

#[derive(Debug, Serialize, ToSchema)]
pub struct ProjectItem {
    #[schema(value_type = String)]
    pub uri: ProjectUri,
    pub label: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ProjectListResponse {
    pub projects: Vec<ProjectItem>,
    pub count: usize,
}

#[utoipa::path(
    get,
    path = "/api/v1/projects",
    responses(
        (status = OK, description = "List all projects", body = ProjectListResponse),
    )
)]
pub async fn list_projects(State(state): State<ApiState>) -> ApiResult<Json<ProjectListResponse>> {
    // Project listing is synchronous SPARQL work; run it on the blocking pool.
    let state = state.clone();
    let result =
        tokio::task::spawn_blocking(move || crate::project::list_projects(state.connection()))
            .await
            .map_err(|e| ApiError::internal(format!("Project query task failed: {e}")))?;
    let projects = result.map_err(ApiError::internal)?;
    let items: Vec<ProjectItem> = projects
        .into_iter()
        // list_projects already drops rows whose stored URI will not parse.
        .map(|p| ProjectItem {
            uri: p.uri,
            label: p.name,
        })
        .collect();
    let count = items.len();
    Ok(Json(ProjectListResponse {
        projects: items,
        count,
    }))
}

#[utoipa::path(
    get,
    path = "/api/v1/ranking/importance",
    responses(
        (status = OK, description = "Graph importance ranking"),
    )
)]
pub async fn ranking_importance(
    State(state): State<ApiState>,
) -> ApiResult<Json<Vec<ScoredEntity>>> {
    let result = tokio::task::spawn_blocking({
        let conn = state.connection().clone();
        move || zakhor_model::ranking::compute_importance(&conn)
    })
    .await
    .map_err(|e| ApiError::internal(format!("Ranking task failed: {e}")))?;
    let result = result.map_err(ApiError::internal)?;
    Ok(Json(result))
}

#[derive(Debug, Serialize, ToSchema)]
pub struct RepositoryItem {
    #[schema(value_type = String)]
    pub uri: RepositoryUri,
    pub label: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct RepositoryListResponse {
    pub repositories: Vec<RepositoryItem>,
    pub count: usize,
}

#[utoipa::path(
    get,
    path = "/api/v1/repositories",
    responses(
        (status = OK, description = "List all repositories", body = RepositoryListResponse),
    )
)]
pub async fn list_repositories(
    State(state): State<ApiState>,
) -> ApiResult<Json<RepositoryListResponse>> {
    // Repository listing is synchronous SPARQL work; run it on the blocking pool.
    let state = state.clone();
    let result =
        tokio::task::spawn_blocking(move || crate::project::list_repositories(state.connection()))
            .await
            .map_err(|e| ApiError::internal(format!("Repository query task failed: {e}")))?;
    let repositories = result.map_err(ApiError::internal)?;
    let items: Vec<RepositoryItem> = repositories
        .into_iter()
        // list_repositories already drops rows whose stored URI will not parse.
        .map(|r| RepositoryItem {
            uri: r.uri,
            label: r.name,
        })
        .collect();
    let count = items.len();
    Ok(Json(RepositoryListResponse {
        repositories: items,
        count,
    }))
}
