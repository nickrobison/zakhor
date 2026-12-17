use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::{tool, tool_router};
use std::time::Instant;
use tracing::info_span;

use crate::args::{QueryEntitiesArgs, QueryEntitiesResponse};
use crate::handler::{MemoryHandler, args_hash};
use crate::service::query_entities;

#[tool_router(router = tool_router_query_entities, vis = "pub(crate)")]
impl MemoryHandler {
    #[tool(description = "Query entities by label pattern in the knowledge graph")]
    async fn query_entities(
        &self,
        Parameters(args): Parameters<QueryEntitiesArgs>,
    ) -> Result<Json<QueryEntitiesResponse>, String> {
        let span = info_span!(
            "mcp_tool",
            tool = "query_entities",
            correlation_id = crate::new_correlation_id().to_string(),
            args_hash = %args_hash(&args),
            duration_ms = tracing::field::Empty,
            result = tracing::field::Empty,
        );
        let _guard = span.enter();
        let start = Instant::now();

        // Entity lookup is synchronous; run it on the blocking pool.
        let conn = self.conn.clone();
        let pattern = args.pattern.clone();
        let limit = args.limit;
        let result: Result<Json<QueryEntitiesResponse>, String> =
            tokio::task::spawn_blocking(move || {
                crate::service::run(|| query_entities(&conn, &pattern, limit)).map(Json)
            })
            .await
            .unwrap_or_else(|e| Err(format!("query_entities task join error: {e}")));

        let duration_ms = start.elapsed().as_secs_f64() * 1000.0;
        let result_label = if result.is_ok() { "success" } else { "error" };
        span.record("result", result_label);
        span.record("duration_ms", duration_ms);
        match &result {
            Ok(resp) => {
                let count = resp.0.count;
                let pattern = &args.pattern;
                tracing::info!(
                    pattern = %pattern,
                    count = count,
                    "query_entities: {count} results for pattern \"{pattern}\" in {duration_ms:.1}ms"
                );
            }
            Err(e) => tracing::warn!(
                error = %e,
                "query_entities failed: {e}"
            ),
        }
        result
    }
}
