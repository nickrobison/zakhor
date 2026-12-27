//! Integration tests for the Phase-2 decision read surface (#116): REST
//! scope filters, the detail endpoint (with the alternatives regression),
//! repositories listing, and the scoped decisions endpoints.
//!
//! The full router is exercised through `tower::ServiceExt::oneshot` against
//! a real Tracker store, so handlers are hit exactly the way the server hits
//! them.

use axum::Router;
use tower::ServiceExt;
use tracker::prelude::SparqlConnectionExtManual;
use zakhor_api::service::{CreateDecisionInput, record_decision};
use zakhor_test_util::test_store;

const REPO_A: &str = "http://zakhor/ns/repository/api-read-a";
const PROJECT_A: &str = "http://zakhor/ns/project/api-read-a";

/// One store, one router: `Router` is `Clone`, so every oneshot in a test
/// hits the same graph.
fn app() -> Router {
    let conn = test_store("api-read");

    conn.update(
        &format!(
            "PREFIX zakhor: <http://zakhor/ns/> PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#> INSERT DATA {{ <{REPO_A}> rdf:type zakhor:Repository ; rdfs:label \"api-read-a\"@en . <{PROJECT_A}> rdf:type zakhor:Project ; rdfs:label \"api-read-a\"@en . }}"
        ),
        None::<&gio::Cancellable>,
    )
    .expect("insert scope nodes");

    let numbered = CreateDecisionInput {
        context: "Numbered context".into(),
        outcome: "Numbered outcome — ReadApiTokenOne".into(),
        alternatives: vec!["D3.js".into(), "Vis.js".into()],
        rationale: "Numbered rationale".into(),
        affects: vec![],
        derived_from: vec![],
        project_uri: Some(PROJECT_A.into()),
        repository_uri: Some(REPO_A.into()),
        status: None,
        supersedes: None,
        conflicts_with: vec![],
        depends_on: vec![],
    };
    record_decision(&conn, &numbered).expect("record numbered decision");

    let plain = CreateDecisionInput {
        context: "Plain context".into(),
        outcome: "Plain outcome — ReadApiTokenTwo".into(),
        alternatives: vec!["Do nothing".into()],
        rationale: "Plain rationale".into(),
        affects: vec![],
        derived_from: vec![],
        project_uri: None,
        repository_uri: None,
        status: None,
        supersedes: None,
        conflicts_with: vec![],
        depends_on: vec![],
    };
    record_decision(&conn, &plain).expect("record plain decision");

    zakhor_api::api::router(
        zakhor_api::api::ApiState::new(conn, None),
        zakhor_common::config::HttpConfig::default(),
    )
}

async fn get_json(router: Router, uri: &str) -> (u16, serde_json::Value) {
    let response = router
        .oneshot(
            axum::http::Request::builder()
                .method("GET")
                .uri(uri)
                .body(axum::body::Body::empty())
                .expect("request"),
        )
        .await
        .expect("service ready");
    let status = response.status().as_u16();
    let body = axum::body::to_bytes(response.into_body(), 1_000_000)
        .await
        .expect("body");
    let value = if body.is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::from_slice(&body).expect("json body")
    };
    (status, value)
}

#[tokio::test]
async fn list_scopes_by_repository_and_carries_numbers_and_codes() {
    let app = app();
    let (status, body) = get_json(app, &format!("/api/v1/decisions?repository_uri={REPO_A}")).await;
    assert_eq!(status, 200, "body: {body}");
    assert_eq!(
        body["total"], 1,
        "only the numbered decision is scoped: {body}"
    );

    let decision = &body["decisions"][0];
    assert_eq!(decision["number"], 1);
    assert_eq!(
        decision["code"], "api-read-a-0001",
        "human code derives from the repository slug: {decision}"
    );
    assert!(
        decision["title"]
            .as_str()
            .unwrap()
            .contains("ReadApiTokenOne")
    );
}

/// Regression test for the #116 alternatives bug: the detail fetch must read
/// back what `record_decision` wrote, through the real HTTP surface, or the
/// alternatives list silently stays empty.
#[tokio::test]
async fn detail_returns_alternatives_and_code() {
    let app = app();
    let (_, body) = get_json(
        app.clone(),
        &format!("/api/v1/decisions?repository_uri={REPO_A}"),
    )
    .await;
    let id = body["decisions"][0]["id"].as_str().expect("decision id");

    let (status, detail) = get_json(app, &format!("/api/v1/decisions/{id}")).await;
    assert_eq!(status, 200, "detail body: {detail}");

    assert_eq!(
        detail["alternatives"],
        serde_json::json!(["D3.js", "Vis.js"]),
        "detail alternatives must load"
    );
    assert_eq!(detail["number"], 1);
    assert_eq!(detail["code"], "api-read-a-0001");
    assert_eq!(detail["repository_uri"], REPO_A);
    assert_eq!(detail["project_uri"], PROJECT_A);
    assert!(detail["superseded_by"].is_array());
    assert!(detail["supersedes"].is_array());
}

#[tokio::test]
async fn repositories_endpoint_lists_scope_nodes() {
    let app = app();
    let (status, body) = get_json(app, "/api/v1/repositories").await;
    assert_eq!(status, 200, "body: {body}");
    let repos: Vec<&str> = body["repositories"]
        .as_array()
        .expect("repositories array")
        .iter()
        .map(|r| r["uri"].as_str().expect("uri"))
        .collect();
    assert!(repos.contains(&REPO_A), "repos: {repos:?}");
}

#[tokio::test]
async fn scoped_decision_endpoints_return_the_shared_list_shape() {
    let app = app();
    // URI path params must be percent-encoded (axum decodes the segment).
    let encoded_repo = REPO_A.replace('/', "%2F");
    let encoded_project = PROJECT_A.replace('/', "%2F");
    let (status, body) = get_json(
        app.clone(),
        &format!("/api/v1/repositories/{encoded_repo}/decisions"),
    )
    .await;
    assert_eq!(status, 200, "body: {body}");
    assert_eq!(body["total"], 1, "body: {body}");
    assert_eq!(body["decisions"][0]["code"], "api-read-a-0001");

    let (status, body) = get_json(
        app,
        &format!("/api/v1/projects/{encoded_project}/decisions"),
    )
    .await;
    assert_eq!(status, 200, "body: {body}");
    assert_eq!(body["total"], 1, "body: {body}");
    assert_eq!(body["decisions"][0]["code"], "api-read-a-0001");
}

#[tokio::test]
async fn invalid_filters_are_clean_400s() {
    let router = app();
    let (status, _) = get_json(router, "/api/v1/decisions?status=active").await;
    assert_eq!(status, 400, "legacy active status must be rejected");

    let router = app();
    let (status, _) = get_json(router, "/api/v1/decisions?status=archived").await;
    assert_eq!(status, 400);

    let router = app();
    let (status, _) = get_json(router, "/api/v1/decisions?sort=confidence").await;
    assert_eq!(status, 400);

    let router = app();
    let (status, _) = get_json(router, "/api/v1/decisions?repository_uri=not-a-uri").await;
    assert_eq!(status, 400, "a malformed scope URI must be a clean 400");

    let router = app();
    let (status, _) = get_json(router, "/api/v1/repositories/not-a-uri/decisions").await;
    assert_eq!(status, 400);
}

#[tokio::test]
async fn unknown_decision_is_reported_as_missing() {
    let router = app();
    let (status, _) = get_json(
        router,
        "/api/v1/decisions/urn:uuid:00000000-0000-0000-0000-000000000009",
    )
    .await;
    assert_eq!(status, 400);
}
