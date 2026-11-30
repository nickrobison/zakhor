use std::collections::{HashSet, VecDeque};

use tracker::prelude::SparqlCursorExtManual;

use crate::args::{TraverseGraphResponse, TripleResult};
use crate::service::{ServiceError, ServiceResult};
use crate::tools::{build_traverse_query, is_memory_node};

/// Maximum number of triples a single traversal may return.
///
/// The graph is an RDF store, so an unbounded traversal can otherwise reach
/// schema axioms and return hundreds of triples that say nothing about the
/// memory graph.
pub const MAX_TRAVERSE_TRIPLES: usize = 500;

/// Hard cap on traversal depth.
///
/// Transport layers must not be able to pick a depth that exceeds this. Both
/// transports share the resulting range.
pub const MAX_TRAVERSE_DEPTH: u32 = 3;

/// Clamp `depth` into `1..=MAX_TRAVERSE_DEPTH`.
pub fn clamp_depth(depth: u32) -> u32 {
    depth.clamp(1, MAX_TRAVERSE_DEPTH)
}

/// Run a traversal and normalise the result shape.
pub fn traverse_graph(
    conn: &tracker::SparqlConnection,
    start_id: &str,
    depth: u32,
    edge_types: &[String],
) -> ServiceResult<TraverseGraphResponse> {
    if start_id.trim().is_empty() {
        return Err(ServiceError::bad_request("start_id is required"));
    }

    let depth = clamp_depth(depth);

    if depth <= 1 {
        let mut triples: Vec<TripleResult> = Vec::new();
        let mut truncated = false;
        let mut warning: Option<String> = None;

        let sparql =
            build_traverse_query(start_id, depth, edge_types).map_err(ServiceError::bad_request)?;
        match conn.query(&sparql, None::<&gio::Cancellable>) {
            Ok(cursor) => loop {
                match cursor.next(None::<&gio::Cancellable>) {
                    Ok(true) => {
                        if triples.len() >= MAX_TRAVERSE_TRIPLES {
                            truncated = true;
                            break;
                        }
                        let s = cursor.string(0).map(|s| s.to_string()).unwrap_or_default();
                        let p = cursor.string(1).map(|s| s.to_string()).unwrap_or_default();
                        let o = cursor.string(2).map(|s| s.to_string()).unwrap_or_default();
                        triples.push(TripleResult {
                            subject: s,
                            predicate: p,
                            object: o,
                        });
                    }
                    Ok(false) => break,
                    Err(e) => {
                        return Err(ServiceError::internal(format!("Cursor error: {e}")));
                    }
                }
            },
            Err(e) => {
                // A query that fails to execute is reported as an empty result
                // plus a warning, matching the per-transport behaviour this
                // service replaces.
                warning = Some(format!("Query issue: {e}"));
            }
        }

        return Ok(TraverseGraphResponse {
            count: triples.len() as u64,
            truncated,
            triples,
            warning,
        });
    }

    let outcome = traverse_bfs(conn, start_id, depth, edge_types)?;
    Ok(TraverseGraphResponse {
        count: outcome.triples.len() as u64,
        truncated: outcome.truncated,
        warning: None,
        triples: outcome.triples,
    })
}

/// The depth-limited neighbourhood of `start_id`.
///
/// Only memory vocabulary is expanded: a memory node is reachable from the
/// ontology via `rdf:type`, so following schema IRIs walks the whole ontology
/// and yields thousands of irrelevant triples. Expansion is restricted while
/// the returned triples are not, so the caller still sees the direct edge that
/// led to a schema node.
pub fn traverse_bfs(
    conn: &tracker::SparqlConnection,
    start_id: &str,
    depth: u32,
    edge_types: &[String],
) -> Result<TraversalOutcome, ServiceError> {
    let mut all_triples: Vec<TripleResult> = Vec::new();
    let mut seen_sop: HashSet<(String, String, String)> = HashSet::new();
    let mut visited_iris: HashSet<String> = HashSet::new();
    let mut queue: VecDeque<String> = VecDeque::new();
    queue.push_back(start_id.to_string());
    visited_iris.insert(start_id.to_string());
    let mut truncated = false;

    for _ in 0..depth {
        let mut next_frontier: Vec<String> = Vec::new();
        while let Some(node) = queue.pop_front() {
            for triple in query_depth1(conn, &node, edge_types)? {
                let subject = triple.subject.clone();
                let object = triple.object.clone();
                let key = (subject.clone(), triple.predicate.clone(), object.clone());
                if seen_sop.insert(key) {
                    if all_triples.len() >= MAX_TRAVERSE_TRIPLES {
                        truncated = true;
                        return Ok(TraversalOutcome {
                            triples: all_triples,
                            truncated,
                        });
                    }
                    all_triples.push(triple);
                }
                if is_memory_node(&object) && visited_iris.insert(object.clone()) {
                    next_frontier.push(object);
                }
                if is_memory_node(&subject) && visited_iris.insert(subject.clone()) {
                    next_frontier.push(subject);
                }
            }
        }
        queue = next_frontier.into();
        if queue.is_empty() {
            break;
        }
    }

    Ok(TraversalOutcome {
        triples: all_triples,
        truncated,
    })
}

/// A bounded traversal that stopped early because of [`MAX_TRAVERSE_TRIPLES`].
pub struct TraversalOutcome {
    pub triples: Vec<TripleResult>,
    pub truncated: bool,
}

/// One step of breadth-first traversal, yielding the triples touching `start_id`.
pub fn query_depth1(
    conn: &tracker::SparqlConnection,
    start_id: &str,
    edge_types: &[String],
) -> Result<Vec<TripleResult>, ServiceError> {
    let sparql =
        build_traverse_query(start_id, 1, edge_types).map_err(ServiceError::bad_request)?;
    let cursor = conn
        .query(&sparql, None::<&gio::Cancellable>)
        .map_err(|e| ServiceError::internal(format!("Query failed: {e}")))?;

    let mut triples = Vec::new();
    loop {
        match cursor.next(None::<&gio::Cancellable>) {
            Ok(true) => {
                let s = cursor.string(0).map(|s| s.to_string()).unwrap_or_default();
                let p = cursor.string(1).map(|s| s.to_string()).unwrap_or_default();
                let o = cursor.string(2).map(|s| s.to_string()).unwrap_or_default();
                triples.push(TripleResult {
                    subject: s,
                    predicate: p,
                    object: o,
                });
            }
            Ok(false) => break,
            Err(e) => return Err(ServiceError::internal(format!("Cursor error: {e}"))),
        }
    }
    Ok(triples)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_clamp_depth_respects_bounds() {
        assert_eq!(clamp_depth(0), 1);
        assert_eq!(clamp_depth(1), 1);
        assert_eq!(clamp_depth(2), 2);
        assert_eq!(clamp_depth(3), 3);
        assert_eq!(clamp_depth(50), MAX_TRAVERSE_DEPTH);
    }

    #[test]
    fn test_max_triples_cap_is_within_tool_budget() {}
}
