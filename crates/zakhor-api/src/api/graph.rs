use axum::{Json, extract::Query, extract::State};
use serde::Deserialize;

use super::ApiState;
use crate::api::error::{ApiError, ApiResult};
use crate::server::TraverseGraphResponse;
use crate::service::traverse_graph as run_traverse_graph;

#[derive(Debug, Deserialize, utoipa::IntoParams)]
pub struct GraphQuery {
    start_id: String,
    #[serde(default = "default_depth")]
    depth: u32,
    edge_types: Option<String>,
}

fn default_depth() -> u32 {
    1
}

fn split_edge_types(edge_types: Option<String>) -> Vec<String> {
    edge_types
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

#[utoipa::path(
    get,
    path = "/api/v1/graph/traverse",
    params(GraphQuery),
    responses(
        (status = OK, description = "Graph traversal triples", body = TraverseGraphResponse),
        (status = BAD_REQUEST, description = "Invalid graph query", body = crate::api::error::ErrorBody)
    )
)]
pub async fn traverse_graph(
    State(state): State<ApiState>,
    Query(query): Query<GraphQuery>,
) -> ApiResult<Json<TraverseGraphResponse>> {
    let start_id = query.start_id;
    let depth = query.depth;
    let edge_types = split_edge_types(query.edge_types);

    // Traversal is synchronous Tracker work; run it on the blocking pool so
    // the async runtime is not blocked.
    let state = state.clone();
    let result = tokio::task::spawn_blocking(move || {
        run_traverse_graph(state.connection(), &start_id, depth, &edge_types)
            .map_err(ApiError::from)
    })
    .await
    .map_err(|e| ApiError::internal(format!("Traversal task failed: {e}")))?;
    let resp = result?;
    Ok(Json(resp))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::TraverseGraphArgs;

    #[test]
    fn test_default_depth() {
        assert_eq!(default_depth(), 1);
    }

    #[test]
    fn test_split_edge_types() {
        assert_eq!(split_edge_types(None), Vec::<String>::new());
        assert_eq!(
            split_edge_types(Some("a, b,,c".to_string())),
            vec!["a".to_string(), "b".to_string(), "c".to_string()]
        );
    }

    #[test]
    fn test_graph_query_schema() {
        let args = TraverseGraphArgs {
            start_id: "urn:test".to_string(),
            depth: 2,
            edge_types: vec!["related".to_string()],
        };
        assert_eq!(args.depth, 2);
    }
}
