use oxiri::Iri;
use zakhor_common::vocab;
use zakhor_storage::sparql::Prefix;

use super::*;

fn iri(value: &str) -> Iri<String> {
    Iri::parse(value.to_owned()).expect("test IRIs should be valid")
}

#[test]
fn test_create_decision_args_struct() {
    let args = CreateDecisionArgs {
        context: "Test context".into(),
        outcome: "Approved".into(),
        alternatives: vec!["Alt A".into(), "Alt B".into()],
        rationale: "Because".into(),
        affects: vec![iri("http://zakhor/ns/entity/e1")],
        derived_from: vec![],
        supersedes: None,
        conflicts_with: vec![],
        depends_on: vec![],
        project_uri: None,
        repository_uri: None,
        status: "proposed".into(),
    };
    assert_eq!(args.context, "Test context");
    assert_eq!(args.alternatives.len(), 2);
}

#[test]
fn test_build_create_decision_sparql_basic() {
    let args = CreateDecisionArgs {
        context: "Context".into(),
        outcome: "Outcome".into(),
        alternatives: vec!["Alternative 1".into()],
        rationale: "Rationale".into(),
        affects: vec![],
        derived_from: vec![],
        supersedes: None,
        conflicts_with: vec![],
        depends_on: vec![],
        project_uri: None,
        repository_uri: None,
        status: "proposed".into(),
    };
    let sparql = build_create_decision_sparql(&args, &iri("http://zakhor/ns/decision/test-1"));
    assert!(sparql.contains("INSERT DATA"));
    assert!(sparql.contains("rdf:type"));
    assert!(sparql.contains("decisionContext"));
    assert!(sparql.contains("decisionOutcome"));
    assert!(sparql.contains("decisionRationale"));
    assert!(sparql.contains("decisionStatus"));
    assert!(sparql.contains("proposed"));
    assert!(sparql.contains("Alternative 1"));
}

#[test]
fn test_build_create_decision_with_relations() {
    let args = CreateDecisionArgs {
        context: "Ctx".into(),
        outcome: "Out".into(),
        alternatives: vec![],
        rationale: "Rat".into(),
        affects: vec![iri("http://zakhor/ns/entity/e1")],
        derived_from: vec![iri("urn:uuid:obs-1")],
        supersedes: Some(iri("http://zakhor/ns/decision/old")),
        conflicts_with: vec![iri("http://zakhor/ns/decision/conflict")],
        depends_on: vec![iri("http://zakhor/ns/decision/dep")],
        project_uri: Some(iri("http://zakhor/ns/project/p1")),
        repository_uri: None,
        status: "proposed".into(),
    };
    let sparql = build_create_decision_sparql(&args, &iri("http://zakhor/ns/decision/test-2"));
    assert!(
        !sparql.contains("supersedes"),
        "supersedes edge is added only after the transition succeeds"
    );
    assert!(sparql.contains("conflictsWith"));
    assert!(sparql.contains("dependsOn"));
    assert!(sparql.contains("belongsToProject"));
    assert!(sparql.contains(Prefix::PROV_WAS_DERIVED_FROM));
    assert!(sparql.contains("provenanceGraph"));
}

#[test]
fn test_decision_status_constants() {
    assert_eq!(vocab::decision_status::ACTIVE, "active");
    assert_eq!(vocab::decision_status::SUPERSEDED, "superseded");
}

// ── Search index text ──────────────────────────────────────────────────────

/// A recorded decision must be findable by searching any part of it, so all
/// narrative fields are composed into one indexable blob.
#[test]
fn test_decision_index_text_includes_all_narrative_fields() {
    let args = CreateDecisionArgs {
        context: "We must choose a message bus".to_string(),
        outcome: "Adopt NATS".to_string(),
        alternatives: vec!["Kafka".to_string(), "RabbitMQ".to_string()],
        rationale: "Lower operational complexity".to_string(),
        affects: vec![],
        derived_from: vec![],
        supersedes: None,
        conflicts_with: vec![],
        depends_on: vec![],
        project_uri: None,
        repository_uri: None,
        status: "proposed".into(),
    };

    let text = decision_index_text(&args);

    assert!(
        text.contains("We must choose a message bus"),
        "context missing: {text}"
    );
    assert!(text.contains("Adopt NATS"), "decision missing: {text}");
    assert!(
        text.contains("Lower operational complexity"),
        "rationale missing: {text}"
    );
    assert!(text.contains("Kafka"), "alternative missing: {text}");
    assert!(text.contains("RabbitMQ"), "alternative missing: {text}");
}

/// Empty sections must be omitted rather than emitting a dangling header.
#[test]
fn test_decision_index_text_omits_empty_alternatives() {
    let args = CreateDecisionArgs {
        context: "ctx".to_string(),
        outcome: "out".to_string(),
        alternatives: vec![],
        rationale: "why".to_string(),
        affects: vec![],
        derived_from: vec![],
        supersedes: None,
        conflicts_with: vec![],
        depends_on: vec![],
        project_uri: None,
        repository_uri: None,
        status: "proposed".into(),
    };

    let text = decision_index_text(&args);

    assert!(
        !text.contains("Alternatives"),
        "should omit empty section: {text}"
    );
    assert!(!text.trim().is_empty());
}

/// Blank fields must not leave empty labels behind.
#[test]
fn test_decision_index_text_omits_blank_fields() {
    let args = CreateDecisionArgs {
        context: "   ".to_string(),
        outcome: "Adopt NATS".to_string(),
        alternatives: vec![],
        rationale: String::new(),
        affects: vec![],
        derived_from: vec![],
        supersedes: None,
        conflicts_with: vec![],
        depends_on: vec![],
        project_uri: None,
        repository_uri: None,
        status: "proposed".into(),
    };

    let text = decision_index_text(&args);

    assert!(text.contains("Adopt NATS"));
    assert!(
        !text.contains("Context:"),
        "blank context should be omitted: {text}"
    );
    assert!(
        !text.contains("Rationale:"),
        "blank rationale should be omitted: {text}"
    );
}

#[test]
fn test_build_create_decision_writes_number_and_repository_link() {
    let args = CreateDecisionArgs {
        context: "Ctx".into(),
        outcome: "Out".into(),
        alternatives: vec![],
        rationale: "Rat".into(),
        affects: vec![],
        derived_from: vec![],
        supersedes: None,
        conflicts_with: vec![],
        depends_on: vec![],
        project_uri: None,
        repository_uri: Some(iri("http://zakhor/ns/repository/r1")),
        status: "proposed".into(),
    };
    let sparql = build_create_decision_sparql(&args, &iri("http://zakhor/ns/decision/d1"));
    assert!(sparql.contains("DELETE"));
    assert!(sparql.contains("repositoryNextDecisionNumber"));
    assert!(sparql.contains("BIND(?old_number + 1 AS ?next_number)"));
    assert!(sparql.contains("<http://zakhor/ns/decisionNumber> ?next_number"));
    assert!(sparql.contains("belongsToRepository"));
}

#[test]
fn test_validate_transition_map() {
    assert!(DecisionModel::validate_transition("proposed", "accepted").is_ok());
    assert!(DecisionModel::validate_transition("proposed", "rejected").is_ok());
    assert!(DecisionModel::validate_transition("proposed", "superseded").is_ok());
    assert!(DecisionModel::validate_transition("accepted", "superseded").is_ok());
    assert!(DecisionModel::validate_transition("rejected", "accepted").is_err());
    assert!(DecisionModel::validate_transition("superseded", "accepted").is_err());
    assert!(DecisionModel::validate_transition("accepted", "proposed").is_err());
}

#[test]
fn conditional_transition_rejects_stale_source_status() {
    let conn = zakhor_test_util::test_store("stale-transition");
    let created = DecisionModel::create(
        &conn,
        CreateDecisionArgs {
            context: "race".into(),
            outcome: "race outcome".into(),
            alternatives: vec![],
            rationale: "race rationale".into(),
            affects: vec![],
            derived_from: vec![],
            supersedes: None,
            conflicts_with: vec![],
            depends_on: vec![],
            project_uri: None,
            repository_uri: None,
            status: "proposed".into(),
        },
    )
    .expect("create decision");

    // A second caller wins the race and commits `rejected` after this caller
    // validated the earlier `proposed` status.
    DecisionModel::transition_status(&conn, &created.decision_uri, "rejected")
        .expect("reject decision");

    let err = DecisionModel::apply_conditional_transition(
        &conn,
        &created.decision_uri,
        "proposed",
        "accepted",
        false,
        None,
    )
    .expect_err("stale proposed -> accepted transition must conflict");
    assert!(err.contains("status transition conflict"), "{err}");
    assert_eq!(
        DecisionModel::query_by_status(&conn, "rejected", 10).expect("query rejected"),
        vec![created.decision_uri]
    );
}
