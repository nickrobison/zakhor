//! Integration tests for per-repository decision numbering (#115).

use gio::Cancellable;
use tracker::prelude::SparqlConnectionExtManual;
use zakhor_api::service::{CreateDecisionInput, record_decision};
use zakhor_test_util::test_store;

fn input(repository_uri: Option<&str>) -> CreateDecisionInput {
    CreateDecisionInput {
        context: "Ctx".into(),
        outcome: "Out".into(),
        alternatives: vec![],
        rationale: "Rat".into(),
        affects: vec![],
        derived_from: vec![],
        project_uri: None,
        repository_uri: repository_uri.map(|s| s.to_string()),
        status: None,
        supersedes: None,
        conflicts_with: vec![],
        depends_on: vec![],
    }
}

fn decision_number(conn: &tracker::SparqlConnection, uri: &str) -> u64 {
    let sparql = format!(
        "PREFIX zakhor: <http://zakhor/ns/> SELECT ?n WHERE {{ <{}> <{}> ?n . }}",
        uri, "http://zakhor/ns/decisionNumber"
    );
    let cursor = conn
        .query(&sparql, None::<&Cancellable>)
        .expect("decision number query");
    let mut rows = Vec::new();
    while cursor.next(None::<&Cancellable>).expect("cursor next") {
        rows.push(cursor.integer(0).max(0));
    }
    assert_eq!(rows.len(), 1, "decision {uri} must carry a number");
    rows[0] as u64
}

fn repository_counter(conn: &tracker::SparqlConnection, repo: &str) -> u64 {
    let sparql = format!(
        "PREFIX zakhor: <http://zakhor/ns/> SELECT ?n WHERE {{ <{}> <{}> ?n . }}",
        repo, "http://zakhor/ns/repositoryNextDecisionNumber"
    );
    let cursor = conn
        .query(&sparql, None::<&Cancellable>)
        .expect("counter query");
    let mut rows = Vec::new();
    while cursor.next(None::<&Cancellable>).expect("cursor next") {
        rows.push(cursor.integer(0).max(0));
    }
    assert_eq!(rows.len(), 1, "repository {repo} must carry a counter");
    rows[0] as u64
}

#[test]
fn record_decision_assigns_sequential_numbers_per_repository() {
    let conn = test_store("numbering");
    let repo = "http://zakhor/ns/repository/test-repo".to_string();
    conn.update(
        &format!(
            "PREFIX zakhor: <http://zakhor/ns/> INSERT DATA {{ <{}> rdf:type <{}> . }}",
            repo, "http://zakhor/ns/Repository"
        ),
        None::<&Cancellable>,
    )
    .expect("insert repository node");

    let out1 = record_decision(&conn, &input(Some(&repo))).expect("first record");
    let out2 = record_decision(&conn, &input(Some(&repo))).expect("second record");
    assert_eq!(decision_number(&conn, out1.decision_uri.as_str()), 1);
    assert_eq!(decision_number(&conn, out2.decision_uri.as_str()), 2);
    assert_eq!(repository_counter(&conn, &repo), 2);
}

#[test]
fn record_decision_without_repository_has_no_number() {
    let conn = test_store("no-repository");
    let out = record_decision(&conn, &input(None)).expect("record");
    let sparql = format!(
        "PREFIX zakhor: <http://zakhor/ns/> SELECT ?n WHERE {{ <{}> <{}> ?n . }}",
        out.decision_uri.as_str(),
        "http://zakhor/ns/decisionNumber"
    );
    let cursor = conn
        .query(&sparql, None::<&Cancellable>)
        .expect("number query");
    assert!(
        !cursor.next(None::<&Cancellable>).expect("cursor next"),
        "decision without repository must have no number"
    );
}

#[test]
fn concurrent_records_allocate_unique_sequential_numbers() {
    const THREADS: usize = 8;
    let conn = test_store("numbering-concurrent");
    let repo = "http://zakhor/ns/repository/concurrent-repo".to_string();
    conn.update(
        &format!(
            "PREFIX zakhor: <http://zakhor/ns/> INSERT DATA {{ <{}> rdf:type <{}> . }}",
            repo, "http://zakhor/ns/Repository"
        ),
        None::<&Cancellable>,
    )
    .expect("insert repository node");

    let barrier = std::sync::Barrier::new(THREADS);
    let outcomes = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..THREADS)
            .map(|i| {
                let repo = repo.clone();
                let barrier = &barrier;
                let conn = &conn;
                scope.spawn(move || {
                    barrier.wait();
                    let mut args = input(Some(&repo));
                    args.context = format!("Concurrent context {i}");
                    args.outcome = format!("Concurrent outcome {i}");
                    record_decision(conn, &args).expect("concurrent record")
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().expect("worker"))
            .collect::<Vec<_>>()
    });

    let mut numbers: Vec<u64> = outcomes
        .iter()
        .map(|outcome| decision_number(&conn, outcome.decision_uri.as_str()))
        .collect();
    numbers.sort_unstable();
    assert_eq!(numbers, (1..=THREADS as u64).collect::<Vec<_>>());
    assert_eq!(repository_counter(&conn, &repo), THREADS as u64);
}
