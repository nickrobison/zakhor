use oxiri::Iri;
use zakhor_common::vocab;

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

/// Record a decision.
///
/// Validates the optional `project_uri` / `repository_uri` / `status` /
/// `supersedes` values and returns `ServiceError::BadRequest` when any is
/// malformed, so both transports reject them identically. A failure while
/// writing the decision is an `Internal` error.
///
/// When `repository_uri` is present, the decision model atomically reserves
/// the next per-repository number and inserts the decision in one update.
pub fn record_decision(
    conn: &tracker::SparqlConnection,
    args: &CreateDecisionInput,
) -> ServiceResult<DecisionOutcome> {
    let project_uri = parse_project_uri(args.project_uri.as_deref())?;
    let repository_uri = parse_repository_uri(args.repository_uri.as_deref())?;
    let status = parse_status(args.status.as_deref())?;

    let supersedes = parse_supersedes_uri(args.supersedes.as_deref())?;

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
    };

    let create_result = zakhor_model::decision::DecisionModel::create(conn, decision_args)
        .map_err(|e| ServiceError::internal(format!("Failed to record decision: {e}")))?;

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
