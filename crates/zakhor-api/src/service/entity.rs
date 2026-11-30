use tracker::prelude::SparqlCursorExtManual;

use crate::args::{EntityResult, QueryEntitiesResponse};
use crate::service::{ServiceError, ServiceResult};

/// Query entities whose label contains `pattern`, up to `limit` results.
///
/// Rows whose subject is not a well-formed entity URI are skipped, matching the
/// lenient import behaviour of both transports. A missing graph schema is
/// reported as an error; the HTTP layer chooses to translate that into an empty
/// 200 response, while the MCP layer surfaces it to the caller.
pub fn query_entities(
    conn: &tracker::SparqlConnection,
    pattern: &str,
    limit: u32,
) -> ServiceResult<QueryEntitiesResponse> {
    let sparql = crate::tools::build_entity_query(pattern, limit);
    let cursor = conn
        .query(&sparql, None::<&gio::Cancellable>)
        .map_err(|e| {
            if is_missing_schema_error(&e.to_string()) {
                ServiceError::missing_schema(e.to_string())
            } else {
                ServiceError::internal(format!("SPARQL query failed: {e}"))
            }
        })?;

    let mut entities = Vec::new();
    loop {
        match cursor.next(None::<&gio::Cancellable>) {
            Ok(true) => {
                let raw_uri = cursor.string(0).map(|s| s.to_string()).unwrap_or_default();
                // A stored row that is not a well-formed IRI is skipped.
                let Ok(uri) = zakhor_common::vocab::EntityUri::parse(raw_uri) else {
                    continue;
                };
                let label = cursor.string(1).map(|s| s.to_string()).unwrap_or_default();
                entities.push(EntityResult { uri, label });
            }
            Ok(false) => break,
            Err(e) => {
                return Err(ServiceError::internal(format!("Cursor error: {e}")));
            }
        }
    }

    let count = entities.len() as u64;
    Ok(QueryEntitiesResponse { entities, count })
}

fn is_missing_schema_error(error: &str) -> bool {
    let lower = error.to_ascii_lowercase();
    lower.contains("unknown class") || lower.contains("unknown property")
}
