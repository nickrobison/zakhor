use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::{tool, tool_router};
use std::time::Instant;
use tracing::info_span;

use crate::args::{TraverseGraphArgs, TraverseGraphResponse};
use crate::handler::{MemoryHandler, args_hash};

#[tool_router(router = tool_router_traverse_graph, vis = "pub(crate)")]
impl MemoryHandler {
    #[tool(
        description = "Traverse the memory graph from a starting node. `edge_types` filters by \
                       predicate IRI (pass [] for no filter), `depth` is the number of hops. \
                       Only the Zakhor memory vocabulary is expanded, so schema and ontology \
                       axioms are not walked. Results are capped; `truncated` is true when the \
                       cap was reached, meaning the result set is incomplete."
    )]
    async fn traverse_graph(
        &self,
        Parameters(args): Parameters<TraverseGraphArgs>,
    ) -> Result<Json<TraverseGraphResponse>, String> {
        let span = info_span!(
            "mcp_tool",
            tool = "traverse_graph",
            correlation_id = crate::new_correlation_id().to_string(),
            args_hash = %args_hash(&args),
            duration_ms = tracing::field::Empty,
            result = tracing::field::Empty,
        );
        let _guard = span.enter();
        let start = Instant::now();

        // Traversal is synchronous Tracker work; run it on the blocking pool
        // so the async runtime is not blocked.
        let conn = self.conn.clone();
        let start_id = args.start_id.clone();
        let depth = args.depth;
        let edge_types = args.edge_types.clone();
        let result: Result<Json<TraverseGraphResponse>, String> =
            tokio::task::spawn_blocking(move || {
                crate::service::traverse_graph(&conn, &start_id, depth, &edge_types)
                    .map(Json)
                    .map_err(|error| error.to_string())
            })
            .await
            .unwrap_or_else(|e| Err(format!("traverse_graph task join error: {e}")));

        let duration_ms = start.elapsed().as_secs_f64() * 1000.0;
        let result_label = if result.is_ok() { "success" } else { "error" };
        span.record("result", result_label);
        span.record("duration_ms", duration_ms);
        match &result {
            Ok(resp) => {
                let truncated = resp.0.truncated;
                let count = resp.0.count;
                tracing::info!(
                    start = %args.start_id,
                    count = count,
                    truncated = truncated,
                    "traverse_graph: {count} triples from \"{}\" in {duration_ms:.1}ms",
                    args.start_id
                );
            }
            Err(e) => tracing::warn!(
                error = %e,
                "traverse_graph failed: {e}"
            ),
        }
        result
    }
}
