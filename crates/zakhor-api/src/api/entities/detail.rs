use axum::{Json, extract::Path, extract::State};
use oxiri::Iri;
use serde::Serialize;
use tracker::prelude::SparqlCursorExtManual;
use zakhor_common::vocab::{EntityUri, ObservationUri, RelationPredicate};
use zakhor_model::pipeline::Relation;

use super::ApiState;
use crate::api::error::{ApiError, ApiResult};
use zakhor_storage::sparql::prefix_declarations;

// ---------------------------------------------------------------------------
// Response types
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct EntityDetail {
    #[schema(value_type = String)]
    pub uri: EntityUri,
    pub label: String,
    pub types: Vec<String>,
    pub related_decisions: Vec<super::EntityRef>,
    pub related_observations: Vec<ObservationRef>,
    pub relationships: Vec<Relation>,
    pub source_locations: Vec<SourceLocation>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct EntityRef {
    #[schema(value_type = String)]
    pub uri: EntityUri,
    pub label: String,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ObservationRef {
    #[schema(value_type = String)]
    pub uri: ObservationUri,
    pub text: String,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct SourceLocation {
    #[schema(value_type = String)]
    pub uri: Iri<String>,
    pub label: String,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct EntityDecisionsResponse {
    pub decisions: Vec<DecisionRef>,
    pub count: usize,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct DecisionRef {
    pub id: String,
    pub title: String,
    pub status: String,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct EntityObservationsResponse {
    pub observations: Vec<ObservationRef>,
    pub count: usize,
}

// ---------------------------------------------------------------------------
// SPARQL query builders
// ---------------------------------------------------------------------------

/// Build a SELECT query returning all properties of an entity.
fn build_entity_properties_query(entity_id: &str) -> String {
    let prefixes = prefix_declarations();
    format!(
        "{prefixes}SELECT ?p ?o
WHERE {{
  <{id}> ?p ?o .
}}",
        prefixes = prefixes,
        id = entity_id,
    )
}

/// Build a SELECT query returning observations that reference an entity.
fn build_entity_observations_query(entity_id: &str, limit: u32) -> String {
    let prefixes = prefix_declarations();
    format!(
        "{prefixes}SELECT DISTINCT ?obs ?text
WHERE {{
  ?obs zakhor:hasEntity <{id}> .
  ?obs nie:plainTextContent ?text .
}}
LIMIT {limit}",
        prefixes = prefixes,
        id = entity_id,
        limit = limit,
    )
}

/// Build a SELECT query returning relations that involve an entity
/// (as either subject or object).
fn build_entity_relations_query(entity_id: &str) -> String {
    let prefixes = prefix_declarations();
    format!(
        "{prefixes}SELECT ?s ?p ?o ?label
WHERE {{
  {{ <{id}> ?p ?o . BIND(<{id}> AS ?s) }}
  UNION
  {{ ?s ?p <{id}> . BIND(<{id}> AS ?o) }}
  OPTIONAL {{ ?p rdfs:label ?label . }}
}}",
        prefixes = prefixes,
        id = entity_id,
    )
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

#[utoipa::path(
    get,
    path = "/api/v1/entities/{id}",
    params(
        ("id" = String, Path, description = "Entity ID (URI)")
    ),
    responses(
        (status = OK, description = "Entity detail", body = EntityDetail),
        (status = NOT_FOUND, description = "Entity not found", body = crate::api::error::ErrorBody)
    )
)]
pub async fn get_entity(
    State(state): State<ApiState>,
    Path(id): Path<String>,
) -> ApiResult<Json<EntityDetail>> {
    let id = id.trim();
    if id.is_empty() {
        return Err(ApiError::bad_request("id is required"));
    }
    let entity_id = EntityUri::parse(id)
        .map_err(|e| ApiError::bad_request(format!("Invalid entity id '{id}': {e}")))?;

    // Entity detail is a series of synchronous Tracker queries; run them on
    // the blocking pool so the async runtime is not blocked.
    let state = state.clone();
    let detail = tokio::task::spawn_blocking(move || -> ApiResult<EntityDetail> {
        let id = entity_id.as_str();

        // Get entity properties
        let sparql = build_entity_properties_query(id);
        let cursor = state
            .connection()
            .query(&sparql, None::<&gio::Cancellable>)
            .map_err(|e| ApiError::internal(format!("SPARQL error: {e}")))?;

        let zakhor_prefix = "http://zakhor/ns/";
        let rdfs_label = "http://www.w3.org/2000/01/rdf-schema#label";
        let rdf_type = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";
        let mut label = String::new();
        let mut types = Vec::new();
        let mut found_entity = false;

        while cursor
            .next(None::<&gio::Cancellable>)
            .map_err(|e| ApiError::internal(format!("Cursor error: {e}")))?
        {
            let p = cursor.string(0).map(|s| s.to_string()).unwrap_or_default();
            let o = cursor.string(1).map(|s| s.to_string()).unwrap_or_default();

            if p == rdfs_label {
                label = o;
            } else if p == rdf_type && o == format!("{}Entity", zakhor_prefix) {
                found_entity = true;
            } else if p == rdf_type && o != format!("{}Entity", zakhor_prefix) {
                // Capture additional type badges
                let type_name = o
                    .trim_start_matches(zakhor_prefix)
                    .trim_start_matches("http://www.w3.org/1999/02/22-rdf-syntax-ns#")
                    .to_string();
                if !type_name.is_empty() && type_name != "Class" && type_name != "Resource" {
                    types.push(type_name);
                }
            }
        }

        if !found_entity && label.is_empty() {
            return Err(ApiError::bad_request(format!("Entity not found: {id}")));
        }

        if types.is_empty() {
            types.push("Entity".to_string());
        }

        // Fetch related observations
        let observations = fetch_entity_observations(state.connection(), id)?;

        // Fetch relationships
        let relationships = fetch_entity_relations(state.connection(), id)?;

        Ok(EntityDetail {
            uri: entity_id,
            label,
            types,
            related_decisions: vec![],
            related_observations: observations,
            relationships,
            source_locations: vec![],
        })
    })
    .await
    .map_err(|e| ApiError::internal(format!("Entity detail task failed: {e}")))??;

    Ok(Json(detail))
}

#[utoipa::path(
    get,
    path = "/api/v1/entities/{id}/decisions",
    params(
        ("id" = String, Path, description = "Entity ID (URI)")
    ),
    responses(
        (status = OK, description = "Related decisions", body = EntityDecisionsResponse)
    )
)]
pub async fn get_entity_decisions(
    State(_state): State<ApiState>,
    Path(_id): Path<String>,
) -> ApiResult<Json<EntityDecisionsResponse>> {
    // Entity-to-decision relationships are not modeled in the current
    // SPARQL store. Return an empty list — this endpoint will return
    // real data once the link is modeled.
    Ok(Json(EntityDecisionsResponse {
        decisions: vec![],
        count: 0,
    }))
}

#[utoipa::path(
    get,
    path = "/api/v1/entities/{id}/observations",
    params(
        ("id" = String, Path, description = "Entity ID (URI)")
    ),
    responses(
        (status = OK, description = "Related observations", body = EntityObservationsResponse)
    )
)]
pub async fn get_entity_observations(
    State(state): State<ApiState>,
    Path(id): Path<String>,
) -> ApiResult<Json<EntityObservationsResponse>> {
    let id = id.trim();
    if id.is_empty() {
        return Err(ApiError::bad_request("id is required"));
    }
    let entity_id = EntityUri::parse(id)
        .map_err(|e| ApiError::bad_request(format!("Invalid entity id '{id}': {e}")))?;

    // Entity lookup is synchronous; run it on the blocking pool.
    let state = state.clone();
    let observations = tokio::task::spawn_blocking(move || {
        fetch_entity_observations(state.connection(), entity_id.as_str())
    })
    .await
    .map_err(|e| ApiError::internal(format!("Entity observations task failed: {e}")))??;
    let count = observations.len();

    Ok(Json(EntityObservationsResponse {
        observations,
        count,
    }))
}

// ---------------------------------------------------------------------------
// Helper functions
// ---------------------------------------------------------------------------

fn fetch_entity_observations(
    conn: &tracker::SparqlConnection,
    entity_id: &str,
) -> Result<Vec<ObservationRef>, ApiError> {
    let sparql = build_entity_observations_query(entity_id, 50);
    let cursor = match conn.query(&sparql, None::<&gio::Cancellable>) {
        Ok(cursor) => cursor,
        Err(error) if super::is_missing_schema_error(&error.to_string()) => return Ok(Vec::new()),
        Err(e) => return Err(ApiError::internal(format!("SPARQL error: {e}"))),
    };

    let mut observations = Vec::new();
    while cursor
        .next(None::<&gio::Cancellable>)
        .map_err(|e| ApiError::internal(format!("Cursor error: {e}")))?
    {
        // A stored row that is not a well-formed IRI is skipped rather than
        // failing the whole request — the store is not the trust boundary here.
        let raw_uri = cursor.string(0).map(|s| s.to_string()).unwrap_or_default();
        let Ok(uri) = ObservationUri::parse(raw_uri) else {
            continue;
        };
        let text = cursor.string(1).map(|s| s.to_string()).unwrap_or_default();
        observations.push(ObservationRef { uri, text });
    }
    Ok(observations)
}

fn fetch_entity_relations(
    conn: &tracker::SparqlConnection,
    entity_id: &str,
) -> Result<Vec<Relation>, ApiError> {
    let sparql = build_entity_relations_query(entity_id);
    let cursor = conn
        .query(&sparql, None::<&gio::Cancellable>)
        .map_err(|e| ApiError::internal(format!("SPARQL error: {e}")))?;

    let mut relations = Vec::new();
    while cursor
        .next(None::<&gio::Cancellable>)
        .map_err(|e| ApiError::internal(format!("Cursor error: {e}")))?
    {
        let s = cursor.string(0).map(|s| s.to_string()).unwrap_or_default();
        let p = cursor.string(1).map(|s| s.to_string()).unwrap_or_default();
        let o = cursor.string(2).map(|s| s.to_string()).unwrap_or_default();
        let label = cursor.string(3).map(|s| s.to_string()).unwrap_or_default();

        // Filter out rdf:type and rdfs:label triples (already captured in types/label)
        if p == "http://www.w3.org/1999/02/22-rdf-syntax-ns#type"
            || p == "http://www.w3.org/2000/01/rdf-schema#label"
        {
            continue;
        }

        // A stored row that is not a well-formed IRI is skipped rather than
        // failing the whole request; the store is the source of truth here.
        let (Ok(subject_uri), Ok(predicate_uri), Ok(object_uri)) = (
            EntityUri::parse(s.as_str()),
            RelationPredicate::parse(p.as_str()),
            EntityUri::parse(o.as_str()),
        ) else {
            continue;
        };
        relations.push(Relation {
            subject_uri,
            predicate_uri,
            object_uri,
            label,
        });
    }
    Ok(relations)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_build_entity_properties_query() {
        let q = build_entity_properties_query("urn:uuid:abc");
        assert!(q.contains("SELECT ?p ?o"));
        assert!(q.contains("<urn:uuid:abc>"));
    }

    #[test]
    fn test_build_entity_observations_query() {
        let q = build_entity_observations_query("urn:uuid:entity-1", 10);
        assert!(q.contains("zakhor:hasEntity"));
        assert!(q.contains("nie:plainTextContent"));
        assert!(q.contains("LIMIT 10"));
        assert!(q.contains("<urn:uuid:entity-1>"));
    }

    #[test]
    fn test_build_entity_relations_query() {
        let q = build_entity_relations_query("urn:uuid:rel-test");
        assert!(q.contains("UNION"));
        assert!(q.contains("<urn:uuid:rel-test>"));
        assert!(q.contains("rdfs:label"));
    }

    #[test]
    fn test_entity_detail_defaults() {
        let detail = EntityDetail {
            uri: EntityUri::parse("urn:uuid:abc").unwrap(),
            label: "Test Entity".to_string(),
            types: vec!["Entity".to_string()],
            related_decisions: vec![],
            related_observations: vec![],
            relationships: vec![],
            source_locations: vec![],
        };
        assert_eq!(detail.uri.as_str(), "urn:uuid:abc");
        assert_eq!(detail.types.len(), 1);
        assert_eq!(detail.types[0], "Entity");
    }

    #[test]
    fn test_entity_observations_response_empty() {
        let resp = EntityObservationsResponse {
            observations: vec![],
            count: 0,
        };
        assert_eq!(resp.count, 0);
        assert!(resp.observations.is_empty());
    }

    #[test]
    fn test_entity_decisions_response_empty() {
        let resp = EntityDecisionsResponse {
            decisions: vec![],
            count: 0,
        };
        assert_eq!(resp.count, 0);
        assert!(resp.decisions.is_empty());
    }

    #[test]
    fn test_observation_ref() {
        let obs = ObservationRef {
            uri: ObservationUri::parse("urn:uuid:obs-1").unwrap(),
            text: "Some observation".to_string(),
        };
        assert_eq!(obs.uri.as_str(), "urn:uuid:obs-1");
        assert_eq!(obs.text, "Some observation");
    }
}
