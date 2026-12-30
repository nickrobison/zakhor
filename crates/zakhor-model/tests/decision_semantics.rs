//! Integration tests for decision semantics (#96).
//!
//! These exercise the real SPARQL store (tinysparql via Tracker's API) through
//! the same `init_db` path the application uses, so query behaviour cannot
//! drift from what the server actually does.
//!
//! Coverage mirrors the acceptance criteria:
//! - every valid status filter returns its matching rows,
//! - supersede transitions write internally consistent tombstones,
//! - cleanup backfills missing tombstones and reports stale decisions
//!   according to its 30-day window.

use gio::Cancellable;
use oxiri::Iri;
use tracker::prelude::{SparqlConnectionExtManual, SparqlCursorExtManual};
use zakhor_model::background::{cleanup_stale_data, migrate_legacy_decision_status};
use zakhor_model::decision::{CreateDecisionArgs, DecisionModel};
use zakhor_test_util::test_store;

/// A tombstone value that is always more than 30 days in the past relative
/// to `NOW()` at test time.
const ANCIENT_TOMBSTONE: &str = "2026-01-01T00:00:00Z";

fn iri(value: &str) -> Iri<String> {
    Iri::parse(value.to_owned()).expect("test IRIs should be valid")
}

fn args(context: &str) -> CreateDecisionArgs {
    CreateDecisionArgs {
        context: context.into(),
        outcome: format!("outcome-{context}"),
        alternatives: vec![],
        rationale: "rationale".into(),
        affects: vec![],
        derived_from: vec![],
        supersedes: None,
        conflicts_with: vec![],
        depends_on: vec![],
        project_uri: None,
        repository_uri: None,
        status: "proposed".into(),
    }
}

/// Run a SELECT, returning each row's cells as strings (NULL cells become
/// empty strings, matching how the API handlers read cursors).
fn ask(conn: &tracker::SparqlConnection, sparql: &str) -> Vec<Vec<String>> {
    let cursor = conn
        .query(sparql, None::<&Cancellable>)
        .unwrap_or_else(|e| panic!("query failed: {e}\n{sparql}"));
    let mut rows = Vec::new();
    while cursor
        .next(None::<&Cancellable>)
        .unwrap_or_else(|e| panic!("cursor: {e}"))
    {
        let mut row = Vec::new();
        for i in 0..cursor.n_columns() {
            row.push(cursor.string(i).map(|s| s.to_string()).unwrap_or_default());
        }
        rows.push(row);
    }
    rows
}

fn status_of(conn: &tracker::SparqlConnection, uri: &str) -> Option<String> {
    let rows = ask(
        conn,
        &format!(
            "PREFIX zakhor: <http://zakhor/ns/> \
             SELECT ?status WHERE {{ <{uri}> zakhor:decisionStatus ?status . }}"
        ),
    );
    rows.first().map(|r| r[0].clone())
}

fn tombstone_of(conn: &tracker::SparqlConnection, uri: &str) -> Option<String> {
    let rows = ask(
        conn,
        &format!(
            "PREFIX zakhor: <http://zakhor/ns/> \
             SELECT ?t WHERE {{ <{uri}> zakhor:tombstone ?t . }}"
        ),
    );
    rows.first().map(|r| r[0].clone())
}

// ---------------------------------------------------------------------------
// Status filtering — every valid status must return its matching rows (#96)
// ---------------------------------------------------------------------------

#[test]
fn each_valid_status_returns_its_matching_rows() {
    let conn = test_store("status-filter");
    let first = DecisionModel::create(&conn, args("first")).expect("create first");
    let second = DecisionModel::create(&conn, args("second")).expect("create second");

    // Retire the first decision the documented way: supersede it.
    DecisionModel::supersede(&conn, &first.decision_uri).expect("supersede first");

    let active = DecisionModel::query_by_status(&conn, "proposed", 100).expect("query proposed");
    let superseded =
        DecisionModel::query_by_status(&conn, "superseded", 100).expect("query superseded");

    assert_eq!(
        active,
        vec![second.decision_uri.clone()],
        "active filter must return the still-active decision"
    );
    assert_eq!(
        superseded,
        vec![first.decision_uri],
        "superseded filter must return the retired decision"
    );
}

#[test]
fn status_filter_uses_plain_literals_that_match_the_write_path() {
    let conn = test_store("plain-literal");
    let d = DecisionModel::create(&conn, args("plain")).expect("create");
    DecisionModel::supersede(&conn, &d.decision_uri).expect("supersede");

    // This is the query shape the HTTP list handler generates: a plain
    // (untagged) literal comparison against the bound ?status. If the write
    // path ever drifts to a tagged or typed literal, this returns 0 rows and
    // the test fails.
    let rows = ask(
        &conn,
        "PREFIX zakhor: <http://zakhor/ns/> \
         PREFIX rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#> \
         SELECT ?d WHERE { \
           ?d rdf:type zakhor:Decision . \
           ?d zakhor:decisionStatus ?status . \
           FILTER(?status = \"superseded\") \
         }",
    );
    assert_eq!(rows.len(), 1, "plain-literal filter must match");
    assert_eq!(rows[0][0], d.decision_uri.as_str());
}

// ---------------------------------------------------------------------------
// Supersede transitions (#96)
// ---------------------------------------------------------------------------

#[test]
fn supersede_transitions_status_and_writes_tombstone() {
    let conn = test_store("supersede");
    let d = DecisionModel::create(&conn, args("to-supersede")).expect("create");

    DecisionModel::supersede(&conn, &d.decision_uri).expect("supersede");

    assert_eq!(
        status_of(&conn, d.decision_uri.as_str()).as_deref(),
        Some("superseded"),
        "status must transition to superseded"
    );
    let tombstone = tombstone_of(&conn, d.decision_uri.as_str())
        .expect("supersede must record the transition time");
    assert!(
        tombstone.ends_with('Z') && tombstone.contains('T'),
        "tombstone must be an xsd:dateTime lexical value, got {tombstone}"
    );
}

#[test]
fn supersede_is_idempotent_and_keeps_the_original_tombstone() {
    let conn = test_store("idempotent");
    let d = DecisionModel::create(&conn, args("idempotent")).expect("create");
    DecisionModel::supersede(&conn, &d.decision_uri).expect("first supersede");
    let original = tombstone_of(&conn, d.decision_uri.as_str()).expect("tombstone");

    // Second supersede must succeed without rewriting history.
    DecisionModel::supersede(&conn, &d.decision_uri).expect("second supersede is a no-op");

    assert_eq!(
        tombstone_of(&conn, d.decision_uri.as_str()).as_deref(),
        Some(original.as_str()),
        "an already-superseded decision keeps its original tombstone"
    );
    assert_eq!(
        status_of(&conn, d.decision_uri.as_str()).as_deref(),
        Some("superseded")
    );
}

#[test]
fn supersede_rejects_targets_without_status() {
    let conn = test_store("not-a-decision");
    // An entity is not a decision: it has no decisionStatus.
    let uri = iri("http://zakhor/ns/entity/definitely-not-a-decision");
    let err =
        DecisionModel::supersede(&conn, &uri).expect_err("superseding a non-decision must fail");
    assert!(
        err.contains("no zakhor:decisionStatus"),
        "error must explain the missing status, got: {err}"
    );
}

#[test]
fn create_with_supersedes_retires_the_prior_decision() {
    let conn = test_store("create-supersedes");
    let old = DecisionModel::create(&conn, args("old")).expect("create old");

    let new_args = CreateDecisionArgs {
        supersedes: Some(old.decision_uri.clone()),
        ..args("new")
    };
    let new = DecisionModel::create(&conn, new_args).expect("create new");

    assert_eq!(new.status, "proposed", "the new decision is proposed");
    assert_eq!(
        status_of(&conn, old.decision_uri.as_str()).as_deref(),
        Some("superseded"),
        "create(supersedes) must retire the prior decision"
    );
    assert!(
        tombstone_of(&conn, old.decision_uri.as_str()).is_some(),
        "create(supersedes) must record the transition time"
    );

    // The supersedes edge is queryable.
    let rows = ask(
        &conn,
        &format!(
            "PREFIX zakhor: <http://zakhor/ns/> \
             SELECT ?o WHERE {{ <{}> zakhor:supersedes ?o . }}",
            new.decision_uri.as_str()
        ),
    );
    assert_eq!(rows, vec![vec![old.decision_uri.as_str().to_string()]]);
    assert!(
        new.supersedes_warning.is_none(),
        "a successful supersede must not report a warning"
    );
}

#[test]
fn create_with_failing_supersede_keeps_decision_and_reports_warning() {
    let conn = test_store("supersede-warning");
    let bogus = iri("http://zakhor/ns/entity/definitely-not-a-decision");

    let result = DecisionModel::create(
        &conn,
        CreateDecisionArgs {
            supersedes: Some(bogus.clone()),
            ..args("orphan")
        },
    )
    .expect("the decision itself must still be created");

    assert_eq!(result.status, "proposed");
    let warning = result
        .supersedes_warning
        .expect("a failed supersede must surface a warning");
    assert!(
        warning.contains("no zakhor:decisionStatus"),
        "warning must explain the failed transition, got: {warning}"
    );

    // The new decision is durable and active; the bogus target is untouched.
    assert_eq!(
        status_of(&conn, result.decision_uri.as_str()).as_deref(),
        Some("proposed"),
        "the new decision must remain durable and proposed"
    );
    assert!(
        status_of(&conn, bogus.as_str()).is_none(),
        "the non-decision target must not be modified"
    );
    let edges = ask(
        &conn,
        &format!(
            "PREFIX zakhor: <http://zakhor/ns/> \
             SELECT ?o WHERE {{ <{}> zakhor:supersedes ?o . }}",
            result.decision_uri.as_str()
        ),
    );
    assert!(
        edges.is_empty(),
        "a failed supersede must not persist the edge, got {edges:?}"
    );
}

// ---------------------------------------------------------------------------
// Cleanup — tombstone backfill and the 30-day staleness window (#96)
// ---------------------------------------------------------------------------

#[test]
fn cleanup_backfills_missing_tombstones() {
    let conn = test_store("cleanup-backfill");
    let d = DecisionModel::create(&conn, args("backfill")).expect("create");
    // Flip the status directly so the tombstone is missing — the state a
    // pre-tombstone installation (or a manual SPARQL edit) would leave behind.
    conn.update(
        &format!(
            "PREFIX zakhor: <http://zakhor/ns/> \
             DELETE {{ <{}> zakhor:decisionStatus ?old . }} \
             INSERT {{ <{}> zakhor:decisionStatus \"superseded\" . }} \
             WHERE {{ <{}> zakhor:decisionStatus ?old . }}",
            d.decision_uri.as_str(),
            d.decision_uri.as_str(),
            d.decision_uri.as_str()
        ),
        None::<&Cancellable>,
    )
    .expect("manual supersede");

    let outcome = cleanup_stale_data(&conn).expect("cleanup");
    assert_eq!(outcome.tombstoned, 1, "the missing tombstone is backfilled");
    assert_eq!(outcome.stale, 0, "a fresh tombstone is not stale");

    let tombstone =
        tombstone_of(&conn, d.decision_uri.as_str()).expect("cleanup must write the tombstone");
    assert!(
        tombstone.contains('T') && tombstone.ends_with('Z'),
        "backfilled tombstone must be an xsd:dateTime, got {tombstone}"
    );
}

#[test]
fn cleanup_reports_stale_decisions_but_never_touches_active_ones() {
    let conn = test_store("cleanup-stale");
    let stale = DecisionModel::create(&conn, args("stale")).expect("create stale");
    let active = DecisionModel::create(&conn, args("active")).expect("create active");
    DecisionModel::supersede(&conn, &stale.decision_uri).expect("supersede");

    // Force the tombstone beyond the 30-day window.
    conn.update(
        &format!(
            "PREFIX zakhor: <http://zakhor/ns/> \
             PREFIX xsd: <http://www.w3.org/2001/XMLSchema#> \
             DELETE {{ <{}> zakhor:tombstone ?t . }} \
             INSERT {{ <{}> zakhor:tombstone \"{ANCIENT_TOMBSTONE}\"^^xsd:dateTime . }} \
             WHERE {{ <{}> zakhor:tombstone ?t . }}",
            stale.decision_uri.as_str(),
            stale.decision_uri.as_str(),
            stale.decision_uri.as_str()
        ),
        None::<&Cancellable>,
    )
    .expect("age the tombstone");

    let outcome = cleanup_stale_data(&conn).expect("cleanup");
    assert_eq!(outcome.tombstoned, 0, "nothing to backfill");
    assert_eq!(
        outcome.stale, 1,
        "the >30-day-old superseded decision is stale"
    );

    // Active decisions are never tombstoned or reported stale.
    assert!(
        tombstone_of(&conn, active.decision_uri.as_str()).is_none(),
        "active decisions must not be tombstoned"
    );
    assert_eq!(
        status_of(&conn, active.decision_uri.as_str()).as_deref(),
        Some("proposed")
    );
}

// ---------------------------------------------------------------------------
// Ordering backing for `sort=created` — nrl:added is real, sortable data
// ---------------------------------------------------------------------------

#[test]
fn created_sort_is_backed_by_nrl_added() {
    let conn = test_store("created-sort");
    let d = DecisionModel::create(&conn, args("created")).expect("create");

    // The exact ORDER BY shape the HTTP list handler emits.
    let rows = ask(
        &conn,
        "PREFIX zakhor: <http://zakhor/ns/> \
             PREFIX rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#> \
             PREFIX nrl: <http://tracker.api.gnome.org/ontology/v3/nrl#> \
             SELECT ?id ?status ?added WHERE { \
               ?id rdf:type zakhor:Decision . \
               OPTIONAL { ?id zakhor:decisionStatus ?status . } \
               OPTIONAL { ?id nrl:added ?added . } \
             } ORDER BY DESC(?added) LIMIT 1",
    );
    let [row] = rows.as_slice() else {
        panic!("expected exactly one decision, got {rows:?}")
    };
    assert_eq!(row[0], d.decision_uri.as_str());
    assert_eq!(
        row[1], "proposed",
        "the real status is bound, not a default"
    );
    assert!(
        !row[2].is_empty(),
        "nrl:added (the created sort key) must be bound"
    );
}

// ---------------------------------------------------------------------------
// The HTTP list handler's full query shape
// ---------------------------------------------------------------------------

/// Regression guard for the handler query, not just fragments: the list query
/// once dropped its `?outcome` OPTIONAL, which blanked every title and made
/// `q` search filter over an unbound variable (zero rows). Run the whole shape
/// the handler generates against a real store.
#[test]
fn list_handler_query_shape_binds_outcome_and_search() {
    let conn = test_store("list-shape");
    let alpha = DecisionModel::create(&conn, args("alpha")).expect("create alpha");
    DecisionModel::create(&conn, args("beta")).expect("create beta");

    let base = "PREFIX zakhor: <http://zakhor/ns/> \
         PREFIX rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#> \
         PREFIX nrl: <http://tracker.api.gnome.org/ontology/v3/nrl#>";

    let rows = ask(
        &conn,
        &format!(
            "{base} SELECT ?id ?outcome ?status ?added WHERE {{ \
               ?id rdf:type zakhor:Decision . \
               OPTIONAL {{ ?id zakhor:decisionOutcome ?outcome . }} \
               OPTIONAL {{ ?id zakhor:decisionStatus ?status . }} \
               OPTIONAL {{ ?id nrl:added ?added . }} \
               OPTIONAL {{ ?id nrl:modified ?modified . }} \
             }} ORDER BY DESC(?added) ?id LIMIT 20 OFFSET 0"
        ),
    );
    assert_eq!(rows.len(), 2, "both decisions must be listed");
    for row in &rows {
        assert!(
            !row[1].is_empty(),
            "every list row must carry its outcome as the title, got {row:?}"
        );
        assert_eq!(
            row[2], "proposed",
            "the real status is bound, not a default"
        );
    }

    // The `q` filter must actually match, not filter everything out.
    let search = ask(
        &conn,
        &format!(
            "{base} SELECT ?id ?outcome WHERE {{ \
               ?id rdf:type zakhor:Decision . \
               OPTIONAL {{ ?id zakhor:decisionOutcome ?outcome . }} \
               FILTER(CONTAINS(LCASE(?outcome), LCASE('alpha'))) \
             }} LIMIT 20"
        ),
    );
    assert_eq!(search.len(), 1, "search must match the decision outcome");
    assert_eq!(search[0][0], alpha.decision_uri.as_str());
}

// ---------------------------------------------------------------------------
// Status contract: create accepts proposed/accepted only; legacy `active`
// is migrated to `accepted` by the one-time backfill (#115).
// ---------------------------------------------------------------------------

#[test]
fn create_rejects_legacy_active_status() {
    let conn = test_store("legacy-active-rejected");
    let mut a = args("x");
    a.status = "active".into();
    assert!(
        DecisionModel::create(&conn, a).is_err(),
        "create must reject legacy active status"
    );
}

#[test]
fn migrate_legacy_active_status_backfills_to_accepted() {
    let conn = test_store("legacy-migrate");
    let d = iri("urn:uuid:99999999-8888-7777-6666-555555555555");
    let insert = format!(
        "PREFIX zakhor: <http://zakhor/ns/> \
         PREFIX rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#> \
         INSERT DATA {{ <{}> rdf:type <{}> ; <{}> \"active\" . }}",
        d.as_str(),
        "http://zakhor/ns/Decision",
        "http://zakhor/ns/decisionStatus"
    );
    conn.update(&insert, None::<&Cancellable>)
        .expect("insert legacy decision");
    let migrated = migrate_legacy_decision_status(&conn).expect("migration");
    assert_eq!(migrated, 1);
    assert_eq!(
        status_of(&conn, d.as_str()).as_deref(),
        Some("accepted"),
        "legacy active must become accepted"
    );
}

#[test]
fn transition_status_enforces_lifecycle_map() {
    let conn = test_store("transition-map");
    let d = DecisionModel::create(&conn, args("x")).expect("create proposed");
    assert_eq!(
        status_of(&conn, d.decision_uri.as_str()).as_deref(),
        Some("proposed")
    );

    // proposed -> accepted is legal.
    DecisionModel::transition_status(&conn, &d.decision_uri, "accepted")
        .expect("proposed -> accepted");
    assert_eq!(
        status_of(&conn, d.decision_uri.as_str()).as_deref(),
        Some("accepted")
    );

    // accepted -> rejected is illegal.
    assert!(DecisionModel::transition_status(&conn, &d.decision_uri, "rejected").is_err());
    // accepted -> proposed is illegal.
    assert!(DecisionModel::transition_status(&conn, &d.decision_uri, "proposed").is_err());

    // A fresh decision can be rejected directly from proposed.
    let e = DecisionModel::create(&conn, args("y")).expect("create proposed 2");
    DecisionModel::transition_status(&conn, &e.decision_uri, "rejected")
        .expect("proposed -> rejected");
    assert_eq!(
        status_of(&conn, e.decision_uri.as_str()).as_deref(),
        Some("rejected")
    );
}

#[test]
fn supersede_rejects_terminal_rejected_decisions() {
    let conn = test_store("supersede-terminal");
    let d = DecisionModel::create(&conn, args("terminal")).expect("create");
    DecisionModel::transition_status(&conn, &d.decision_uri, "rejected").expect("reject");

    let err = DecisionModel::supersede(&conn, &d.decision_uri)
        .expect_err("rejected is terminal and cannot be superseded");
    assert!(
        err.contains("invalid transition rejected -> superseded"),
        "unexpected error: {err}"
    );
    assert_eq!(
        status_of(&conn, d.decision_uri.as_str()).as_deref(),
        Some("rejected")
    );
    assert!(
        tombstone_of(&conn, d.decision_uri.as_str()).is_none(),
        "failed supersede must not write a tombstone"
    );

    let replacement = DecisionModel::create(
        &conn,
        CreateDecisionArgs {
            supersedes: Some(d.decision_uri.clone()),
            ..args("replacement")
        },
    )
    .expect("replacement decision is still durable");
    let warning = replacement
        .supersedes_warning
        .expect("create(supersedes) must surface the rejected transition");
    assert!(
        warning.contains("invalid transition rejected -> superseded"),
        "unexpected warning: {warning}"
    );
    assert_eq!(
        status_of(&conn, d.decision_uri.as_str()).as_deref(),
        Some("rejected")
    );
    let edges = ask(
        &conn,
        &format!(
            "PREFIX zakhor: <http://zakhor/ns/> \
             SELECT ?o WHERE {{ <{}> zakhor:supersedes ?o . }}",
            replacement.decision_uri.as_str()
        ),
    );
    assert!(
        edges.is_empty(),
        "create must not persist a supersedes edge when the target is rejected, got {edges:?}"
    );
}

#[test]
fn concurrent_transitions_cannot_overwrite_terminal_state() {
    let conn = test_store("transition-race");
    let d = DecisionModel::create(&conn, args("race")).expect("create");
    let barrier = std::sync::Barrier::new(2);
    let results = std::thread::scope(|scope| {
        let barrier = &barrier;
        let conn = &conn;
        let uri = &d.decision_uri;
        let accepted = scope.spawn(move || {
            barrier.wait();
            DecisionModel::transition_status(conn, uri, "accepted")
        });
        let rejected = scope.spawn(move || {
            barrier.wait();
            DecisionModel::transition_status(conn, uri, "rejected")
        });
        vec![
            accepted.join().expect("accepted worker"),
            rejected.join().expect("rejected worker"),
        ]
    });

    let successes = results.iter().filter(|result| result.is_ok()).count();
    assert_eq!(
        successes, 1,
        "exactly one competing transition may win: {results:?}"
    );
    let final_status = status_of(&conn, d.decision_uri.as_str()).expect("final status");
    assert!(
        final_status == "accepted" || final_status == "rejected",
        "unexpected final status: {final_status}"
    );
}
