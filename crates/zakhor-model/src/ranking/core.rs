//! Graph Importance Ranking
//!
//! Scores entities by their connectivity in the knowledge graph using 2-hop
//! traversal.  An entity that connects to many other entities (directly or
//! through a shared intermediary) receives a higher importance score.

use gio::Cancellable;
use oxiri::Iri;
use serde::Serialize;
use std::collections::HashMap;
use tracker::SparqlConnection;
use tracker::prelude::SparqlCursorExtManual;
use zakhor_search::ScoredDoc;
use zakhor_storage::sparql::Prefix;

/// A scored entity from the graph ranking.
#[derive(Clone, Debug, Serialize)]
pub struct ScoredEntity {
    pub uri: Iri<String>,
    pub label: String,
    /// Raw connectivity score (number of unique 2-hop connections).
    pub connectivity: u64,
    /// Normalised importance between 0.0 and 1.0.
    pub importance: f64,
}

/// Compute graph importance for all entities in the store.
///
/// For each entity, counts the number of unique entities reachable within
/// 2 hops (excluding the entity itself). The result is sorted by descending
/// connectivity. Importance is normalised to the range 0.0..=1.0 by dividing
/// by the highest observed connectivity (or 0.0 when nothing is connected).
pub fn compute_importance(conn: &SparqlConnection) -> Result<Vec<ScoredEntity>, String> {
    let entities = list_labeled_entities(conn)?;
    let counts = fetch_all_2hop_counts(conn)?;

    let mut scored: Vec<ScoredEntity> = Vec::with_capacity(entities.len());
    let mut max_score: f64 = 0.0;
    for (uri, label) in &entities {
        let connectivity = counts.get(uri).copied().unwrap_or(0) as f64;
        if connectivity > max_score {
            max_score = connectivity;
        }
        scored.push(ScoredEntity {
            uri: uri.clone(),
            label: label.clone(),
            connectivity: counts.get(uri).copied().unwrap_or(0),
            importance: 0.0,
        });
    }

    for entity in &mut scored {
        entity.importance = if max_score > 0.0 {
            entity.connectivity as f64 / max_score
        } else {
            0.0
        };
    }

    // Sort by connectivity descending
    scored.sort_by_key(|b| std::cmp::Reverse(b.connectivity));
    Ok(scored)
}

/// Count how many other entities are reachable from any labeled entity within
/// 2 SPARQL hops.
///
/// Single bulk query returning distinct (entity, connected) pairs — one query
/// for the whole store instead of one per entity.
fn fetch_all_2hop_counts(conn: &SparqlConnection) -> Result<HashMap<Iri<String>, u64>, String> {
    let sparql = r#"PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>

SELECT DISTINCT ?entity ?connected WHERE {
  ?entity rdfs:label ?label .
  {
    ?entity ?p1 ?connected .
    FILTER (?connected != ?entity)
  } UNION {
    ?connected ?p2 ?entity .
    FILTER (?connected != ?entity)
  } UNION {
    ?entity ?p3 ?mid .
    ?mid ?p4 ?connected .
    FILTER (?entity != ?mid && ?entity != ?connected && ?mid != ?connected)
  }
}"#
    .to_string();

    let cursor = conn
        .query(&sparql, None::<&Cancellable>)
        .map_err(|e| format!("2-hop query failed: {e}"))?;

    let mut counts: HashMap<Iri<String>, u64> = HashMap::new();
    while cursor
        .next(None::<&Cancellable>)
        .map_err(|e| format!("Cursor error: {e}"))?
    {
        let Some(entity) = cursor.string(0) else {
            continue;
        };
        let Some(connected) = cursor.string(1) else {
            continue;
        };
        let Ok(entity_iri) = Iri::parse(entity.to_string()) else {
            continue;
        };
        let Ok(_connected_iri) = Iri::parse(connected.to_string()) else {
            continue;
        };
        *counts.entry(entity_iri).or_insert(0) += 1;
    }
    Ok(counts)
}

/// List all entities with an `rdfs:label`.
fn list_labeled_entities(conn: &SparqlConnection) -> Result<HashMap<Iri<String>, String>, String> {
    let sparql = r#"PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>

SELECT DISTINCT ?entity ?label WHERE {
  ?entity rdfs:label ?label .
}
ORDER BY ?entity"#
        .to_string();

    let cursor = conn
        .query(&sparql, None::<&Cancellable>)
        .map_err(|e| format!("List entities query failed: {e}"))?;

    let mut entities = HashMap::new();
    while cursor
        .next(None::<&Cancellable>)
        .map_err(|e| format!("Cursor error: {e}"))?
    {
        let uri = cursor.string(0).map(|s| s.to_string()).unwrap_or_default();
        let label = cursor.string(1).map(|s| s.to_string()).unwrap_or_default();
        if !uri.is_empty() {
            match Iri::parse(uri) {
                Ok(iri) => {
                    entities.insert(iri, label);
                }
                Err(e) => {
                    tracing::warn!(error = %e, "Skipping invalid entity URI in ranking");
                }
            }
        }
    }

    Ok(entities)
}

// ---------------------------------------------------------------------------
// Provenance Quality Ranking (Phase 2.2)
// ---------------------------------------------------------------------------

/// Score an entity's provenance by counting how many decisions reference it.
///
/// An entity referenced by many decisions (via `zakhor:evidenceFor` or
/// `zakhor:provenanceGraph`) has higher provenance quality.
pub fn compute_provenance_quality(
    conn: &SparqlConnection,
    entity_uri: &Iri<String>,
) -> Result<f64, String> {
    let quality_map = compute_provenance_quality_map(conn)?;
    Ok(quality_map.get(entity_uri).copied().unwrap_or(0.0))
}

/// Compute provenance quality for every entity in one batched query.
///
/// Single GROUP BY query counting decisions per entity — avoids the
/// per-result/per-entity N+1 query pattern.
pub fn compute_provenance_quality_map(
    conn: &SparqlConnection,
) -> Result<HashMap<Iri<String>, f64>, String> {
    let sparql = format!(
        r#"PREFIX zakhor: <{ns}>
SELECT ?entity (COUNT(?decision) AS ?count) WHERE {{
  {{ ?decision zakhor:provenanceGraph ?entity . }}
  UNION
  {{ ?decision zakhor:evidenceFor ?entity . }}
}} GROUP BY ?entity"#,
        ns = Prefix::ZAKHOR,
    );

    let cursor = conn
        .query(&sparql, None::<&Cancellable>)
        .map_err(|e| format!("Provenance query failed: {e}"))?;

    let mut map: HashMap<Iri<String>, f64> = HashMap::new();
    while cursor
        .next(None::<&Cancellable>)
        .map_err(|e| format!("Cursor error: {e}"))?
    {
        let Some(entity) = cursor
            .string(0)
            .and_then(|s| Iri::parse(s.to_string()).ok())
        else {
            continue;
        };
        let count = cursor.integer(1);
        map.insert(entity, (count as f64).min(10.0) / 10.0);
    }
    Ok(map)
}

/// Combine graph importance and provenance quality into a single ranking score.
///
/// `graph_weight` and `provenance_weight` control the contribution of each
/// factor (default: 0.6 and 0.4 respectively).
pub fn compute_combined_score(
    graph_importance: f64,
    provenance_quality: f64,
    graph_weight: f64,
    provenance_weight: f64,
) -> f64 {
    graph_importance * graph_weight + provenance_quality * provenance_weight
}

/// Boost applied to a hybrid search score from graph importance + provenance.
pub fn ranking_boost(graph_importance: f64, provenance_quality: f64) -> f64 {
    1.0 + graph_importance * 0.3 + provenance_quality * 0.2
}

// ---------------------------------------------------------------------------
// Ranked Hybrid Search (Phase 2.3)
// ---------------------------------------------------------------------------

/// Apply graph importance and provenance quality boosts to hybrid search results.
///
/// For each result, queries the SPARQL store for the entity URI and re-ranks
/// by `score * (1.0 + graph_importance * 0.3 + provenance_quality * 0.2)`.
///
/// `raw_results` — output of `tools::hybrid_search()`
/// `conn` — SPARQL connection for ranking queries
pub fn rank_search_results(
    raw_results: Vec<ScoredDoc>,
    conn: &SparqlConnection,
) -> Result<Vec<ScoredDoc>, String> {
    if raw_results.is_empty() {
        return Ok(Vec::new());
    }

    let importance = compute_importance(conn)?;
    let importance_by_uri: HashMap<Iri<String>, f64> = importance
        .into_iter()
        .map(|e| (e.uri.clone(), e.importance))
        .collect();

    let provenance_by_uri = compute_provenance_quality_map(conn)?;

    let mut ranked: Vec<ScoredDoc> = Vec::with_capacity(raw_results.len());
    for doc in raw_results {
        let (graph_score, provenance_score) = match Iri::parse(doc.id.clone()) {
            Ok(entity_iri) => {
                let provenance_quality = provenance_by_uri.get(&entity_iri).copied().unwrap_or(0.0);
                let graph_score = importance_by_uri.get(&entity_iri).copied().unwrap_or(0.0);
                (graph_score, provenance_quality)
            }
            Err(e) => {
                tracing::warn!(id = %doc.id, error = %e, "Skipping ranking boosts for invalid entity URI");
                (0.0, 0.0)
            }
        };
        let boost = ranking_boost(graph_score, provenance_score);
        ranked.push(ScoredDoc {
            id: doc.id,
            score: doc.score * boost,
            text: doc.text,
            kind: doc.kind,
        });
    }

    ranked.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    Ok(ranked)
}
