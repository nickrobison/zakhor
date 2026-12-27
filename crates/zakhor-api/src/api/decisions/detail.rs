use axum::{Json, extract::Path, extract::State};
use serde::Serialize;

use super::ApiState;
use crate::api::error::{ApiError, ApiResult};
use zakhor_common::vocab::DecisionUri;
use zakhor_model::decision::DecisionModel;

// ---------------------------------------------------------------------------
// Response types
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct EvidenceItem {
    pub source: String,
    pub content: String,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct DecisionDetail {
    pub id: String,
    pub title: String,
    pub status: String,
    pub created: Option<String>,
    pub modified: Option<String>,
    pub context: String,
    pub outcome: String,
    pub rationale: String,
    pub alternatives: Vec<String>,
    pub evidence: Vec<EvidenceItem>,
    pub entities: Vec<zakhor_model::pipeline::EntityRef>,
    pub related_decision_ids: Vec<String>,
    /// Per-repository decision number; absent for unnumbered decisions.
    pub number: Option<u32>,
    /// Human code (`<repo-slug>-<number>`); derived, never stored.
    pub code: Option<String>,
    pub repository_uri: Option<String>,
    pub project_uri: Option<String>,
    /// Decisions this one supersedes.
    pub supersedes: Vec<String>,
    /// Decisions that supersede this one.
    pub superseded_by: Vec<String>,
    pub conflicts_with: Vec<String>,
    pub depends_on: Vec<String>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ProvenanceItem {
    pub step: String,
    pub label: String,
    pub source: String,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ProvenanceResponse {
    pub chain: Vec<ProvenanceItem>,
    pub count: usize,
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

#[utoipa::path(
    get,
    path = "/api/v1/decisions/{id}",
    params(
        ("id" = String, Path, description = "Decision ID (URI)")
    ),
    responses(
        (status = OK, description = "Decision detail", body = DecisionDetail),
        (status = NOT_FOUND, description = "Decision not found", body = crate::api::error::ErrorBody)
    )
)]
pub async fn get_decision(
    State(state): State<ApiState>,
    Path(id): Path<String>,
) -> ApiResult<Json<DecisionDetail>> {
    let id = id.trim();
    if id.is_empty() {
        return Err(ApiError::bad_request("id is required"));
    }
    let decision_id = DecisionUri::parse(id)
        .map_err(|e| ApiError::bad_request(format!("Invalid decision id '{id}': {e}")))?;

    // The fetch is synchronous Tracker work shared with MCP; run it on the
    // blocking pool so the async runtime is not blocked.
    let state = state.clone();
    let detail = tokio::task::spawn_blocking(move || -> ApiResult<DecisionDetail> {
        // Decision not found and "ontology still loading" are both reported
        // as a missing decision: the graph genuinely has none yet.
        let snapshot = match DecisionModel::get(state.connection(), decision_id.as_iri()) {
            Ok(Some(snapshot)) => snapshot,
            Ok(None) => {
                return Err(ApiError::bad_request(format!(
                    "Decision not found: {}",
                    decision_id.as_str()
                )));
            }
            Err(error) if crate::api::decisions::is_missing_schema_error(&error) => {
                return Err(ApiError::bad_request(format!(
                    "Decision not found: {}",
                    decision_id.as_str()
                )));
            }
            Err(error) => return Err(ApiError::internal(error)),
        };

        Ok(decision_detail_from_snapshot(snapshot))
    })
    .await
    .map_err(|e| ApiError::internal(format!("Decision detail task failed: {e}")))??;

    Ok(Json(detail))
}

/// Map the model snapshot onto the REST detail response.
fn decision_detail_from_snapshot(
    snapshot: zakhor_model::decision::DecisionSnapshot,
) -> DecisionDetail {
    let code = snapshot
        .number
        .as_ref()
        .zip(snapshot.repository_uri.as_deref())
        .and_then(|(number, repo)| zakhor_common::decision_code::decision_code(repo, *number));
    let title = if snapshot.outcome.is_empty() {
        snapshot.id.clone()
    } else {
        snapshot.outcome.clone()
    };
    DecisionDetail {
        id: snapshot.id,
        title,
        status: snapshot.status,
        created: snapshot.created,
        // No per-decision modified *time* exists: Tracker's nrl:modified is
        // a modification counter, not a displayable timestamp.
        modified: None,
        context: snapshot.context,
        outcome: snapshot.outcome,
        rationale: snapshot.rationale,
        alternatives: snapshot.alternatives,
        evidence: vec![],
        entities: vec![],
        related_decision_ids: vec![],
        number: snapshot.number,
        code,
        repository_uri: snapshot.repository_uri,
        project_uri: snapshot.project_uri,
        supersedes: snapshot.supersedes,
        superseded_by: snapshot.superseded_by,
        conflicts_with: snapshot.conflicts_with,
        depends_on: snapshot.depends_on,
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/decisions/{id}/provenance",
    params(
        ("id" = String, Path, description = "Decision ID (URI)")
    ),
    responses(
        (status = OK, description = "Decision provenance chain", body = ProvenanceResponse),
        (status = BAD_REQUEST, description = "Invalid decision ID", body = crate::api::error::ErrorBody)
    )
)]
pub async fn get_decision_provenance(
    State(_state): State<ApiState>,
    Path(_id): Path<String>,
) -> ApiResult<Json<ProvenanceResponse>> {
    // Provenance is not currently modeled in the SPARQL store.
    // Return an empty chain — this will be wired when provenance data is available.
    Ok(Json(ProvenanceResponse {
        chain: vec![],
        count: 0,
    }))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_decision_detail_alternatives() {
        let detail = DecisionDetail {
            id: "urn:uuid:abc".to_string(),
            title: "Test".to_string(),
            status: "proposed".to_string(),
            created: None,
            modified: None,
            context: "ctx".to_string(),
            outcome: "out".to_string(),
            rationale: "rat".to_string(),
            alternatives: vec!["A".to_string(), "B".to_string()],
            evidence: vec![],
            entities: vec![],
            related_decision_ids: vec![],
            number: Some(7),
            code: Some("my-repo-0007".to_string()),
            repository_uri: Some("http://zakhor/ns/repository/my-repo".to_string()),
            project_uri: None,
            supersedes: vec![],
            superseded_by: vec![],
            conflicts_with: vec![],
            depends_on: vec![],
        };
        assert_eq!(detail.alternatives.len(), 2);
        assert_eq!(detail.outcome, "out");
        assert_eq!(detail.code.as_deref(), Some("my-repo-0007"));
    }

    #[test]
    fn test_provenance_response_empty() {
        let resp = ProvenanceResponse {
            chain: vec![],
            count: 0,
        };
        assert_eq!(resp.count, 0);
        assert!(resp.chain.is_empty());
    }
}
