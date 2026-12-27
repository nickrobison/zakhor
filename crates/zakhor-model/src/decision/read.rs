//! Read surface for the Decision model (#116).
//!
//! [`DecisionModel::get`] fetches the full graph neighborhood of one decision
//! (narrative fields, status, number, project/repository links, supersede
//! chain and related links) and [`DecisionModel::list`] is the single list
//! implementation shared by MCP, REST, and the UI, so the three surfaces
//! cannot drift apart.

use gio::Cancellable;
use oxiri::Iri;
use tracker::SparqlConnection;
use tracker::prelude::SparqlCursorExtManual;
use zakhor_common::vocab;
use zakhor_storage::sparql::{escape_literal, prefix_declarations};

use super::model::DecisionModel;

/// rdf:type IRI for the type-check branch of the properties query.
const RDF_TYPE: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";

/// Tracker-maintained creation timestamp (`nrl:added`) IRI.
const NRL_ADDED: &str = "http://tracker.api.gnome.org/ontology/v3/nrl#added";

/// Upper bound on the page size of [`DecisionModel::list`] when the caller
/// does not apply its own (REST clamps to 100, MCP to the same).
const MAX_LIST_LIMIT: u32 = 1000;

/// Filters, search text, and pagination for [`DecisionModel::list`].
///
/// Every field is optional except pagination; `status` and `sort` must be
/// validated with [`validate_list_status`] / [`validate_list_sort`] before
/// construction (REST and MCP callers turn invalid values into 400s).
#[derive(Clone, Debug, Default)]
pub struct DecisionListArgs {
    pub repository_uri: Option<String>,
    pub project_uri: Option<String>,
    pub status: Option<String>,
    /// Substring filter over the decision outcome.
    pub q: Option<String>,
    /// `created` (newest first) or `modified` (most recently touched first).
    pub sort: Option<String>,
    pub limit: u32,
    pub offset: u32,
}

/// One row of [`DecisionModel::list`].
#[derive(Clone, Debug)]
pub struct DecisionListItem {
    pub id: String,
    /// The decision outcome; also the display title.
    pub outcome: String,
    pub status: String,
    pub number: Option<u32>,
    pub created: Option<String>,
    pub repository_uri: Option<String>,
    pub project_uri: Option<String>,
}

/// Result page of [`DecisionModel::list`].
#[derive(Clone, Debug)]
pub struct DecisionListPage {
    pub decisions: Vec<DecisionListItem>,
    /// Total number of decisions matching the filters, ignoring pagination.
    pub total: usize,
}

/// The full read view of one decision.
#[derive(Clone, Debug, Default)]
pub struct DecisionSnapshot {
    pub id: String,
    pub context: String,
    pub outcome: String,
    pub rationale: String,
    pub alternatives: Vec<String>,
    pub status: String,
    pub number: Option<u32>,
    /// Tracker-maintained creation timestamp (`nrl:added`).
    pub created: Option<String>,
    pub project_uri: Option<String>,
    pub repository_uri: Option<String>,
    /// Decisions this one supersedes (outgoing edges).
    pub supersedes: Vec<String>,
    /// Decisions superseding this one (incoming edges).
    pub superseded_by: Vec<String>,
    pub conflicts_with: Vec<String>,
    pub depends_on: Vec<String>,
    pub affects: Vec<String>,
    pub derived_from: Vec<String>,
}

/// Sort keys backed by stored data. Tracker auto-maintains `nrl:added`
/// (creation time) and `nrl:modified` (modification counter), so both
/// orderings are real. `referenced`/`confidence` were previously accepted but
/// ignored; they are rejected instead (#96).
pub const LIST_SORTS: [&str; 2] = ["created", "modified"];

/// Validate the `status` filter of [`DecisionModel::list`].
pub fn validate_list_status(status: Option<&str>) -> Result<Option<String>, String> {
    match status {
        None => Ok(None),
        Some(s) if vocab::is_valid_decision_status(s) => Ok(Some(s.to_string())),
        Some(other) => Err(format!("invalid status: {other}")),
    }
}

/// Validate the `sort` key of [`DecisionModel::list`].
pub fn validate_list_sort(sort: Option<&str>) -> Result<Option<String>, String> {
    match sort {
        None => Ok(None),
        Some(s) if LIST_SORTS.contains(&s) => Ok(Some(s.to_string())),
        Some(other) => Err(format!("invalid sort: {other}")),
    }
}

impl DecisionModel {
    /// List decisions with optional repository/project scope, status filter,
    /// outcome substring search, and sort; returning one page plus the total.
    ///
    /// A store whose ontology is still loading surfaces Tracker's
    /// "Unknown class/property" error as `Err`, which callers translate into
    /// an empty result — the graph genuinely has no decisions yet.
    pub fn list(
        conn: &SparqlConnection,
        args: &DecisionListArgs,
    ) -> Result<DecisionListPage, String> {
        let total = Self::list_count(conn, args)?;
        validate_list_status(args.status.as_deref())?;
        validate_list_sort(args.sort.as_deref())?;
        let sparql = build_list_query(&DecisionListArgs {
            limit: args.limit.clamp(1, MAX_LIST_LIMIT),
            ..args.clone()
        });
        let cursor = conn
            .query(&sparql, None::<&Cancellable>)
            .map_err(|e| format!("SPARQL data error: {e}"))?;

        let mut decisions = Vec::new();
        while cursor
            .next(None::<&Cancellable>)
            .map_err(|e| format!("Cursor error: {e}"))?
        {
            let id = cursor.string(0).map(|s| s.to_string()).unwrap_or_default();
            let outcome = cursor.string(1).map(|s| s.to_string()).unwrap_or_default();
            let status = cursor.string(2).map(|s| s.to_string()).unwrap_or_default();
            let number = if cursor.is_bound(3) {
                Some(cursor.integer(3).max(0) as u32)
            } else {
                None
            };
            let created = cursor.string(4).map(|s| s.to_string());
            let repository_uri = cursor.string(5).map(|s| s.to_string());
            decisions.push(DecisionListItem {
                id,
                outcome,
                status,
                number,
                created,
                repository_uri,
                project_uri: None,
            });
        }

        Ok(DecisionListPage { decisions, total })
    }

    /// Fetch the full graph neighborhood of one decision.
    ///
    /// `None` when the URI does not carry `rdf:type zakhor:Decision` — the
    /// caller decides whether that is a 400 or a 404.
    pub fn get(
        conn: &SparqlConnection,
        decision_uri: &Iri<String>,
    ) -> Result<Option<DecisionSnapshot>, String> {
        let sparql = format!(
            "{}SELECT ?p ?o WHERE {{ <{}> ?p ?o . }}",
            prefix_declarations(),
            decision_uri.as_str(),
        );
        let cursor = conn
            .query(&sparql, None::<&Cancellable>)
            .map_err(|e| format!("SPARQL error: {e}"))?;

        let mut snapshot = DecisionSnapshot {
            id: decision_uri.to_string(),
            ..DecisionSnapshot::default()
        };
        let mut found_decision = false;

        while cursor
            .next(None::<&Cancellable>)
            .map_err(|e| format!("Cursor error: {e}"))?
        {
            let p = cursor.string(0).map(|s| s.to_string()).unwrap_or_default();
            let o = cursor.string(1).map(|s| s.to_string()).unwrap_or_default();

            match p.as_str() {
                p if p == RDF_TYPE && o == vocab::decision_iri().as_str() => found_decision = true,
                p if p == vocab::decision_status_iri().as_str() => snapshot.status = o,
                p if p == vocab::decision_outcome_iri().as_str() => snapshot.outcome = o,
                p if p == vocab::decision_context_iri().as_str() => snapshot.context = o,
                p if p == vocab::decision_rationale_iri().as_str() => snapshot.rationale = o,
                p if p == vocab::decision_alternative_iri().as_str() => {
                    snapshot.alternatives.push(o)
                }
                p if p == vocab::supersedes_iri().as_str() => snapshot.supersedes.push(o),
                p if p == vocab::conflicts_with_iri().as_str() => snapshot.conflicts_with.push(o),
                p if p == vocab::depends_on_iri().as_str() => snapshot.depends_on.push(o),
                p if p == vocab::belongs_to_project_iri().as_str() => {
                    snapshot.project_uri = Some(o)
                }
                p if p == vocab::belongs_to_repository_iri().as_str() => {
                    snapshot.repository_uri = Some(o)
                }
                p if p == vocab::provenance_graph_iri().as_str() => snapshot.affects.push(o),
                p if p == zakhor_storage::sparql::Prefix::PROV_WAS_DERIVED_FROM => {
                    snapshot.derived_from.push(o)
                }
                p if p == NRL_ADDED => snapshot.created = Some(o),
                _ => {}
            }
        }

        if !found_decision {
            return Ok(None);
        }

        // Multi-valued rows come back in index order, which is not stable
        // across Tracker's maintenance; sort for deterministic responses.
        snapshot.alternatives.sort();
        snapshot.number = Self::query_number(conn, decision_uri)?;
        snapshot.superseded_by = Self::query_superseded_by(conn, decision_uri)?;
        Ok(Some(snapshot))
    }

    /// Resolve a decision by repository + per-repository number — the
    /// `ADR-0007`-style human code.
    ///
    /// `None` when no decision in that repository carries `number`.
    pub fn resolve_by_number(
        conn: &SparqlConnection,
        repository_uri: &str,
        number: u32,
    ) -> Result<Option<Iri<String>>, String> {
        let sparql = format!(
            "{prefixes}SELECT ?id WHERE {{\n  ?id <{repo}> <{repository_uri}> .\n  ?id <{num}> ?n .\n  FILTER(?n = {number})\n}}\nLIMIT 1",
            prefixes = prefix_declarations(),
            repo = vocab::belongs_to_repository_iri().as_str(),
            num = vocab::decision_number_iri().as_str(),
            repository_uri = repository_uri,
            number = number,
        );
        let cursor = conn
            .query(&sparql, None::<&Cancellable>)
            .map_err(|e| format!("SPARQL error: {e}"))?;
        if cursor
            .next(None::<&Cancellable>)
            .map_err(|e| format!("Cursor error: {e}"))?
        {
            cursor
                .string(0)
                .map(|s| Iri::parse(s.to_string()))
                .transpose()
                .map_err(|e| format!("stored decision URI is not well-formed: {e}"))
        } else {
            Ok(None)
        }
    }

    /// Read the per-repository decision number, if any.
    fn query_number(
        conn: &SparqlConnection,
        decision_uri: &Iri<String>,
    ) -> Result<Option<u32>, String> {
        let sparql = format!(
            "{}SELECT ?n WHERE {{ <{}> <{}> ?n . }}",
            prefix_declarations(),
            decision_uri.as_str(),
            vocab::decision_number_iri().as_str(),
        );
        let cursor = conn
            .query(&sparql, None::<&Cancellable>)
            .map_err(|e| format!("SPARQL error: {e}"))?;
        if cursor
            .next(None::<&Cancellable>)
            .map_err(|e| format!("Cursor error: {e}"))?
        {
            Ok(Some(cursor.integer(0).max(0) as u32))
        } else {
            Ok(None)
        }
    }

    /// Decisions superseding this one (incoming `supersedes` edges).
    fn query_superseded_by(
        conn: &SparqlConnection,
        decision_uri: &Iri<String>,
    ) -> Result<Vec<String>, String> {
        let sparql = format!(
            "{}SELECT ?s WHERE {{ ?s <{}> <{}> . }}",
            prefix_declarations(),
            vocab::supersedes_iri().as_str(),
            decision_uri.as_str(),
        );
        let cursor = conn
            .query(&sparql, None::<&Cancellable>)
            .map_err(|e| format!("SPARQL error: {e}"))?;
        let mut superseded_by = Vec::new();
        while cursor
            .next(None::<&Cancellable>)
            .map_err(|e| format!("Cursor error: {e}"))?
        {
            if let Some(s) = cursor.string(0) {
                superseded_by.push(s.to_string());
            }
        }
        Ok(superseded_by)
    }

    /// Total count of decisions matching the list filters, ignoring pagination.
    fn list_count(conn: &SparqlConnection, args: &DecisionListArgs) -> Result<usize, String> {
        let sparql = format!(
            "{prefixes}SELECT (COUNT(?id) AS ?total)\nWHERE {{\n  ?id rdf:type zakhor:Decision .\n{scope}{outcomes}{filters}}}",
            prefixes = prefix_declarations(),
            scope = scope_patterns(args),
            outcomes = "  OPTIONAL { ?id zakhor:decisionOutcome ?outcome . }\n",
            filters = filter_clauses(args),
        );
        let cursor = conn
            .query(&sparql, None::<&Cancellable>)
            .map_err(|e| format!("SPARQL count error: {e}"))?;
        if cursor
            .next(None::<&Cancellable>)
            .map_err(|e| format!("Cursor error: {e}"))?
        {
            Ok(cursor.integer(0).max(0) as usize)
        } else {
            Ok(0)
        }
    }
}

/// WHERE fragment scoping the query to a repository and/or project.
///
/// Scoped patterns are required triples (an empty graph part then yields no
/// rows, which is the honest result); unscoped scope bindings must not appear.
fn scope_patterns(args: &DecisionListArgs) -> String {
    let mut patterns = String::new();
    if let Some(repo) = args.repository_uri.as_deref() {
        patterns.push_str(&format!(
            "  ?id <{}> <{repo}> .\n",
            vocab::belongs_to_repository_iri().as_str(),
        ));
    }
    if let Some(project) = args.project_uri.as_deref() {
        patterns.push_str(&format!(
            "  ?id <{}> <{project}> .\n",
            vocab::belongs_to_project_iri().as_str(),
        ));
    }
    patterns
}

/// WHERE fragment for the text and status filters.
///
/// With a status filter the triple pattern is required so the filter compares
/// a bound value; without one no status binding is needed for counting.
fn filter_clauses(args: &DecisionListArgs) -> String {
    let mut filters = String::new();
    if let Some(pattern) = args.status.as_deref() {
        filters.push_str(&format!(
            "  ?id <{}> {} .\n",
            vocab::decision_status_iri().as_str(),
            escape_literal(pattern),
        ));
    }
    if let Some(q) = args.q.as_deref().filter(|value| !value.is_empty()) {
        let safe = q.replace('\'', "\\'");
        filters.push_str(&format!(
            "  FILTER(CONTAINS(LCASE(?outcome), LCASE('{safe}')))\n",
        ));
    }
    filters
}

/// The full list data query: optional outcome/status/number/added/modified
/// bindings plus the scope patterns, ordered, and paginated.
///
/// `?outcome` must stay bound when `q` is set: it is both the returned title
/// and the variable the filter compares against. `?id` breaks ordering ties
/// so offset pagination is stable when two decisions share a timestamp.
fn build_list_query(args: &DecisionListArgs) -> String {
    // The status binding is only needed for display when there is no filter;
    // a filter supplies it as a required triple already.
    let status_binding = if args.status.is_some() {
        String::new()
    } else {
        format!(
            "  OPTIONAL {{ ?id <{}> ?status . }}\n",
            vocab::decision_status_iri().as_str()
        )
    };
    let outcome_binding = format!(
        "  OPTIONAL {{ ?id <{}> ?outcome . }}\n",
        vocab::decision_outcome_iri().as_str()
    );

    let order_clause = match args.sort.as_deref() {
        Some("modified") => "ORDER BY DESC(?modified) ?id",
        _ => "ORDER BY DESC(?added) ?id",
    };

    format!(
        "{prefixes}SELECT ?id ?outcome ?status ?number ?added ?repository\n\
WHERE {{\n\
  ?id rdf:type zakhor:Decision .\n\
{scope}{q_binding}{status_binding}\
  OPTIONAL {{ ?id <{number}> ?number . }}\n\
  OPTIONAL {{ ?id nrl:added ?added . }}\n\
  OPTIONAL {{ ?id nrl:modified ?modified . }}\n\
  OPTIONAL {{ ?id <{repo_iri}> ?repository . }}\n\
{filters}}}\n\
{order}\n\
LIMIT {limit} OFFSET {offset}",
        prefixes = prefix_declarations(),
        scope = scope_patterns(args),
        q_binding = outcome_binding,
        status_binding = status_binding,
        number = vocab::decision_number_iri().as_str(),
        repo_iri = vocab::belongs_to_repository_iri().as_str(),
        filters = filter_clauses(args),
        order = order_clause,
        limit = args.limit,
        offset = args.offset,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tracker needs a real store on disk; the same harness the semantics
    /// tests use, so query behaviour cannot drift from the write path.
    fn test_store(tag: &str) -> tracker::SparqlConnection {
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "zakhor-decision-read-{tag}-{}-{}",
            std::process::id(),
            N.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&path);
        zakhor_storage::tracker_db::init_db(
            path.to_str().expect("utf-8 temp path"),
            &zakhor_common::config::extraction_defaults::default_relation_labels(),
        )
        .expect("init test db")
    }

    fn create_decision(
        conn: &tracker::SparqlConnection,
        outcome: &str,
        repository_uri: Option<&str>,
    ) -> Iri<String> {
        use crate::decision::CreateDecisionArgs;
        let args = CreateDecisionArgs {
            context: "Ctx".into(),
            outcome: outcome.into(),
            alternatives: vec!["Alt A".into(), "Alt B".into()],
            rationale: "Rat".into(),
            affects: vec![],
            derived_from: vec![],
            supersedes: None,
            conflicts_with: vec![],
            depends_on: vec![],
            project_uri: None,
            repository_uri: repository_uri.map(|s| Iri::parse(s.to_owned()).unwrap()),
            status: "proposed".into(),
            number: repository_uri.map(|_| 1),
        };
        DecisionModel::create(conn, args)
            .expect("create")
            .decision_uri
    }

    #[test]
    fn validate_list_status_rejects_unknown_and_legacy() {
        assert_eq!(validate_list_status(None).unwrap(), None);
        for status in ["proposed", "accepted", "rejected", "superseded"] {
            assert_eq!(
                validate_list_status(Some(status)).unwrap(),
                Some(status.to_string())
            );
        }
        // Legacy `active` is backfilled to `accepted` by the migration and
        // then rejected, matching the honest-status contract (#96).
        assert!(validate_list_status(Some("active")).is_err());
        assert!(validate_list_status(Some("archived")).is_err());
    }

    #[test]
    fn validate_list_sort_accepts_only_backed_keys() {
        assert_eq!(validate_list_sort(None).unwrap(), None);
        assert_eq!(
            validate_list_sort(Some("created")).unwrap(),
            Some("created".to_string())
        );
        assert_eq!(
            validate_list_sort(Some("modified")).unwrap(),
            Some("modified".to_string())
        );
        assert!(validate_list_sort(Some("referenced")).is_err());
        assert!(validate_list_sort(Some("confidence")).is_err());
    }

    #[test]
    fn scope_patterns_require_bound_triples() {
        let mut args = DecisionListArgs::default();
        assert_eq!(scope_patterns(&args), "");
        args.repository_uri = Some("http://zakhor/ns/repository/r".into());
        let scoped = scope_patterns(&args);
        assert!(scoped.contains(
            "?id <http://zakhor/ns/belongsToRepository> <http://zakhor/ns/repository/r> ."
        ));
        args.project_uri = Some("http://zakhor/ns/project/p".into());
        let both = scope_patterns(&args);
        assert!(
            both.contains("?id <http://zakhor/ns/belongsToProject> <http://zakhor/ns/project/p> .")
        );
    }

    #[test]
    fn filter_clauses_bind_status_and_escape_quotes() {
        let args = DecisionListArgs {
            status: Some("superseded".into()),
            q: Some("it's".into()),
            ..DecisionListArgs::default()
        };
        let filters = filter_clauses(&args);
        assert!(filters.contains("?id <http://zakhor/ns/decisionStatus> \"superseded\" ."));
        assert!(filters.contains("it\\'s"));
    }

    #[test]
    fn build_list_query_shapes_pagination_and_scope() {
        let args = DecisionListArgs {
            repository_uri: Some("http://zakhor/ns/repository/r".into()),
            status: Some("proposed".into()),
            sort: Some("modified".into()),
            limit: 10,
            offset: 5,
            ..DecisionListArgs::default()
        };
        let q = build_list_query(&args);
        assert!(q.contains("SELECT ?id ?outcome ?status ?number ?added ?repository"));
        assert!(q.contains("LIMIT 10 OFFSET 5"));
        assert!(q.contains("ORDER BY DESC(?modified) ?id"));
        assert!(q.contains(
            "?id <http://zakhor/ns/belongsToRepository> <http://zakhor/ns/repository/r> ."
        ));
        // The status filter is a required triple; no second OPTIONAL binding.
        assert!(q.contains("?id <http://zakhor/ns/decisionStatus> \"proposed\" ."));
        assert!(!q.contains("OPTIONAL { ?id <http://zakhor/ns/decisionStatus>"));
        // The repository binding is returned for code derivation.
        assert!(
            q.contains("OPTIONAL { ?id <http://zakhor/ns/belongsToRepository> ?repository . }")
        );
    }

    #[test]
    fn build_list_query_defaults_to_created_ordering() {
        let q = build_list_query(&DecisionListArgs::default());
        assert!(q.contains("ORDER BY DESC(?added) ?id"));
        // The builder itself trusts the caller for the limit; the list entry
        // point clamps it, so the default view is one-based not zero.
        assert!(q.contains("LIMIT 0 OFFSET 0"));
        assert!(!q.contains("?id <http://zakhor/ns/belongsToRepository> <"));
    }

    #[test]
    fn list_clamps_an_unset_limit_to_at_least_one() {
        let conn = test_store("list-clamp");
        create_decision(&conn, "clamped", None);

        let page = DecisionModel::list(&conn, &DecisionListArgs::default())
            .expect("list with default args");
        assert_eq!(page.decisions.len(), 1, "a zero limit must read as one");
        assert_eq!(page.total, 1);
    }
}
