mod admin;
mod code;
mod decisions;
mod entities;
mod error;
mod graph;
mod observations;
mod projects;
mod search;

use axum::{
    Json, Router,
    extract::{Request, State},
    http::{Method, StatusCode, header},
    middleware::{Next, from_fn_with_state},
    response::{IntoResponse, Response},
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

use crate::api::error::{ApiError, ErrorBody};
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

    #[allow(dead_code)]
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
        openapi_json,
        health,
        search::search,
        graph::traverse_graph,
        decisions::list_decisions,
        decisions::get_decision,
        decisions::get_decision_provenance,
        entities::list_entities,
        entities::get_entity,
        entities::get_entity_decisions,
        entities::get_entity_observations,
        observations::list_observations,
        observations::get_observation,
        admin::rebuild_indexes,
        admin::admin_status,
        code::get_code,
        projects::list_projects,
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
        code::CodeResponse,
        code::CodeRepository,
        code::CodeFile,
        code::CodeSymbol,
        projects::ProjectItem,
        projects::ProjectListResponse,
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

    // Bearer-token gate for the API surface when a token is configured. The
    // health endpoint stays open so process managers can probe readiness.
    // `route_layer` only wraps routes, keeping the merge with the Swagger UI
    // router intact.
    let auth = match http.auth_token.clone() {
        Some(token) => Some(from_fn_with_state(token, require_bearer)),
        None => None,
    };

    let router = Router::new()
        .nest("/api/v1", routes())
        .merge(SwaggerUi::new("/api/v1/docs").url("/api/v1/openapi.json", ApiDoc::openapi()))
        .with_state(state)
        .layer(cors);

    match auth {
        Some(auth) => router.route_layer(auth),
        None => router,
    }
}

/// Bearer-token middleware: `/api/v1/health` stays open, every other
/// `/api/v1` route requires `Authorization: Bearer <token>`.
async fn require_bearer(
    State(token): State<String>,
    req: Request,
    next: Next,
) -> Result<Response, ApiError> {
    if req.uri().path() == "/api/v1/health" {
        return Ok(next.run(req).await);
    }

    let presented = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "));

    match presented {
        Some(presented) if constant_time_eq(presented, &token) => Ok(next.run(req).await),
        _ => Err(ApiError::unauthorized(
            "Missing or invalid bearer token; supply 'Authorization: Bearer <token>'",
        )),
    }
}

/// Length-checked, short-circuit-free comparison so token checks do not leak
/// timing.
fn constant_time_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    a.iter()
        .zip(b.iter())
        .fold(0u8, |acc, (x, y)| acc | (x ^ y))
        == 0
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
        .route("/code", get(code::get_code))
        .route("/projects", get(projects::list_projects))
        .route("/ranking/importance", get(projects::ranking_importance))
}

#[allow(dead_code)]
#[utoipa::path(
    get,
    path = "/api/v1/openapi.json",
    responses((status = OK, description = "OpenAPI 3.1 document"))
)]
async fn openapi_json() -> Json<utoipa::openapi::OpenApi> {
    Json(ApiDoc::openapi())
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

    #[test]
    fn constant_time_eq_matches_and_mismatches() {
        assert!(constant_time_eq("secret", "secret"));
        assert!(!constant_time_eq("secret", "secreT"));
        assert!(!constant_time_eq("secret", "secrets"));
        assert!(!constant_time_eq("secret", ""));
        assert!(constant_time_eq("", ""));
    }

    /// Real Tracker DB in a temp dir; returns the router under test plus the
    /// db path (kept alive until the router is dropped by the caller).
    fn test_router(auth_token: Option<&str>, allowed_origins: &[&str]) -> Router {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let tag = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let path =
            std::env::temp_dir().join(format!("zakhor-api-auth-{}-{}", std::process::id(), tag));
        let _ = std::fs::remove_dir_all(&path);
        let conn = zakhor_storage::tracker_db::init_db(
            path.to_str().expect("utf-8 temp path"),
            &zakhor_common::config::extraction_defaults::default_relation_labels(),
        )
        .expect("init test db");

        let http = HttpConfig {
            auth_token: auth_token.map(str::to_string),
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

    async fn status_of(app: Router, uri: &str, headers: &[(&str, &str)]) -> StatusCode {
        send(app, "GET", uri, headers).await.status()
    }

    #[tokio::test]
    async fn rejects_missing_and_wrong_bearer_tokens() {
        for uri in ["/api/v1/decisions", "/api/v1/search?q=x"] {
            let app = test_router(Some("secret"), &[]);
            assert_eq!(status_of(app, uri, &[]).await, StatusCode::UNAUTHORIZED);

            let app = test_router(Some("secret"), &[]);
            assert_eq!(
                status_of(app, uri, &[("authorization", "Bearer wrong")]).await,
                StatusCode::UNAUTHORIZED
            );
        }
    }

    #[tokio::test]
    async fn accepts_valid_bearer_token() {
        let app = test_router(Some("secret"), &[]);
        assert_eq!(
            status_of(
                app,
                "/api/v1/decisions",
                &[("authorization", "Bearer secret")]
            )
            .await,
            StatusCode::OK
        );
    }

    #[tokio::test]
    async fn health_stays_open_but_other_routes_gate() {
        let app = test_router(Some("secret"), &[]);
        assert_eq!(
            status_of(app.clone(), "/api/v1/health", &[]).await,
            StatusCode::OK
        );
        assert_eq!(
            status_of(app, "/api/v1/decisions", &[]).await,
            StatusCode::UNAUTHORIZED
        );
    }

    #[tokio::test]
    async fn open_without_token_when_unconfigured() {
        let app = test_router(None, &[]);
        assert_eq!(
            status_of(app, "/api/v1/decisions", &[]).await,
            StatusCode::OK
        );
    }

    #[tokio::test]
    async fn cors_origin_gated_by_configured_list() {
        use http_body_util::BodyExt;

        let denied = test_router(None, &["http://localhost:5173"]);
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

        let granted = test_router(None, &["http://localhost:5173"]);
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
        let app = test_router(None, &[]);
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
