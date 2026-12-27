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

/// Which kind of memory a document is, carried on every index doc so search
/// can return typed results instead of string-heuristic guesses (#116).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocKind {
    Observation,
    Decision,
}

impl DocKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            DocKind::Observation => "observation",
            DocKind::Decision => "decision",
        }
    }
}

/// A single indexable document: its stable id, its kind, and the text to index.
///
/// Decision documents additionally carry their repository link and
/// per-repository number, which the UI uses to render real decision cards.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexableDoc {
    pub id: String,
    pub text: String,
    pub kind: DocKind,
    pub repository_uri: Option<String>,
    pub number: Option<u32>,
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
///
/// The repository link and decision number are optional bindings: decisions
/// recorded without a repository carry neither. They are indexed on the doc so
/// `search_hybrid` can return a real decision card without a second query.
///
/// Superseded decisions are excluded so a superseded decision disappears from
/// search on rebuild. The `NOT EXISTS` sub-pattern must match *only* the
/// superseded status: inverting the inner comparison instead drops every
/// decision that carries a status, and `record_decision` always writes one.
fn decisions_query() -> String {
    format!(
        "\
    PREFIX rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#>\n\
    SELECT ?id ?context ?outcome ?rationale ?repository ?number WHERE {{\n\
        ?id rdf:type <{decision}> ;\n\
            <{context}> ?context ;\n\
            <{outcome}> ?outcome ;\n\
            <{rationale}> ?rationale .\n\
        OPTIONAL {{ ?id <{repository}> ?repository . }}\n\
        OPTIONAL {{ ?id <{number}> ?number . }}\n\
        FILTER NOT EXISTS {{\n\
            ?id <{status_iri}> ?status_value .\n\
            FILTER(STR(?status_value) = \"rejected\" || STR(?status_value) = \"superseded\")\n\
        }}\n\
    }}",
        decision = vocab::decision_iri(),
        context = vocab::decision_context_iri(),
        outcome = vocab::decision_outcome_iri(),
        rationale = vocab::decision_rationale_iri(),
        status_iri = vocab::decision_status_iri(),
        repository = vocab::belongs_to_repository_iri(),
        number = vocab::decision_number_iri(),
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
            kind: DocKind::Observation,
            repository_uri: None,
            number: None,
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
        let repository_uri = cursor.string(4).map(|s| s.to_string());
        let number = if cursor.is_bound(5) {
            Some(cursor.integer(5).max(0) as u32)
        } else {
            None
        };
        let alts = alternatives.get(&id).cloned().unwrap_or_default();

        let text = zakhor_common::decision_text::decision_index_text(
            &context, &outcome, &rationale, &alts,
        );
        if text.is_empty() {
            continue;
        }
        docs.push(IndexableDoc {
            id,
            text,
            kind: DocKind::Decision,
            repository_uri,
            number,
        });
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

    /// The status filter must exclude *superseded* decisions only. Inverting
    /// the inner comparison instead excludes every decision that has a status,
    /// which is all of them.
    #[test]
    fn decision_query_excludes_only_superseded_status() {
        let q = decisions_query();
        assert!(q.contains("= \"superseded\""), "{q}");
        assert!(!q.contains("!= \"superseded\""), "{q}");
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

    /// Build a throwaway Tracker store, run `f` against it, then remove it.
    fn with_store<T>(f: impl FnOnce(&tracker::SparqlConnection) -> T) -> T {
        use std::sync::atomic::{AtomicU64, Ordering};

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

        let out = f(&conn);

        let _ = std::fs::remove_dir_all(&path);
        out
    }

    /// Insert a decision exactly the way `DecisionModel::create` writes one,
    /// including its `decisionStatus`. Leaving the status out is what let an
    /// inverted status filter pass the original regression test.
    fn insert_decision(conn: &tracker::SparqlConnection, uri: &str, token: &str, status: &str) {
        use tracker::prelude::SparqlConnectionExtManual;

        let insert = format!(
            "INSERT DATA {{
                <{uri}> a <{dec}> ;
                    <{ctx}> \"{token} must choose a bus\" ;
                    <{out}> \"Adopt NATS\" ;
                    <{rat}> \"Lower operational complexity\" ;
                    <{st}> \"{status}\" .
            }}",
            dec = vocab::decision_iri(),
            ctx = vocab::decision_context_iri(),
            out = vocab::decision_outcome_iri(),
            rat = vocab::decision_rationale_iri(),
            st = vocab::decision_status_iri(),
        );
        conn.update(insert.as_str(), None::<&gio::Cancellable>)
            .expect("insert decision triples");
    }

    /// The query-string assertions above cannot tell a working projection from
    /// one that matches the right IRIs but returns nothing. This runs
    /// `fetch_all` against a real store holding a real decision, which is the
    /// only way to catch a shape mismatch between the projection and the
    /// triples `record_decision` actually writes.
    #[test]
    fn fetch_all_returns_an_active_decision_written_the_way_record_decision_writes_it() {
        with_store(|conn| {
            let decision_uri = "urn:uuid:11111111-2222-3333-4444-555555555555";
            let token = "ZakhorRebuildToken_Q7W2";
            insert_decision(conn, decision_uri, token, vocab::decision_status::PROPOSED);

            let docs = fetch_all(conn).expect("fetch_all over a store holding a decision");

            let doc = docs
                .iter()
                .find(|d| d.id == decision_uri)
                .unwrap_or_else(|| {
                    panic!(
                        "rebuild projection dropped an active decision; \
                         fetch_all returned {docs:?}"
                    )
                });

            assert!(
                doc.text.contains(token),
                "indexed text missing {token:?}, got {:?}",
                doc.text
            );
            for expected in ["Adopt NATS", "Lower operational complexity"] {
                assert!(
                    doc.text.contains(expected),
                    "indexed text missing {expected:?}, got {:?}",
                    doc.text
                );
            }
        });
    }

    /// Superseded decisions must not be indexed. This is the half of the status
    /// filter the active-decision test cannot cover: a filter that drops
    /// nothing, or one that is inverted, both keep the active case green.
    #[test]
    fn fetch_all_excludes_a_superseded_decision() {
        with_store(|conn| {
            let active_uri = "urn:uuid:aaaaaaaa-0000-0000-0000-000000000001";
            let superseded_uri = "urn:uuid:bbbbbbbb-0000-0000-0000-000000000002";
            insert_decision(
                conn,
                active_uri,
                "ZakhorRebuildToken_ACTIVE",
                vocab::decision_status::PROPOSED,
            );
            insert_decision(
                conn,
                superseded_uri,
                "ZakhorRebuildToken_SUPERSEDED",
                vocab::decision_status::SUPERSEDED,
            );

            let docs = fetch_all(conn).expect("fetch_all over a store holding decisions");
            let ids: Vec<&str> = docs.iter().map(|d| d.id.as_str()).collect();

            assert!(
                ids.contains(&active_uri),
                "active decision missing from rebuild projection: {ids:?}"
            );
            assert!(
                !ids.contains(&superseded_uri),
                "superseded decision must not be indexed: {ids:?}"
            );
        });
    }
}
