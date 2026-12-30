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
    /// Per-repository ADR number, present when created with a repository.
    pub number: Option<u32>,
    /// Human-readable code derived from the repository slug and number.
    pub code: Option<String>,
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
    if let Some(repo) = &repository_uri {
        match crate::project::repository_exists(conn, repo.as_str()) {
            Ok(true) => {}
            Ok(false) => {
                return Err(ServiceError::bad_request(format!(
                    "repository {} does not exist; create it first with create_repository and pass its repository_uri",
                    repo.as_str()
                )));
            }
            Err(e) => {
                return Err(ServiceError::internal(format!(
                    "Repository lookup failed: {e}"
                )));
            }
        }
    }

    let supersedes = parse_supersedes_uri(args.supersedes.as_deref())?;
    let repository_for_code = repository_uri.as_ref().map(|uri| uri.as_str().to_string());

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

    let number = create_result.number;
    let code = repository_for_code
        .as_deref()
        .zip(number)
        .and_then(|(repo, number)| decision_code(repo, number));

    Ok(DecisionOutcome {
        decision_uri: create_result.decision_uri,
        number,
        code,
        warning: create_result.supersedes_warning,
    })
}

/// Derive the human-readable decision code from a repository URI and number.
fn decision_code(repository_uri: &str, number: u32) -> Option<String> {
    let without_scheme = repository_uri.split_once("://")?.1;
    let path = &without_scheme[without_scheme.find('/')?..];
    let path = path.split(['#', '?']).next().unwrap_or(path);
    let slug = path.rsplit('/').find(|segment| !segment.is_empty())?;
    Some(format!("{slug}-{number:04}"))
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
