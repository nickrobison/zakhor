use axum::{Json, extract::State};
use serde::Serialize;
use std::sync::Arc;
use zakhor_search::IndexSyncManager;

use super::ApiState;
use crate::api::error::{ApiError, ApiResult};

// ---------------------------------------------------------------------------
// Response types
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct RebuildResponse {
    pub status: String,
    pub message: String,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct AdminStatusResponse {
    pub rebuild_in_progress: bool,
    pub lexical_docs: u64,
    pub semantic_vectors: usize,
    pub last_rebuild_at_ms: Option<u64>,
    pub last_rebuild_error: Option<String>,
    pub indexes_available: bool,
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

#[utoipa::path(
    post,
    path = "/api/v1/admin/rebuild-indexes",
    responses(
        (status = 200, description = "Rebuild completed", body = RebuildResponse),
        (status = 409, description = "Rebuild already in progress", body = crate::api::error::ErrorBody),
        (status = 500, description = "Rebuild failed", body = crate::api::error::ErrorBody)
    )
)]
pub async fn rebuild_indexes(State(state): State<ApiState>) -> ApiResult<Json<RebuildResponse>> {
    let sync_arc: Arc<IndexSyncManager> = state
        .sync_manager()
        .ok_or_else(|| ApiError::internal("Index sync manager not configured"))?
        .clone();

    // Check before spawning so the common conflict case does not pay for a
    // task; `service::rebuild::rebuild` re-checks to stay race-safe.
    if sync_arc.is_rebuild_in_progress() {
        return Err(ApiError::conflict(
            "Rebuild already in progress; wait for the current rebuild to finish",
        ));
    }

    // The rebuild is synchronous (index rebuilds from Tracker); run it on the
    // blocking pool and await it, so the response reflects completion.
    let conn = state.connection().clone();
    let result =
        tokio::task::spawn_blocking(move || crate::service::rebuild::rebuild(&sync_arc, &conn))
            .await
            .map_err(|e| ApiError::internal(format!("Rebuild task failed: {e}")))?;
    result.map_err(ApiError::from)?;

    Ok(Json(RebuildResponse {
        status: "completed".to_string(),
        message: "Index rebuild finished".to_string(),
    }))
}

#[utoipa::path(
    get,
    path = "/api/v1/admin/status",
    responses(
        (status = OK, description = "Admin status", body = AdminStatusResponse)
    )
)]
pub async fn admin_status(State(state): State<ApiState>) -> ApiResult<Json<AdminStatusResponse>> {
    let sync_arc = state.sync_manager().cloned();
    let Some(sync_arc) = sync_arc else {
        return Ok(Json(AdminStatusResponse {
            rebuild_in_progress: false,
            lexical_docs: 0,
            semantic_vectors: 0,
            last_rebuild_at_ms: None,
            last_rebuild_error: None,
            indexes_available: false,
        }));
    };

    // Reading index health is synchronous (index metadata access); run it on
    // the blocking pool.
    let result = tokio::task::spawn_blocking(move || -> ApiResult<Json<AdminStatusResponse>> {
        let rebuild_in_progress = sync_arc.is_rebuild_in_progress();
        let lexical_docs = sync_arc
            .lexical
            .num_docs()
            .map_err(|e| ApiError::internal(format!("Lexical index unavailable: {e}")))?;
        let semantic_vectors = sync_arc.semantic_len();
        let last_rebuild_at_ms = sync_arc.last_rebuild_ms();
        let last_rebuild_error = sync_arc.last_rebuild_error();
        let indexes_available = lexical_docs > 0 || semantic_vectors > 0;
        Ok(Json(AdminStatusResponse {
            rebuild_in_progress,
            lexical_docs,
            semantic_vectors,
            last_rebuild_at_ms,
            last_rebuild_error,
            indexes_available,
        }))
    })
    .await
    .map_err(|e| ApiError::internal(format!("Admin status task failed: {e}")))?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_rebuild_response() {
        let r = RebuildResponse {
            status: "completed".into(),
            message: "Index rebuild finished".into(),
        };
        assert_eq!(r.status, "completed");
    }

    #[test]
    fn test_admin_status_response_defaults() {
        let r = AdminStatusResponse {
            rebuild_in_progress: false,
            lexical_docs: 0,
            semantic_vectors: 0,
            last_rebuild_at_ms: None,
            last_rebuild_error: None,
            indexes_available: false,
        };
        assert!(!r.indexes_available);
        assert!(!r.rebuild_in_progress);
        assert_eq!(r.lexical_docs, 0);
    }
}
