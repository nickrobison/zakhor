//! Integration tests for the Decision read surface (#116).
//!
//! These exercise `DecisionModel::get` and `DecisionModel::list` against the
//! real Tracker store through the same `init_db` path the application uses,
//! so the shared list/get implementation cannot drift from what the server
//! actually serves.

use gio::Cancellable;
use oxiri::Iri;
use tracker::SparqlConnection;
use tracker::prelude::SparqlConnectionExtManual;
use zakhor_model::decision::{
    CreateDecisionArgs, DecisionListArgs, DecisionModel, validate_list_status,
};

const REPO_A: &str = "http://zakhor/ns/repository/read-test-a";
const REPO_B: &str = "http://zakhor/ns/repository/read-test-b";
const PROJECT_A: &str = "http://zakhor/ns/project/read-test-a";

fn repo_iri(value: &str) -> Iri<String> {
    Iri::parse(value.to_owned()).expect("test IRIs should be valid")
}

fn test_store(tag: &str) -> SparqlConnection {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let path = std::env::temp_dir().join(format!(
        "zakhor-decision-read-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&path);
    zakhor_storage::tracker_db::init_db(
        path.to_str().expect("utf-8 temp path"),
        &zakhor_common::config::extraction_defaults::default_relation_labels(),
    )
    .expect("init test db")
}

fn insert_node(conn: &SparqlConnection, uri: &str, class: &str) {
    conn.update(
        &format!(
            "PREFIX zakhor: <http://zakhor/ns/> INSERT DATA {{ <{uri}> rdf:type zakhor:{class} . }}"
        ),
        None::<&Cancellable>,
    )
    .expect("insert typed node");
}

#[allow(clippy::too_many_arguments)]
fn create(
    conn: &SparqlConnection,
    outcome: &str,
    status: &str,
    repository_uri: Option<&str>,
    project_uri: Option<&str>,
    supersedes: Option<Iri<String>>,
    alternatives: &[&str],
    number: Option<u32>,
) -> Iri<String> {
    let args = CreateDecisionArgs {
        context: format!("Context for {outcome}"),
        outcome: outcome.to_string(),
        alternatives: alternatives.iter().map(|s| s.to_string()).collect(),
        rationale: format!("Rationale for {outcome}"),
        affects: vec![],
        derived_from: vec![],
        supersedes,
        conflicts_with: vec![],
        depends_on: vec![],
        project_uri: project_uri.map(repo_iri),
        repository_uri: repository_uri.map(repo_iri),
        status: status.to_string(),
        number,
    };
    DecisionModel::create(conn, args)
        .expect("create decision")
        .decision_uri
}

#[test]
fn get_returns_the_full_neighborhood() {
    let conn = test_store("get-neighborhood");
    insert_node(&conn, REPO_A, "Repository");
    insert_node(&conn, PROJECT_A, "Project");

    let first = create(
        &conn,
        "Use RDF as the canonical data model",
        "accepted",
        Some(REPO_A),
        Some(PROJECT_A),
        None,
        &["Use JSON documents", "Use a relational schema"],
        Some(1),
    );
    let second = create(
        &conn,
        "Adopt tinysparql as the store",
        "proposed",
        Some(REPO_A),
        Some(PROJECT_A),
        Some(first.clone()),
        &["Keep an embedded SQL store"],
        Some(2),
    );

    // Superseding `first` transitions its status and records the edge.
    let snapshot = DecisionModel::get(&conn, &second)
        .expect("get second")
        .expect("second decision exists");
    assert_eq!(snapshot.status, "proposed");
    assert_eq!(snapshot.outcome, "Adopt tinysparql as the store");
    assert_eq!(
        snapshot.context,
        "Context for Adopt tinysparql as the store"
    );
    assert_eq!(
        snapshot.rationale,
        "Rationale for Adopt tinysparql as the store"
    );
    assert_eq!(snapshot.alternatives, vec!["Keep an embedded SQL store"]);
    assert_eq!(snapshot.number, Some(2));
    assert_eq!(snapshot.repository_uri.as_deref(), Some(REPO_A));
    assert_eq!(snapshot.project_uri.as_deref(), Some(PROJECT_A));
    assert_eq!(snapshot.supersedes, vec![first.as_str().to_string()]);
    assert!(snapshot.superseded_by.is_empty());
    assert!(snapshot.created.is_some(), "nrl:added must be surfaced");

    let superseded = DecisionModel::get(&conn, &first)
        .expect("get first")
        .expect("first decision exists");
    assert_eq!(superseded.status, "superseded");
    assert_eq!(superseded.number, Some(1));
    assert_eq!(
        superseded.alternatives,
        vec!["Use JSON documents", "Use a relational schema"]
    );
    assert_eq!(superseded.superseded_by, vec![second.as_str().to_string()]);
    assert!(superseded.supersedes.is_empty());
}

#[test]
fn get_without_a_decision_type_is_none() {
    let conn = test_store("get-missing");
    insert_node(&conn, REPO_A, "Repository");
    let snapshot = DecisionModel::get(&conn, &repo_iri(REPO_A)).expect("get");
    assert!(snapshot.is_none(), "a repository node is not a decision");
}

/// Regression test for the #116 alternatives bug: the read path must return
/// the alternatives the write path stored under `zakhor:alternative`.
#[test]
fn get_reads_alternatives_written_by_the_model() {
    let conn = test_store("get-alternatives");
    let decision = create(
        &conn,
        "Use RDF",
        "proposed",
        None,
        None,
        None,
        &["D3", "Vis"],
        None,
    );
    let snapshot = DecisionModel::get(&conn, &decision)
        .expect("get")
        .expect("decision exists");
    assert_eq!(snapshot.alternatives, vec!["D3", "Vis"]);
}

#[test]
fn list_scopes_by_repository_project_status_and_text() {
    let conn = test_store("list-scopes");
    insert_node(&conn, REPO_A, "Repository");
    insert_node(&conn, REPO_B, "Repository");
    insert_node(&conn, PROJECT_A, "Project");

    let alpha = create(
        &conn,
        "Alpha outcome",
        "proposed",
        Some(REPO_A),
        Some(PROJECT_A),
        None,
        &[],
        Some(1),
    );
    let beta = create(
        &conn,
        "Beta outcome",
        "accepted",
        Some(REPO_A),
        None,
        None,
        &[],
        Some(2),
    );
    create(
        &conn,
        "Gamma outcome",
        "proposed",
        Some(REPO_B),
        None,
        None,
        &[],
        Some(1),
    );

    // Repository scope.
    let page = DecisionModel::list(
        &conn,
        &DecisionListArgs {
            repository_uri: Some(REPO_A.into()),
            limit: 20,
            ..DecisionListArgs::default()
        },
    )
    .expect("list repo A");
    assert_eq!(page.total, 2);
    let ids: Vec<&str> = page.decisions.iter().map(|d| d.id.as_str()).collect();
    assert!(ids.contains(&alpha.as_str()));
    assert!(ids.contains(&beta.as_str()));
    let numbers: Vec<u32> = page
        .decisions
        .iter()
        .map(|d| d.number.unwrap_or_default())
        .collect();
    assert!(
        numbers.iter().all(|n| *n >= 1),
        "every scoped row carries a number"
    );
    let repos: Vec<&str> = page
        .decisions
        .iter()
        .map(|d| d.repository_uri.as_deref().unwrap_or_default())
        .collect();
    assert!(repos.iter().all(|r| *r == REPO_A));

    // Status filter.
    let accepted = DecisionModel::list(
        &conn,
        &DecisionListArgs {
            status: validate_list_status(Some("accepted")).unwrap(),
            limit: 20,
            ..DecisionListArgs::default()
        },
    )
    .expect("list accepted");
    assert_eq!(accepted.total, 1);
    assert_eq!(accepted.decisions[0].id, beta.as_str());

    // Text search over the outcome.
    let searched = DecisionModel::list(
        &conn,
        &DecisionListArgs {
            q: Some("alpha".into()),
            limit: 20,
            ..DecisionListArgs::default()
        },
    )
    .expect("list q=alpha");
    assert_eq!(searched.total, 1);
    assert_eq!(searched.decisions[0].id, alpha.as_str());

    // Project scope reuses belongsToProject.
    let project = DecisionModel::list(
        &conn,
        &DecisionListArgs {
            project_uri: Some(PROJECT_A.into()),
            limit: 20,
            ..DecisionListArgs::default()
        },
    )
    .expect("list project A");
    assert_eq!(project.total, 1);
    assert_eq!(project.decisions[0].id, alpha.as_str());

    // The project-scoped rows still carry their repository binding (the
    // OPTIONAL repo binding is independent of the scope patterns).
    let project_page = DecisionModel::list(
        &conn,
        &DecisionListArgs {
            project_uri: Some(PROJECT_A.into()),
            limit: 20,
            ..DecisionListArgs::default()
        },
    )
    .expect("list project A");
    assert_eq!(project_page.total, 1);
    assert_eq!(
        project_page.decisions[0].repository_uri.as_deref(),
        Some(REPO_A),
        "project-scoped rows must still carry the repository binding"
    );

    // Pagination: the unfiltered total ignores the page window.
    let paged = DecisionModel::list(
        &conn,
        &DecisionListArgs {
            limit: 1,
            offset: 2,
            ..DecisionListArgs::default()
        },
    )
    .expect("list page 2");
    assert_eq!(paged.total, 3);
    assert_eq!(paged.decisions.len(), 1);

    // Invalid filters surface as errors, not empty result sets.
    assert!(
        DecisionModel::list(
            &conn,
            &DecisionListArgs {
                status: Some("active".into()),
                limit: 20,
                ..DecisionListArgs::default()
            }
        )
        .is_err(),
        "legacy active status must be rejected, not silently empty"
    );
}
