mod admin;
mod decisions;
mod entities;
mod error;
mod graph;
mod observations;
mod projects;
mod search;

use axum::{
    Json, Router,
    extract::State,
    http::{Method, StatusCode, header},
    response::IntoResponse,
    routing::{get, post},
};
use serde::Serialize;
use std::sync::Arc;
use tower_http::cors::CorsLayer;
use utoipa::OpenApi;
use utoipa_swagger_ui::SwaggerUi;
use zakhor_common::config::HttpConfig;
use zakhor_model::pipeline::{EntityRef as IngEntityRef, Relation, StoreObservationArgs};
use zakhor_search::IndexSyncManager;

use crate::api::error::ErrorBody;
use crate::server::{
    EntityResult, QueryEntitiesArgs, QueryEntitiesResponse, RebuildIndexesArgs, RecordDecisionArgs,
    RecordDecisionResponse, SearchHybridArgs, SearchHybridResponse, SearchResult,
    StoreObservationResponse, TraverseGraphArgs, TraverseGraphResponse, TripleResult,
};

#[derive(Clone)]
pub struct ApiState {
    conn: tracker::SparqlConnection,
    sync_mgr: Option<Arc<IndexSyncManager>>,
}

impl ApiState {
    pub fn new(conn: tracker::SparqlConnection, sync_mgr: Option<Arc<IndexSyncManager>>) -> Self {
        Self { conn, sync_mgr }
    }

    pub fn connection(&self) -> &tracker::SparqlConnection {
        &self.conn
    }

    pub fn sync_manager(&self) -> Option<&Arc<IndexSyncManager>> {
        self.sync_mgr.as_ref()
    }
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
struct HealthResponse {
    status: &'static str,
    /// Diagnostics for a failed check; absent when healthy.
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(OpenApi)]
#[openapi(
    paths(
        health,
        search::search,
        graph::traverse_graph,
        decisions::list_decisions,
        decisions::get_decision,
        decisions::get_decision_provenance,
        decisions::get_project_decisions,
        decisions::get_repository_decisions,
        entities::list_entities,
        entities::get_entity,
        entities::get_entity_decisions,
        entities::get_entity_observations,
        observations::list_observations,
        observations::get_observation,
        admin::rebuild_indexes,
        admin::admin_status,
        projects::list_projects,
        projects::list_repositories,
        projects::ranking_importance,
    ),
    components(schemas(
        HealthResponse,
        ErrorBody,
        StoreObservationArgs,
        IngEntityRef,
        Relation,
        RebuildIndexesArgs,
        QueryEntitiesArgs,
        QueryEntitiesResponse,
        EntityResult,
        TraverseGraphArgs,
        TraverseGraphResponse,
        TripleResult,
        SearchHybridArgs,
        SearchHybridResponse,
        SearchResult,
        RecordDecisionArgs,
        RecordDecisionResponse,
        StoreObservationResponse,
        decisions::DecisionSummary,
        decisions::DecisionListResponse,
        decisions::DecisionDetail,
        decisions::EvidenceItem,
        decisions::ProvenanceItem,
        decisions::ProvenanceResponse,
        entities::EntityListResponse,
        entities::EntityDetail,
        entities::EntityRef,
        entities::ObservationRef,
        entities::SourceLocation,
        entities::EntityDecisionsResponse,
        entities::DecisionRef,
        entities::EntityObservationsResponse,
        observations::ObservationSummary,
        observations::ObservationListResponse,
        observations::ObservationDetail,
        admin::RebuildResponse,
        admin::AdminStatusResponse,
        projects::ProjectItem,
        projects::ProjectListResponse,
        projects::RepositoryItem,
        projects::RepositoryListResponse,
    ))
)]
pub struct ApiDoc;

pub fn router(state: ApiState, http: HttpConfig) -> Router {
    let allowed_origins = http.allowed_origins.clone();
    let cors = CorsLayer::new()
        // Cross-origin access is opt-in per configured origin; with an empty
        // list no origin is granted (the bundled UI is same-origin and needs
        // nothing).
        .allow_origin(tower_http::cors::AllowOrigin::predicate(
            move |origin, _parts| {
                let presented = origin.to_str().unwrap_or_default();
                allowed_origins
                    .iter()
                    .any(|allowed| allowed.eq_ignore_ascii_case(presented))
            },
        ))
        .allow_methods([Method::GET, Method::POST, Method::OPTIONS])
        .allow_headers([header::CONTENT_TYPE]);

    Router::new()
        .nest("/api/v1", routes())
        .merge(SwaggerUi::new("/api/v1/docs").url("/api/v1/openapi.json", ApiDoc::openapi()))
        .with_state(state)
        .layer(cors)
}

fn routes() -> Router<ApiState> {
    Router::new()
        .route("/health", get(health))
        .route("/search", get(search::search))
        .route("/graph/traverse", get(graph::traverse_graph))
        .route("/decisions", get(decisions::list_decisions))
        .route("/decisions/:id", get(decisions::get_decision))
        .route(
            "/decisions/:id/provenance",
            get(decisions::get_decision_provenance),
        )
        .route(
            "/projects/:id/decisions",
            get(decisions::get_project_decisions),
        )
        .route("/repositories", get(projects::list_repositories))
        .route(
            "/repositories/:id/decisions",
            get(decisions::get_repository_decisions),
        )
        .route("/entities", get(entities::list_entities))
        .route("/entities/:id", get(entities::get_entity))
        .route(
            "/entities/:id/decisions",
            get(entities::get_entity_decisions),
        )
        .route(
            "/entities/:id/observations",
            get(entities::get_entity_observations),
        )
        .route("/observations", get(observations::list_observations))
        .route("/observations/:id", get(observations::get_observation))
        .route("/admin/rebuild-indexes", post(admin::rebuild_indexes))
        .route("/admin/status", get(admin::admin_status))
        .route("/projects", get(projects::list_projects))
        .route("/ranking/importance", get(projects::ranking_importance))
}

#[utoipa::path(
    get,
    path = "/api/v1/health",
    responses((status = OK, description = "Tracker health check", body = HealthResponse))
)]
async fn health(State(state): State<ApiState>) -> impl IntoResponse {
    // The Tracker probe is synchronous FFI; keep it off the async runtime.
    let conn = state.connection().clone();
    let check = tokio::task::spawn_blocking(move || tracker_is_available(&conn))
        .await
        .unwrap_or_else(|error| Err(format!("Health check task failed: {error}")));

    match check {
        Ok(true) => (
            StatusCode::OK,
            Json(HealthResponse {
                status: "ok",
                error: None,
            }),
        )
            .into_response(),
        Ok(false) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(HealthResponse {
                status: "tracker_unavailable",
                error: None,
            }),
        )
            .into_response(),
        Err(error) => {
            tracing::error!(error = %error, "Health check query failed");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(HealthResponse {
                    status: "tracker_unavailable",
                    error: Some(error),
                }),
            )
                .into_response()
        }
    }
}

fn tracker_is_available(conn: &tracker::SparqlConnection) -> Result<bool, String> {
    let cursor = conn
        .query("ASK { BIND(1 AS ?ok) }", None::<&gio::Cancellable>)
        .map_err(|e| format!("Tracker query failed: {e}"))?;

    cursor
        .next(None::<&gio::Cancellable>)
        .map_err(|e| format!("Tracker cursor failed: {e}"))?;
    Ok(cursor.is_boolean(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openapi_contains_health_schema() {
        let spec = ApiDoc::openapi();
        let value = serde_json::to_value(spec).expect("OpenAPI spec should serialize");

        assert_eq!(value["openapi"], "3.1.0");
        assert!(value["paths"]["/api/v1/health"].is_object());
        assert!(value["paths"]["/api/v1/search"].is_object());
        assert!(value["paths"]["/api/v1/graph/traverse"].is_object());
        assert!(value["components"]["schemas"]["HealthResponse"].is_object());
        assert!(value["components"]["schemas"]["ErrorBody"].is_object());
        assert!(value["components"]["schemas"]["StoreObservationArgs"].is_object());
    }

    /// Real Tracker DB in a temp dir; returns the router under test plus the
    /// db path (kept alive until the router is dropped by the caller).
    fn test_router(allowed_origins: &[&str]) -> Router {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let tag = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let path =
            std::env::temp_dir().join(format!("zakhor-api-cors-{}-{}", std::process::id(), tag));
        let _ = std::fs::remove_dir_all(&path);
        let conn = zakhor_storage::tracker_db::init_db(
            path.to_str().expect("utf-8 temp path"),
            &zakhor_common::config::extraction_defaults::default_relation_labels(),
        )
        .expect("init test db");

        let http = HttpConfig {
            allowed_origins: allowed_origins.iter().map(|o| o.to_string()).collect(),
            ..HttpConfig::default()
        };
        router(ApiState::new(conn, None), http)
    }

    async fn send(
        app: Router,
        method: &str,
        uri: &str,
        headers: &[(&str, &str)],
    ) -> axum::response::Response {
        use tower::ServiceExt;

        let mut builder = axum::http::Request::builder().method(method).uri(uri);
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        let request = builder.body(axum::body::Body::empty()).expect("request");
        app.oneshot(request).await.expect("service ready")
    }

    #[tokio::test]
    async fn cors_origin_gated_by_configured_list() {
        let denied = test_router(&["http://localhost:5173"]);
        let response = send(
            denied,
            "GET",
            "/api/v1/health",
            &[("origin", "http://evil.example")],
        )
        .await;
        assert!(
            response
                .headers()
                .get("access-control-allow-origin")
                .is_none()
        );

        let granted = test_router(&["http://localhost:5173"]);
        let response = send(
            granted,
            "GET",
            "/api/v1/health",
            &[("origin", "http://localhost:5173")],
        )
        .await;
        assert_eq!(
            response
                .headers()
                .get("access-control-allow-origin")
                .and_then(|value| value.to_str().ok()),
            Some("http://localhost:5173")
        );
    }

    #[tokio::test]
    async fn cors_denied_by_default() {
        let app = test_router(&[]);
        let response = send(
            app,
            "GET",
            "/api/v1/health",
            &[("origin", "http://localhost:5173")],
        )
        .await;
        assert!(
            response
                .headers()
                .get("access-control-allow-origin")
                .is_none()
        );
    }
}
