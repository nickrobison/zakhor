use crate::args::{SearchHybridArgs, SearchHybridResponse, SearchResult};
use crate::service::{ServiceError, ServiceResult};
use zakhor_search::IndexSyncManager;

/// Which index(es) a search may target.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SearchMode {
    /// Fuse lexical + semantic results by reciprocal rank.
    #[default]
    Hybrid,
    /// Lexical (BM25) only.
    Lexical,
    /// Semantic (embedding) only.
    Semantic,
}

/// Request for the shared search operation.
#[derive(Debug, Clone)]
pub struct SearchRequest {
    /// Raw query text.
    pub query: String,
    /// Maximum number of results.
    pub limit: u32,
    /// Which index(es) to search.
    pub mode: SearchMode,
}

/// Clamp `limit` into `1..=100`.
pub fn clamp_limit(limit: u32) -> u32 {
    limit.clamp(1, 100)
}

/// Run hybrid/lexical/semantic search over the sync manager's indexes.
///
/// Fails with [`ServiceError::Unavailable`] when the manager is not
/// configured, so callers report a real error instead of an empty success.
/// When indexes are available the result carries a warning when semantic
/// search is disabled, so a lexical-only answer is never presented as an
/// untagged full search.
pub fn search(
    sync_mgr: Option<&IndexSyncManager>,
    req: &SearchRequest,
) -> ServiceResult<SearchHybridResponse> {
    let query_text = req.query.trim();
    if query_text.is_empty() {
        return Err(ServiceError::bad_request("q is required"));
    }
    let Some(mgr) = sync_mgr else {
        return Err(ServiceError::unavailable(
            "Indexes not available: index sync manager is not configured",
        ));
    };

    let limit = clamp_limit(req.limit) as usize;
    let docs = match req.mode {
        SearchMode::Hybrid => {
            crate::tools::hybrid_search(mgr, query_text, limit).map_err(ServiceError::internal)?
        }
        SearchMode::Lexical => mgr
            .lexical
            .search(query_text, limit)
            .map_err(|e| ServiceError::internal(format!("Lexical search failed: {e}")))?,
        SearchMode::Semantic => mgr
            .semantic_search(query_text, limit)
            .map_err(|e| ServiceError::internal(format!("Semantic search failed: {e}")))?,
    };

    let results = docs
        .into_iter()
        .map(|doc| SearchResult {
            id: doc.id,
            score: doc.score,
            text: doc.text,
            kind: doc.kind,
        })
        .collect::<Vec<_>>();
    let count = results.len() as u64;

    let response = SearchHybridResponse {
        results,
        count,
        warning: None,
    };

    let response = if !mgr.semantic_enabled() {
        SearchHybridResponse {
            warning: Some(
                "Semantic search is disabled, so this ranked lexically only and will miss \
                 paraphrases. Enable it with `enabled = true` under `[embedding]` in \
                 zakhor.toml."
                    .to_string(),
            ),
            ..response
        }
    } else {
        response
    };

    Ok(response)
}

impl SearchRequest {
    /// Build a request from the transport's argument struct.
    pub fn from_args(args: &SearchHybridArgs) -> Self {
        Self {
            query: args.query.clone(),
            limit: args.limit,
            mode: SearchMode::Hybrid,
        }
    }
}
