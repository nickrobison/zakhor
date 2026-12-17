use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::{tool, tool_router};
use std::time::Instant;
use tracing::info_span;

use crate::args::{SearchHybridArgs, SearchHybridResponse};
use crate::handler::{MemoryHandler, args_hash};
use crate::service::{SearchMode, SearchRequest, search};

#[tool_router(router = tool_router_search_hybrid, vis = "pub(crate)")]
impl MemoryHandler {
    #[tool(
        description = "Search stored memories by relevance, combining lexical (BM25) and \
                       optional semantic (embedding) indexes with RRF fusion. Reports a warning \
                       when semantic search is disabled and results are lexical-only."
    )]
    async fn search_hybrid(
        &self,
        Parameters(args): Parameters<SearchHybridArgs>,
    ) -> Result<Json<SearchHybridResponse>, String> {
        let span = info_span!(
            "mcp_tool",
            tool = "search_hybrid",
            correlation_id = crate::new_correlation_id().to_string(),
            args_hash = %args_hash(&args),
            duration_ms = tracing::field::Empty,
            result = tracing::field::Empty,
        );
        let _guard = span.enter();
        let start = Instant::now();

        let request = SearchRequest {
            query: args.query.clone(),
            limit: args.limit,
            mode: SearchMode::Hybrid,
        };

        // Index lookups are synchronous; run them on the blocking pool so
        // the async runtime is not blocked.
        let sync_mgr = self.sync_mgr.clone();
        let result: Result<Json<SearchHybridResponse>, String> =
            tokio::task::spawn_blocking(move || {
                crate::service::run(|| {
                    let response = search(sync_mgr.as_deref(), &request)?;
                    Ok(Json(response))
                })
            })
            .await
            .unwrap_or_else(|e| Err(format!("Search task join error: {e}")));

        let duration_ms = start.elapsed().as_secs_f64() * 1000.0;
        let result_label = if result.is_ok() { "success" } else { "error" };
        span.record("result", result_label);
        span.record("duration_ms", duration_ms);
        match &result {
            Ok(resp) => {
                let count = resp.0.count;
                let query = &args.query;
                let has_warning = resp.0.warning.is_some();
                let detail = if has_warning { " (with warning)" } else { "" };
                tracing::info!(
                    query = %query,
                    count = count,
                    "search_hybrid: {count} results for \"{query}\" in {duration_ms:.1}ms{detail}"
                );
                if let Some(w) = &resp.0.warning {
                    tracing::warn!("search_hybrid warning: {w}");
                }
            }
            Err(e) => tracing::warn!(
                error = %e,
                "search_hybrid failed: {e}"
            ),
        }
        result
    }
}
