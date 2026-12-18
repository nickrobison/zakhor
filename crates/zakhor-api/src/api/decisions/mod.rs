use axum::{
    Json,
    extract::{Path, Query, State},
};
use oxiri::Iri;
use serde::{Deserialize, Serialize};

use super::ApiState;
use crate::api::error::{ApiError, ApiResult};
use zakhor_model::decision::{
    DecisionListArgs, DecisionModel, validate_list_sort, validate_list_status,
};

mod detail;

pub use detail::*;

// ---------------------------------------------------------------------------
// Query parameters
// ---------------------------------------------------------------------------

fn default_limit() -> u32 {
    20
}

fn clamp_limit(limit: u32) -> u32 {
    limit.clamp(1, 100)
}

/// Decision statuses that actually exist in the model. `proposed`/`archived`
/// were previously accepted but never matchable (#96); they are now rejected
/// instead of silently returning empty result sets.
fn validate_status(status: Option<&str>) -> Result<Option<String>, ApiError> {
    validate_list_status(status).map_err(ApiError::bad_request)
}

/// Sort keys that are backed by stored data. Tracker auto-maintains
/// `nrl:added` (creation time) and `nrl:modified` (modification counter), so
/// both orderings are real. `referenced`/`confidence` were previously accepted
/// but ignored; they are now rejected (#96).
fn validate_sort(sort: Option<&str>) -> Result<Option<String>, ApiError> {
    validate_list_sort(sort).map_err(ApiError::bad_request)
}

/// Validate a caller-supplied repository/project scope URI.
fn validate_scope(value: &str, what: &str) -> Result<String, ApiError> {
    if value.trim().is_empty() {
        return Err(ApiError::bad_request(format!("{what} is required")));
    }
    Iri::parse(value.trim().to_string())
        .map(|_| value.trim().to_string())
        .map_err(|e| ApiError::bad_request(format!("invalid {what} '{value}': {e}")))
}

fn is_missing_schema_error(error: &str) -> bool {
    let lower = error.to_ascii_lowercase();
    lower.contains("unknown class") || lower.contains("unknown property")
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
pub struct DecisionListQuery {
    /// Filter by status: proposed, accepted, rejected, superseded
    status: Option<String>,
    /// Sort field: created (newest first), modified (most recently modified first)
    sort: Option<String>,
    /// Full-text search over decision outcome
    q: Option<String>,
    /// Scope the list to one repository (its URI)
    repository_uri: Option<String>,
    /// Scope the list to one project (its URI)
    project_uri: Option<String>,
    #[serde(default = "default_limit")]
    limit: u32,
    #[serde(default)]
    offset: u32,
}

// ---------------------------------------------------------------------------
// Response types
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct DecisionSummary {
    pub id: String,
    pub title: String,
    pub status: String,
    pub created: Option<String>,
    pub modified: Option<String>,
    /// Per-repository decision number, assigned on record (only decisions
    /// recorded against a repository carry one).
    pub number: Option<u32>,
    /// Human code (`<repo-slug>-<number>`, e.g. `my-repo-0007`); derived,
    /// never stored. Absent when the decision has no repository or number.
    pub code: Option<String>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct DecisionListResponse {
    pub decisions: Vec<DecisionSummary>,
    pub count: usize,
    pub total: usize,
}

// ---------------------------------------------------------------------------
// Shared mapping: model rows -> REST summaries
// ---------------------------------------------------------------------------

/// Map a model list page into the REST response shape, deriving human codes.
fn map_list_page(page: zakhor_model::decision::DecisionListPage) -> DecisionListResponse {
    let count = page.decisions.len();
    let decisions = page
        .decisions
        .into_iter()
        .map(|item| {
            let code = item
                .number
                .as_ref()
                .zip(item.repository_uri.as_deref())
                .and_then(|(number, repo)| {
                    zakhor_common::decision_code::decision_code(repo, *number)
                });
            DecisionSummary {
                id: item.id,
                title: item.outcome,
                status: item.status,
                created: item.created,
                // There is no per-decision modified *time*: Tracker maintains
                // nrl:modified as a modification counter, which is not a
                // displayable timestamp. Ordering by it is still honoured via
                // `sort=modified`.
                modified: None,
                number: item.number,
                code,
            }
        })
        .collect();
    DecisionListResponse {
        decisions,
        count,
        total: page.total,
    }
}

/// Run the shared list implementation on the blocking pool and translate the
/// two flavours of "no decisions yet" into an empty page.
fn run_list(state: &ApiState, args: DecisionListArgs) -> Result<DecisionListResponse, ApiError> {
    let list = || -> Result<DecisionListResponse, ApiError> {
        match DecisionModel::list(state.connection(), &args) {
            Ok(page) => Ok(map_list_page(page)),
            Err(error) if is_missing_schema_error(&error) => Ok(DecisionListResponse {
                decisions: vec![],
                count: 0,
                total: 0,
            }),
            Err(error) => Err(ApiError::internal(error)),
        }
    };
    list()
}

/// Build list args from REST query parameters, validating status, sort, and
/// scope URIs. Invalid values are 400s; valid ones pass through.
fn list_args(
    q: Option<String>,
    status: Option<String>,
    sort: Option<String>,
    repository_uri: Option<String>,
    project_uri: Option<String>,
    limit: u32,
    offset: u32,
) -> Result<DecisionListArgs, ApiError> {
    let status = validate_status(status.as_deref())?;
    let sort = validate_sort(sort.as_deref())?;
    let repository_uri = repository_uri
        .map(|r| validate_scope(&r, "repository_uri"))
        .transpose()?;
    let project_uri = project_uri
        .map(|p| validate_scope(&p, "project_uri"))
        .transpose()?;
    Ok(DecisionListArgs {
        repository_uri,
        project_uri,
        status,
        q: q.filter(|value| !value.trim().is_empty()),
        sort,
        limit: clamp_limit(limit),
        offset,
    })
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

#[utoipa::path(
    get,
    path = "/api/v1/decisions",
    params(DecisionListQuery),
    responses(
        (status = OK, description = "Decision list", body = DecisionListResponse),
        (status = BAD_REQUEST, description = "Invalid query params", body = crate::api::error::ErrorBody)
    )
)]
pub async fn list_decisions(
    State(state): State<ApiState>,
    Query(query): Query<DecisionListQuery>,
) -> ApiResult<Json<DecisionListResponse>> {
    let args = list_args(
        query.q,
        query.status,
        query.sort,
        query.repository_uri,
        query.project_uri,
        query.limit,
        query.offset,
    )?;

    // The listing query is synchronous Tracker work; run it on the blocking
    // pool so the async runtime is not blocked.
    let state = state.clone();
    let response = tokio::task::spawn_blocking(move || run_list(&state, args))
        .await
        .map_err(|e| ApiError::internal(format!("Decision list task failed: {e}")))??;
    Ok(Json(response))
}

/// Shared handler body for `/projects/{id}/decisions` and
/// `/repositories/{id}/decisions`: the same list implementation scoped by
/// the shared `belongsTo*` predicates.
/// Shared handler body for `/projects/{id}/decisions` and
/// `/repositories/{id}/decisions`: the same list implementation scoped by
/// the shared `belongsTo*` predicates.
async fn scoped_decisions(
    state: State<ApiState>,
    path: Path<String>,
    scope: fn(&mut DecisionListArgs, String),
    what: &'static str,
) -> ApiResult<Json<DecisionListResponse>> {
    let mut args = DecisionListArgs::default();
    let uri = validate_scope(&path.0, what)?;
    scope(&mut args, uri);
    args.limit = clamp_limit(default_limit());

    let state = state.clone();
    let response = tokio::task::spawn_blocking(move || run_list(&state, args))
        .await
        .map_err(|e| ApiError::internal(format!("Decision list task failed: {e}")))??;
    Ok(Json(response))
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{id}/decisions",
    params(
        ("id" = String, Path, description = "Project URI")
    ),
    responses(
        (status = OK, description = "Decisions linked to the project", body = DecisionListResponse),
        (status = BAD_REQUEST, description = "Invalid project id", body = crate::api::error::ErrorBody)
    )
)]
pub async fn get_project_decisions(
    state: State<ApiState>,
    path: Path<String>,
) -> ApiResult<Json<DecisionListResponse>> {
    scoped_decisions(
        state,
        path,
        |args, uri| args.project_uri = Some(uri),
        "project id",
    )
    .await
}

#[utoipa::path(
    get,
    path = "/api/v1/repositories/{id}/decisions",
    params(
        ("id" = String, Path, description = "Repository URI")
    ),
    responses(
        (status = OK, description = "Decisions recorded against the repository", body = DecisionListResponse),
        (status = BAD_REQUEST, description = "Invalid repository id", body = crate::api::error::ErrorBody)
    )
)]
pub async fn get_repository_decisions(
    state: State<ApiState>,
    path: Path<String>,
) -> ApiResult<Json<DecisionListResponse>> {
    scoped_decisions(
        state,
        path,
        |args, uri| args.repository_uri = Some(uri),
        "repository id",
    )
    .await
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use zakhor_model::decision::DecisionSnapshot;

    #[test]
    fn test_default_limit() {
        assert_eq!(default_limit(), 20);
    }

    #[test]
    fn test_clamp_limit() {
        assert_eq!(clamp_limit(0), 1);
        assert_eq!(clamp_limit(50), 50);
        assert_eq!(clamp_limit(500), 100);
    }

    #[test]
    fn test_validate_status_accepts_supported_values() {
        assert_eq!(validate_status(None).unwrap(), None);
        for status in ["proposed", "accepted", "rejected", "superseded"] {
            assert_eq!(
                validate_status(Some(status)).unwrap(),
                Some(status.to_string())
            );
        }
        // `active` is legacy-only: the one-time migration backfills it to
        // `accepted`, after which the honest-status contract rejects it.
        assert!(validate_status(Some("active")).is_err());
        // Statuses that never exist in the model are rejected rather than
        // silently matching zero rows (#96).
        assert!(validate_status(Some("archived")).is_err());
        assert!(validate_status(Some("invalid")).is_err());
    }

    #[test]
    fn test_validate_sort_accepts_supported_values() {
        assert_eq!(validate_sort(None).unwrap(), None);
        assert_eq!(
            validate_sort(Some("created")).unwrap(),
            Some("created".to_string())
        );
        assert_eq!(
            validate_sort(Some("modified")).unwrap(),
            Some("modified".to_string())
        );
        // Sort keys with no backing data are rejected rather than ignored (#96).
        assert!(validate_sort(Some("referenced")).is_err());
        assert!(validate_sort(Some("confidence")).is_err());
        assert!(validate_sort(Some("invalid")).is_err());
    }

    #[test]
    fn test_is_missing_schema_error() {
        assert!(is_missing_schema_error(
            "Unknown class 'http://zakhor/ns/Decision'"
        ));
        assert!(is_missing_schema_error(
            "Unknown property 'zakhor:decisionOutcome'"
        ));
        assert!(!is_missing_schema_error("Cursor error"));
    }

    #[test]
    fn test_list_args_reject_invalid_scope_uris() {
        let err = list_args(None, None, None, Some("not a uri".into()), None, 20, 0).unwrap_err();
        assert!(
            matches!(err, ApiError::BadRequest(ref m) if m.contains("invalid repository_uri")),
            "got: {err:?}"
        );

        let err = list_args(None, None, None, None, Some("".into()), 20, 0).unwrap_err();
        assert!(
            matches!(err, ApiError::BadRequest(ref m) if m.contains("project_uri is required")),
            "got: {err:?}"
        );

        // Valid scopes pass through trimmed.
        let args = list_args(
            None,
            None,
            None,
            Some(" http://zakhor/ns/repository/r ".into()),
            None,
            20,
            0,
        )
        .unwrap();
        assert_eq!(
            args.repository_uri.as_deref(),
            Some("http://zakhor/ns/repository/r")
        );
    }

    #[test]
    fn test_list_args_defaults_and_validation() {
        let args = list_args(
            Some("  ".into()),
            Some("proposed".into()),
            Some("modified".into()),
            None,
            None,
            500,
            0,
        )
        .unwrap();
        // Whitespace-only q is dropped rather than filtering on spaces.
        assert_eq!(args.q, None);
        assert_eq!(args.status.as_deref(), Some("proposed"));
        assert_eq!(args.sort.as_deref(), Some("modified"));
        assert_eq!(args.limit, 100, "clamp applies to every caller");
    }

    #[test]
    fn test_map_list_page_derives_codes() {
        let page = zakhor_model::decision::DecisionListPage {
            total: 1,
            decisions: vec![zakhor_model::decision::DecisionListItem {
                id: "urn:uuid:1".into(),
                outcome: "Alpha".into(),
                status: "proposed".into(),
                number: Some(7),
                created: Some("2026-01-01T00:00:00Z".into()),
                repository_uri: Some("http://zakhor/ns/repository/my-repo".into()),
                project_uri: None,
            }],
        };
        let resp = map_list_page(page);
        assert_eq!(resp.total, 1);
        assert_eq!(resp.count, 1);
        assert_eq!(resp.decisions[0].code.as_deref(), Some("my-repo-0007"));
        assert_eq!(resp.decisions[0].number, Some(7));
        assert_eq!(resp.decisions[0].title, "Alpha");
    }

    #[test]
    fn test_map_list_page_without_repository_has_no_code() {
        let page = zakhor_model::decision::DecisionListPage {
            total: 0,
            decisions: vec![zakhor_model::decision::DecisionListItem {
                id: "urn:uuid:2".into(),
                outcome: "Beta".into(),
                status: "accepted".into(),
                number: None,
                created: None,
                repository_uri: None,
                project_uri: None,
            }],
        };
        let resp = map_list_page(page);
        assert_eq!(resp.decisions[0].code, None);
        assert_eq!(resp.decisions[0].number, None);
    }

    #[test]
    fn test_decision_summary_schema() {
        let summary = DecisionSummary {
            id: "urn:uuid:abc".to_string(),
            title: "Test decision".to_string(),
            status: "proposed".to_string(),
            created: None,
            modified: None,
            number: None,
            code: None,
        };
        assert_eq!(summary.id, "urn:uuid:abc");
        assert_eq!(summary.status, "proposed");
    }

    #[test]
    fn test_decision_list_response_defaults() {
        let resp = DecisionListResponse {
            decisions: vec![],
            count: 0,
            total: 0,
        };
        assert_eq!(resp.decisions.len(), 0);
        assert_eq!(resp.count, 0);
        assert_eq!(resp.total, 0);
    }

    // The snapshot fields feed the detail handler; a compile-time shape
    // check documents the dependency without duplicating model tests.
    #[test]
    fn test_snapshot_shape_feeds_detail() {
        let snapshot = DecisionSnapshot {
            id: "urn:uuid:1".into(),
            status: "proposed".into(),
            outcome: "out".into(),
            ..DecisionSnapshot::default()
        };
        assert_eq!(snapshot.outcome, "out");
    }
}
