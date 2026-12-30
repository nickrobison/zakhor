//! Integration tests for per-repository decision numbering (#115).

use gio::Cancellable;
use tracker::prelude::{SparqlConnectionExtManual, SparqlCursorExtManual};
use zakhor_api::service::{CreateDecisionInput, ServiceError, record_decision};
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
        repository_uri: repository_uri.map(str::to_string),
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
    assert_eq!(out1.number, Some(1));
    assert_eq!(out1.code.as_deref(), Some("test-repo-0001"));
    assert_eq!(out2.number, Some(2));
    assert_eq!(out2.code.as_deref(), Some("test-repo-0002"));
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

#[test]
fn rejects_missing_repository_with_actionable_error() {
    let conn = test_store("missing-repository");
    let missing = "http://zakhor/ns/repository/does-not-exist";
    let err = record_decision(&conn, &input(Some(missing)))
        .expect_err("missing repository must be rejected");
    match err {
        ServiceError::BadRequest(message) => {
            assert!(message.contains("does not exist"), "{message}");
            assert!(message.contains("create_repository"), "{message}");
        }
        other => panic!("expected BadRequest, got {other:?}"),
    }
}

#[test]
fn next_write_backfills_legacy_unnumbered_decisions() {
    let conn = test_store("numbering-backfill");
    let repo = "http://zakhor/ns/repository/legacy-repo".to_string();
    let legacy_a = "urn:uuid:00000000-0000-0000-0000-000000000001";
    let legacy_b = "urn:uuid:00000000-0000-0000-0000-000000000002";
    conn.update(
        &format!(
            "PREFIX zakhor: <http://zakhor/ns/> \
             PREFIX rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#> \
             INSERT DATA {{ \
               <{}> rdf:type zakhor:Repository . \
               <{legacy_a}> rdf:type zakhor:Decision ; zakhor:decisionStatus \"accepted\" ; zakhor:belongsToRepository <{}> . \
               <{legacy_b}> rdf:type zakhor:Decision ; zakhor:decisionStatus \"accepted\" ; zakhor:belongsToRepository <{}> . \
             }}",
            repo, repo, repo
        ),
        None::<&Cancellable>,
    )
    .expect("insert legacy decisions");

    let outcome = record_decision(&conn, &input(Some(&repo))).expect("next write");
    let mut legacy_numbers = vec![
        decision_number(&conn, legacy_a),
        decision_number(&conn, legacy_b),
    ];
    legacy_numbers.sort_unstable();
    assert_eq!(legacy_numbers, vec![1, 2]);
    assert_eq!(decision_number(&conn, outcome.decision_uri.as_str()), 3);
    assert_eq!(outcome.number, Some(3));
    assert_eq!(outcome.code.as_deref(), Some("legacy-repo-0003"));
    assert_eq!(repository_counter(&conn, &repo), 3);
}

#[test]
fn backfill_never_lowers_counter_below_existing_numbers() {
    let conn = test_store("numbering-backfill-max");
    let repo = "http://zakhor/ns/repository/numbered-repo".to_string();
    let numbered = "urn:uuid:00000000-0000-0000-0000-000000000004";
    let legacy = "urn:uuid:00000000-0000-0000-0000-000000000005";
    conn.update(
        &format!(
            "PREFIX zakhor: <http://zakhor/ns/> \
             PREFIX rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#> \
             PREFIX xsd: <http://www.w3.org/2001/XMLSchema#> \
             INSERT DATA {{ \
               <{}> rdf:type zakhor:Repository . \
               <{numbered}> rdf:type zakhor:Decision ; zakhor:decisionStatus \"accepted\" ; zakhor:belongsToRepository <{}> ; zakhor:decisionNumber \"4\"^^xsd:integer . \
               <{legacy}> rdf:type zakhor:Decision ; zakhor:decisionStatus \"accepted\" ; zakhor:belongsToRepository <{}> . \
             }}",
            repo, repo, repo
        ),
        None::<&Cancellable>,
    )
    .expect("insert numbered and legacy decisions");

    let outcome = record_decision(&conn, &input(Some(&repo))).expect("next write");
    assert_eq!(decision_number(&conn, numbered), 4);
    assert_eq!(decision_number(&conn, legacy), 5);
    assert_eq!(decision_number(&conn, outcome.decision_uri.as_str()), 6);
    assert_eq!(repository_counter(&conn, &repo), 6);
}
