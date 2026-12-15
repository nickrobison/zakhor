use std::sync::Arc;

use crate::service::{ServiceError, ServiceResult};
use zakhor_search::IndexSyncManager;

/// Rebuild both indexes from the tracker connection.
///
/// `rebuild_all` is blocking and takes the connection by shared reference, so
/// the caller is responsible for running it on a blocking task. The service
/// reports conflict as `ServiceError::Conflict` and store failures as
/// `ServiceError::Internal`; the transport decides whether that conflict is a
/// `409` or a tool error.
pub fn rebuild(sync_mgr: &IndexSyncManager, conn: &tracker::SparqlConnection) -> ServiceResult<()> {
    if sync_mgr.is_rebuild_in_progress() {
        return Err(ServiceError::conflict(
            "Rebuild already in progress; wait for the current rebuild to finish",
        ));
    }

    sync_mgr
        .rebuild_all(conn)
        .map_err(|e| ServiceError::internal(format!("Index rebuild failed: {e}")))
}

/// Snapshot of index health returned by the status operation.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct IndexStatus {
    pub rebuild_in_progress: bool,
    pub lexical_docs: u64,
    pub semantic_vectors: usize,
    pub last_rebuild_at_ms: Option<u64>,
    pub indexes_available: bool,
}

/// Read index health without mutating state.
pub fn status(sync_mgr: Option<&Arc<IndexSyncManager>>) -> IndexStatus {
    let Some(sync_mgr) = sync_mgr else {
        return IndexStatus::default();
    };

    let rebuild_in_progress = sync_mgr.is_rebuild_in_progress();
    let lexical_docs = sync_mgr.lexical.num_docs().unwrap_or(0);
    let semantic_vectors = sync_mgr.semantic_len();
    let last_rebuild_at_ms = sync_mgr.last_rebuild_ms();
    let indexes_available = lexical_docs > 0 || semantic_vectors > 0;

    IndexStatus {
        rebuild_in_progress,
        lexical_docs,
        semantic_vectors,
        last_rebuild_at_ms,
        indexes_available,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_status_without_manager_is_default() {
        let status = status(None);
        assert!(!status.rebuild_in_progress);
        assert_eq!(status.lexical_docs, 0);
        assert_eq!(status.semantic_vectors, 0);
        assert_eq!(status.last_rebuild_at_ms, None);
        assert!(!status.indexes_available);
    }
}
