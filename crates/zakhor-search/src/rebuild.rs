//! Shared SPARQL projection used by both index rebuilds.
//!
//! The lexical (BM25) and semantic (embedding) indexes must agree on *what* is
//! indexable, otherwise a rebuild makes the two disagree and hybrid fusion
//! ranks against mismatched corpora. Both therefore read from here.
//!
//! Observations (`nie:InformationElement`) carry their own text. Decisions do
//! not: a decision stores its prose across several `zakhor:` predicates and has
//! no `nie:identifier` or `nie:plainTextContent`, so it is invisible to a plain
//! `nie:InformationElement` query. Without an explicit projection a recorded
//! decision is write-only — it can never be found again.

use std::collections::HashMap;

use tracker::SparqlConnection;
use tracker::prelude::SparqlCursorExtManual;

use zakhor_common::error::{ZakhorError, ZakhorResult};
use zakhor_common::vocab;

/// A single indexable document: its stable id and the text to index for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexableDoc {
    pub id: String,
    pub text: String,
}

const OBSERVATIONS_QUERY: &str = "\
    PREFIX nie: <http://www.semanticdesktop.org/ontologies/2007/01/19/nie#>\n\
    PREFIX rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#>\n\
    SELECT ?identifier ?text WHERE {\n\
        ?id rdf:type nie:InformationElement ;\n\
            nie:identifier ?identifier ;\n\
            nie:plainTextContent ?text .\n\
    }";

/// Decisions, one row per decision. The narrative fields are single-valued, so
/// they project cleanly; alternatives are multi-valued and fetched separately.
fn decisions_query() -> String {
    format!(
        "\
    PREFIX rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#>\n\
    SELECT ?id ?context ?outcome ?rationale WHERE {{\n\
        ?id rdf:type <{decision}> ;\n\
            <{context}> ?context ;\n\
            <{outcome}> ?outcome ;\n\
            <{rationale}> ?rationale .\n\
        FILTER NOT EXISTS {{\n\
            ?id <{status_iri}> ?status_value .\n\
            FILTER(STR(?status_value) != \"{status}\")\n\
        }}\n\
    }}",
        decision = vocab::decision_iri(),
        context = vocab::decision_context_iri(),
        outcome = vocab::decision_outcome_iri(),
        rationale = vocab::decision_rationale_iri(),
        status_iri = vocab::decision_status_iri(),
        status = vocab::decision_status::SUPERSEDED,
    )
}

fn alternatives_query() -> String {
    format!(
        "\
    PREFIX rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#>\n\
    SELECT ?id ?alternative WHERE {{\n\
        ?id rdf:type <{decision}> ;\n\
            <{alternative}> ?alternative .\n\
    }}",
        decision = vocab::decision_iri(),
        alternative = vocab::decision_alternative_iri(),
    )
}

fn fetch_observations(conn: &SparqlConnection) -> ZakhorResult<Vec<IndexableDoc>> {
    let cursor = conn
        .query(OBSERVATIONS_QUERY, None::<&gio::Cancellable>)
        .map_err(|e| ZakhorError::Database(format!("observation query failed: {e}")))?;

    let mut docs = Vec::new();
    while cursor
        .next(None::<&gio::Cancellable>)
        .map_err(|e| ZakhorError::Database(format!("observation cursor failed: {e}")))?
    {
        let Some(identifier) = cursor.string(0) else {
            continue;
        };
        let Some(text) = cursor.string(1) else {
            continue;
        };
        docs.push(IndexableDoc {
            id: identifier.to_string(),
            text: text.to_string(),
        });
    }
    Ok(docs)
}

fn fetch_decisions(conn: &SparqlConnection) -> ZakhorResult<Vec<IndexableDoc>> {
    // Alternatives are keyed by decision URI and merged back before composing.
    let mut alternatives: HashMap<String, Vec<String>> = HashMap::new();
    let cursor = conn
        .query(&alternatives_query(), None::<&gio::Cancellable>)
        .map_err(|e| ZakhorError::Database(format!("decision alternatives query failed: {e}")))?;
    while cursor
        .next(None::<&gio::Cancellable>)
        .map_err(|e| ZakhorError::Database(format!("alternatives cursor failed: {e}")))?
    {
        if let (Some(id), Some(alternative)) = (cursor.string(0), cursor.string(1)) {
            alternatives
                .entry(id.to_string())
                .or_default()
                .push(alternative.to_string());
        }
    }

    let cursor = conn
        .query(&decisions_query(), None::<&gio::Cancellable>)
        .map_err(|e| ZakhorError::Database(format!("decision query failed: {e}")))?;

    let mut docs = Vec::new();
    while cursor
        .next(None::<&gio::Cancellable>)
        .map_err(|e| ZakhorError::Database(format!("decision cursor failed: {e}")))?
    {
        let Some(id) = cursor.string(0).map(|s| s.to_string()) else {
            continue;
        };
        let context = cursor.string(1).map(|s| s.to_string()).unwrap_or_default();
        let outcome = cursor.string(2).map(|s| s.to_string()).unwrap_or_default();
        let rationale = cursor.string(3).map(|s| s.to_string()).unwrap_or_default();
        let alts = alternatives.get(&id).cloned().unwrap_or_default();

        let text = zakhor_common::decision_text::decision_index_text(
            &context, &outcome, &rationale, &alts,
        );
        if text.is_empty() {
            continue;
        }
        docs.push(IndexableDoc { id, text });
    }
    Ok(docs)
}

/// Every document that should be searchable, observations first then decisions.
pub fn fetch_all(conn: &SparqlConnection) -> ZakhorResult<Vec<IndexableDoc>> {
    let mut docs = fetch_observations(conn)?;
    docs.extend(fetch_decisions(conn)?);
    Ok(docs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decision_query_targets_the_decision_class() {
        let q = decisions_query();
        assert!(q.contains("zakhor/ns/Decision"), "{q}");
        assert!(q.contains("decisionOutcome"), "{q}");
        assert!(q.contains("decisionContext"), "{q}");
        assert!(q.contains("decisionRationale"), "{q}");
    }

    #[test]
    fn alternatives_query_targets_the_alternative_predicate() {
        let q = alternatives_query();
        assert!(q.contains("zakhor/ns/Decision"), "{q}");
        assert!(q.contains("zakhor/ns/alternative"), "{q}");
    }

    /// The rebuild must not silently narrow to observations, which is what made
    /// decisions unfindable.
    #[test]
    fn observation_query_is_unchanged_and_decisions_are_covered_separately() {
        assert!(OBSERVATIONS_QUERY.contains("nie:InformationElement"));
        assert!(decisions_query().contains("zakhor/ns/Decision"));
    }

    /// The query-string assertions above cannot tell a working projection from
    /// one that matches the right IRIs but returns nothing. This runs
    /// `fetch_all` against a real store holding a real decision, which is the
    /// only way to catch a shape mismatch between the projection and the
    /// triples `record_decision` actually writes.
    #[test]
    fn fetch_all_returns_a_decision_written_the_way_record_decision_writes_it() {
        use std::sync::atomic::{AtomicU64, Ordering};
        use tracker::prelude::SparqlConnectionExtManual;

        static N: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "zakhor-rebuild-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create temp store dir");

        let conn = zakhor_storage::tracker_db::init_db(
            path.to_str().expect("utf-8 temp path"),
            &zakhor_common::config::extraction_defaults::default_relation_labels(),
        )
        .expect("init rebuild test db");

        let decision_uri = "urn:uuid:11111111-2222-3333-4444-555555555555";
        let context = "ZakhorRebuildToken_Q7W2 must choose a bus";
        let outcome = "Adopt NATS";
        let rationale = "Lower operational complexity";

        let insert = format!(
            "INSERT DATA {{
                <{decision_uri}> a <{dec}> ;
                    <{ctx}> \"{context}\" ;
                    <{out}> \"{outcome}\" ;
                    <{rat}> \"{rationale}\" .
            }}",
            dec = vocab::decision_iri(),
            ctx = vocab::decision_context_iri(),
            out = vocab::decision_outcome_iri(),
            rat = vocab::decision_rationale_iri(),
        );

        conn.update(insert.as_str(), None::<&gio::Cancellable>)
            .expect("insert decision triples");

        let docs = fetch_all(&conn).expect("fetch_all over a store holding a decision");

        let doc = docs
            .iter()
            .find(|d| d.id == decision_uri)
            .unwrap_or_else(|| {
                panic!(
                    "rebuild projection dropped the decision; \
                     fetch_all returned {:?}",
                    docs
                )
            });

        for expected in [context, outcome, rationale] {
            assert!(
                doc.text.contains(expected),
                "indexed text missing {expected:?}, got {:?}",
                doc.text
            );
        }

        let _ = std::fs::remove_dir_all(&path);
    }
}
