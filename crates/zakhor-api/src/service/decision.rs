use gio::Cancellable;
use oxiri::Iri;
use tracker::prelude::SparqlConnectionExtManual;
use zakhor_common::vocab;
use zakhor_storage::sparql::SparqlBuilder;

use crate::service::{ServiceError, ServiceResult};

/// The subset of the record_decision inputs needed to build a decision.
#[derive(Debug)]
pub struct CreateDecisionInput {
    pub context: String,
    pub outcome: String,
    pub alternatives: Vec<String>,
    pub rationale: String,
    pub affects: Vec<String>,
    pub derived_from: Vec<String>,
    pub project_uri: Option<String>,
    pub repository_uri: Option<String>,
    pub status: Option<String>,
    pub supersedes: Option<String>,
    pub conflicts_with: Vec<String>,
    pub depends_on: Vec<String>,
}

/// The result of a shared decision-recording operation.
#[derive(Debug)]
pub struct DecisionOutcome {
    pub decision_uri: Iri<String>,
    pub warning: Option<String>,
}

/// Serialize decision records so per-repository numbering stays atomic
/// across concurrent `record_decision` calls.
static NUMBERING_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Record a decision.
///
/// Validates the optional `project_uri` / `repository_uri` / `status` /
/// `supersedes` values and returns `ServiceError::BadRequest` when any is
/// malformed, so both transports reject them identically. A failure while
/// writing the decision is an `Internal` error.
///
/// When `repository_uri` is present, the decision gets the next
/// per-repository number: the repository counter is read under a numbering
/// lock, the new decision is created with that number, and the counter is
/// then advanced by one (atomic `DELETE {?old} INSERT {?new}` via
/// [`SparqlBuilder::delete_insert_where_increment`]).
pub fn record_decision(
    conn: &tracker::SparqlConnection,
    args: &CreateDecisionInput,
) -> ServiceResult<DecisionOutcome> {
    let project_uri = parse_project_uri(args.project_uri.as_deref())?;
    let repository_uri = parse_repository_uri(args.repository_uri.as_deref())?;
    let status = parse_status(args.status.as_deref())?;

    // Assign the per-repository decision number (if any) before creating
    // the decision: the number is written onto the decision node, and the
    // repository counter is advanced after the create.
    let number = match &repository_uri {
        Some(repo) => {
            let _guard = NUMBERING_LOCK
                .lock()
                .map_err(|_| ServiceError::internal("decision numbering lock poisoned"))?;
            ensure_repository_counter(conn, repo)?;
            let counter = read_repository_counter(conn, repo)?;
            Some((counter + 1) as u32)
        }
        None => None,
    };

    let supersedes = parse_supersedes_uri(args.supersedes.as_deref())?;

    let repo_for_counter = repository_uri.clone();

    let decision_args = zakhor_model::decision::CreateDecisionArgs {
        context: args.context.clone(),
        outcome: args.outcome.clone(),
        alternatives: args.alternatives.clone(),
        rationale: args.rationale.clone(),
        affects: parse_iris(&args.affects, "affects")?,
        derived_from: parse_iris(&args.derived_from, "derived_from")?,
        supersedes,
        conflicts_with: parse_iris(&args.conflicts_with, "conflicts_with")?,
        depends_on: parse_iris(&args.depends_on, "depends_on")?,
        project_uri,
        repository_uri,
        status,
        number,
    };

    let create_result = zakhor_model::decision::DecisionModel::create(conn, decision_args)
        .map_err(|e| ServiceError::internal(format!("Failed to record decision: {e}")))?;

    if number.is_some() {
        // Advance the repository counter past the number just assigned.
        let repo = repo_for_counter
            .as_ref()
            .expect("number assigned only when repository_uri present");
        increment_repository_counter(conn, repo)?;
    }

    Ok(DecisionOutcome {
        decision_uri: create_result.decision_uri,
        warning: create_result.supersedes_warning,
    })
}

fn parse_iris(values: &[String], field: &str) -> ServiceResult<Vec<Iri<String>>> {
    values
        .iter()
        .map(|value| {
            Iri::parse(value.clone()).map_err(|e| {
                ServiceError::bad_request(format!("Invalid {field} URI '{value}': {e}"))
            })
        })
        .collect()
}

/// Parse `project_uri` into the model's project-reference type.
fn parse_project_uri(raw: Option<&str>) -> ServiceResult<Option<Iri<String>>> {
    match raw {
        None => Ok(None),
        Some(uri) => Iri::parse(uri.to_string())
            .map(Some)
            .map_err(|e| ServiceError::bad_request(format!("Invalid project_uri '{uri}': {e}"))),
    }
}

/// Parse `supersedes` into the model's supersedes-reference type.
fn parse_supersedes_uri(raw: Option<&str>) -> ServiceResult<Option<Iri<String>>> {
    match raw {
        None => Ok(None),
        Some(uri) => Iri::parse(uri.to_string())
            .map(Some)
            .map_err(|e| ServiceError::bad_request(format!("Invalid supersedes URI '{uri}': {e}"))),
    }
}

/// Parse `repository_uri` into the model's repository-reference type.
fn parse_repository_uri(raw: Option<&str>) -> ServiceResult<Option<Iri<String>>> {
    match raw {
        None => Ok(None),
        Some(uri) => Iri::parse(uri.to_string())
            .map(Some)
            .map_err(|e| ServiceError::bad_request(format!("Invalid repository_uri '{uri}': {e}"))),
    }
}

/// Parse the optional status; defaults to `proposed`.
fn parse_status(raw: Option<&str>) -> ServiceResult<String> {
    match raw {
        None => Ok(vocab::decision_status::PROPOSED.to_string()),
        Some(status) => match status {
            vocab::decision_status::PROPOSED | vocab::decision_status::ACCEPTED => {
                Ok(status.to_string())
            }
            other => Err(ServiceError::bad_request(format!(
                "invalid status: {other} (expected proposed or accepted)"
            ))),
        },
    }
}

/// Read the repository's next-decision counter (0 when unset).
fn read_repository_counter(conn: &tracker::SparqlConnection, repo: &str) -> ServiceResult<u64> {
    let sparql = format!(
        "PREFIX zakhor: <http://zakhor/ns/> SELECT ?n WHERE {{ <{}> <{}> ?n . }}",
        repo,
        vocab::repository_next_decision_number_iri().as_str(),
    );
    let cursor = conn
        .query(&sparql, None::<&Cancellable>)
        .map_err(|e| ServiceError::internal(format!("counter query failed: {e}")))?;
    let has_row = cursor
        .next(None::<&Cancellable>)
        .map_err(|e| ServiceError::internal(format!("counter cursor error: {e}")))?;
    if !has_row {
        return Ok(0);
    }
    Ok(cursor.integer(0).max(0) as u64)
}

/// Insert the counter triple with value 0 when the repository has none.
///
/// The node is typed `zakhor:Repository` in the same INSERT DATA: the store
/// ontology declares `repositoryNextDecisionNumber` with domain Repository,
/// so Tracker rejects the property on an untyped subject. An agent recording
/// a decision against a fresh repository URI gets a (minimal, unlabelled)
/// repository node rather than a failed write. Re-inserting the type is a
/// no-op when the node already carries it.
fn ensure_repository_counter(conn: &tracker::SparqlConnection, repo: &str) -> ServiceResult<()> {
    if repository_counter_exists(conn, repo)? {
        return Ok(());
    }
    let sparql = format!(
        "PREFIX rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#>\nPREFIX zakhor: <http://zakhor/ns/>\nINSERT DATA {{ <{}> rdf:type zakhor:Repository ; <{}> 0 . }}",
        repo,
        vocab::repository_next_decision_number_iri().as_str(),
    );
    conn.update(&sparql, None::<&Cancellable>)
        .map_err(|e| ServiceError::internal(format!("counter insert failed: {e}")))?;
    Ok(())
}

fn repository_counter_exists(conn: &tracker::SparqlConnection, repo: &str) -> ServiceResult<bool> {
    let sparql = format!(
        "PREFIX zakhor: <http://zakhor/ns/> SELECT ?n WHERE {{ <{}> <{}> ?n . }} LIMIT 1",
        repo,
        vocab::repository_next_decision_number_iri().as_str(),
    );
    let cursor = conn
        .query(&sparql, None::<&Cancellable>)
        .map_err(|e| ServiceError::internal(format!("counter query failed: {e}")))?;
    let has_row = cursor
        .next(None::<&Cancellable>)
        .map_err(|e| ServiceError::internal(format!("counter cursor error: {e}")))?;
    Ok(has_row)
}

/// Advance the repository counter by one via the atomic
/// `DELETE {?old} INSERT {?new}` increment.
fn increment_repository_counter(conn: &tracker::SparqlConnection, repo: &str) -> ServiceResult<()> {
    let sparql = SparqlBuilder::delete_insert_where_increment(
        repo,
        vocab::repository_next_decision_number_iri().as_str(),
    );
    conn.update(&sparql, None::<&Cancellable>)
        .map_err(|e| ServiceError::internal(format!("counter increment failed: {e}")))?;
    Ok(())
}
