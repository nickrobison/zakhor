use axum::Json;
use axum::extract::{Query, State};
use serde::Deserialize;

use super::ApiState;
use crate::api::error::{ApiError, ApiResult};
use crate::server::SearchHybridResponse;
use crate::service::search as run_search;
use crate::service::{SearchMode, SearchRequest};

fn default_limit() -> u32 {
    20
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
pub struct SearchQuery {
    #[serde(default)]
    q: String,
    #[serde(default = "default_limit")]
    limit: u32,
    #[serde(default)]
    #[param(value_type = String, example = "hybrid")]
    mode: String,
}

impl SearchQuery {
    fn into_request(self) -> crate::service::ServiceResult<SearchRequest> {
        // Preserve the historical case-insensitive `mode` parameter: the serde
        // enum previously accepted any casing via `#[serde(rename_all =
        // "lowercase")]`.
        let mode = match self.mode.to_ascii_lowercase().as_str() {
            "" | "hybrid" => SearchMode::Hybrid,
            "lexical" => SearchMode::Lexical,
            "semantic" => SearchMode::Semantic,
            other => {
                return Err(crate::service::ServiceError::bad_request(format!(
                    "unknown search mode '{other}'"
                )));
            }
        };
        Ok(SearchRequest {
            query: self.q.clone(),
            limit: self.limit,
            mode,
        })
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/search",
    params(
        ("q" = String, Query, description = "Search query"),
        ("limit" = u32, Query, description = "Maximum number of results"),
        ("mode" = String, Query, description = "Search mode", example = "hybrid")
    ),
    responses(
        (status = OK, description = "Hybrid search results", body = SearchHybridResponse),
        (status = BAD_REQUEST, description = "Missing search query", body = crate::api::error::ErrorBody)
    )
)]
pub async fn search(
    State(state): State<ApiState>,
    Query(query): Query<SearchQuery>,
) -> ApiResult<Json<SearchHybridResponse>> {
    let request = query.into_request().map_err(ApiError::from)?;
    let sync_mgr = state.sync_manager().cloned();

    // Search may run lexical and/or semantic index lookups; run it on the
    // blocking pool so the async runtime is not blocked.
    let result = tokio::task::spawn_blocking(move || run_search(sync_mgr.as_deref(), &request))
        .await
        .map_err(|e| ApiError::internal(format!("Search task failed: {e}")))?;
    let resp = result.map_err(ApiError::from)?;
    Ok(Json(resp))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_limit() {
        assert_eq!(default_limit(), 20);
    }

    #[test]
    fn test_search_request_modes() {
        for (mode, expected) in [
            ("", SearchMode::Hybrid),
            ("hybrid", SearchMode::Hybrid),
            ("HYBRID", SearchMode::Hybrid),
            ("Hybrid", SearchMode::Hybrid),
            ("lexical", SearchMode::Lexical),
            ("SEMANTIC", SearchMode::Semantic),
            ("Semantic", SearchMode::Semantic),
        ] {
            let q = SearchQuery {
                q: "hello".into(),
                limit: 7,
                mode: mode.into(),
            };
            let req = q.into_request().expect("valid mode");
            assert_eq!(req.query, "hello");
            assert_eq!(req.limit, 7);
            assert_eq!(req.mode, expected);
        }
    }

    #[test]
    fn test_search_request_rejects_unknown_mode() {
        let q = SearchQuery {
            q: "hello".into(),
            limit: 7,
            mode: "semantic2".into(),
        };
        assert!(q.into_request().is_err());
    }
}
