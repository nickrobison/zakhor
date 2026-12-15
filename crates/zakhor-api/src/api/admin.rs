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
        (status = 202, description = "Rebuild accepted", body = RebuildResponse),
        (status = 409, description = "Rebuild already in progress", body = crate::api::error::ErrorBody),
        (status = 500, description = "Sync manager not enabled", body = crate::api::error::ErrorBody)
    )
)]
pub async fn rebuild_indexes(State(state): State<ApiState>) -> ApiResult<Json<RebuildResponse>> {
    let sync_arc: Arc<IndexSyncManager> = state
        .sync_manager()
        .ok_or_else(|| ApiError::internal("Index sync manager not configured"))?
        .clone();

    // Fire-and-forget: the conflict check and store call both live in the shared
    // service, so HTTP and MCP observe identical rebuild semantics (only the
    // delivery differs — HTTP accepts a `202` before it finishes).
    let state_for_bg = state.clone();
    tokio::task::spawn_blocking(move || {
        if let Err(error) = crate::service::rebuild::rebuild(&sync_arc, state_for_bg.connection()) {
            tracing::warn!("Index rebuild failed: {error}");
        }
    });

    Ok(Json(RebuildResponse {
        status: "accepted".to_string(),
        message: "Index rebuild started".to_string(),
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
    let Some(sync_arc): Option<Arc<IndexSyncManager>> = state.sync_manager().cloned() else {
        return Ok(Json(AdminStatusResponse {
            rebuild_in_progress: false,
            lexical_docs: 0,
            semantic_vectors: 0,
            last_rebuild_at_ms: None,
            last_rebuild_error: None,
            indexes_available: false,
        }));
    };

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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_rebuild_response() {
        let r = RebuildResponse {
            status: "accepted".into(),
            message: "started".into(),
        };
        assert_eq!(r.status, "accepted");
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
