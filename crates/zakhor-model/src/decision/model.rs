use gio::Cancellable;
use oxiri::Iri;
use std::sync::{Mutex, MutexGuard};
use tracker::SparqlConnection;
use tracker::prelude::{SparqlConnectionExtManual, SparqlCursorExtManual};
use zakhor_common::vocab;
use zakhor_storage::schema;
use zakhor_storage::sparql::{self as storage_sparql, Prefix};

/// Arguments for creating a new Decision directly (no Candidate/Proposed).
#[derive(Clone, Debug)]
pub struct CreateDecisionArgs {
    /// Free-form context description.
    pub context: String,
    /// The decision outcome.
    pub outcome: String,
    /// Considered alternatives.
    pub alternatives: Vec<String>,
    /// Rationale for the decision.
    pub rationale: String,
    /// URIs of entities/observations affected by this decision.
    pub affects: Vec<Iri<String>>,
    /// URIs of observations this decision derives from.
    pub derived_from: Vec<Iri<String>>,
    /// Optional URI of a superseded decision.
    pub supersedes: Option<Iri<String>>,
    /// Optional URIs of conflicting decisions.
    pub conflicts_with: Vec<Iri<String>>,
    /// Optional URIs of decisions this depends on.
    pub depends_on: Vec<Iri<String>>,
    /// Optional project URI this decision belongs to.
    pub project_uri: Option<Iri<String>>,
    /// Optional URI of the repository this decision belongs to.
    pub repository_uri: Option<Iri<String>>,
    /// Initial status: [`vocab::decision_status::PROPOSED`] or
    /// [`vocab::decision_status::ACCEPTED`].
    pub status: String,
}

/// Result of creating a Decision.
#[derive(Clone, Debug)]
pub struct CreateDecisionResult {
    pub decision_uri: Iri<String>,
    pub status: String,
    /// Per-repository decision number assigned during creation, when the
    /// decision belongs to a repository.
    pub number: Option<u32>,
    /// Set when the decision was created but its `supersedes` transition
    /// failed (e.g. the target has no `zakhor:decisionStatus`). The decision
    /// is already durable, so callers must surface this warning instead of
    /// reporting a failed write and inviting a retry that duplicates it.
    pub supersedes_warning: Option<String>,
}

/// Serialize repository numbering preparation and creation so legacy
/// backfill cannot race with a concurrent create for the same store.
static NUMBERING_LOCK: Mutex<()> = Mutex::new(());

/// Serialize the complete read/validate/update/verify status transition
/// sequence across all lifecycle paths, preventing false conflict reports
/// when a valid follow-up transition commits between update and verification.
static STATUS_TRANSITION_LOCK: Mutex<()> = Mutex::new(());

fn lock_numbering() -> Result<MutexGuard<'static, ()>, String> {
    NUMBERING_LOCK
        .lock()
        .map_err(|_| "decision numbering lock poisoned".to_string())
}

fn lock_status_transitions() -> Result<MutexGuard<'static, ()>, String> {
    STATUS_TRANSITION_LOCK
        .lock()
        .map_err(|_| "decision status transition lock poisoned".to_string())
}

/// Compose a decision's narrative fields into one indexable blob.
///
/// A decision stores its prose across several `zakhor:` predicates and carries
/// no `nie:plainTextContent`, so the search indexes need an explicit
/// projection. Delegates to [`zakhor_common::decision_text`] so the write path
/// and the index rebuild cannot drift apart.
pub fn decision_index_text(args: &CreateDecisionArgs) -> String {
    zakhor_common::decision_text::decision_index_text(
        &args.context,
        &args.outcome,
        &args.rationale,
        &args.alternatives,
    )
}

/// The direct Decision model.
///
/// Decisions are created directly with `proposed` or `accepted` status (no
/// Candidate state). They can be related via `supersedes`, `conflictsWith`,
/// and `dependsOn` edges. Lifecycle transitions are validated against the
/// vocabulary transition map. A supersede records the transition time in
/// `zakhor:tombstone`, which the background cleanup uses to enforce its
/// 30-day staleness window.
pub struct DecisionModel;

impl DecisionModel {
    /// Create a new Decision directly with `proposed` or `accepted` status.
    ///
    /// When `args.supersedes` names an existing decision, that decision's
    /// status transitions to `superseded` (the documented semantics for the
    /// `supersedes` edge). The new decision is inserted first, so a failed
    /// supersede leaves the new decision durable in the graph; the failure is
    /// reported in [`CreateDecisionResult::supersedes_warning`] rather than
    /// returned as an error, so callers do not retry and duplicate the write.
    ///
    /// Returns the decision URI, status, and an optional supersede warning.
    pub fn create(
        conn: &SparqlConnection,
        args: CreateDecisionArgs,
    ) -> Result<CreateDecisionResult, String> {
        Self::validate_create_status(&args.status)?;
        let decision_uri_string = tracker::functions::sparql_get_uuid_urn()
            .ok_or_else(|| "Failed to generate UUID".to_string())?
            .to_string();
        let decision_uri = Iri::parse(decision_uri_string)
            .map_err(|e| format!("Generated invalid decision URI: {e}"))?;

        let number = {
            let _numbering_guard = if args.repository_uri.is_some() {
                Some(lock_numbering()?)
            } else {
                None
            };
            if let Some(repository_uri) = &args.repository_uri {
                prepare_repository_numbering(conn, repository_uri)?;
            }
            let sparql = build_create_decision_sparql(&args, &decision_uri);
            conn.update(&sparql, None::<&Cancellable>)
                .map_err(|e| format!("Failed to create decision: {}", e))?;
            if args.repository_uri.is_some() {
                read_decision_number(conn, &decision_uri)?
            } else {
                None
            }
        };

        let mut supersedes_warning = None;
        if let Some(ref superseded) = args.supersedes
            && let Err(error) = Self::supersede_with_link(conn, superseded, Some(&decision_uri))
        {
            tracing::warn!(
                decision = %decision_uri.as_str(),
                target = %superseded.as_str(),
                %error,
                "decision created but supersede transition failed"
            );
            supersedes_warning = Some(error);
        }

        Ok(CreateDecisionResult {
            decision_uri,
            status: args.status,
            number,
            supersedes_warning,
        })
    }

    /// Validate the status accepted at create time: `proposed` or `accepted`.
    ///
    /// `active` is legacy-only; the one-time migration backfills it to
    /// `accepted`, after which `active` is rejected (the honest-status
    /// contract from #96).
    fn validate_create_status(status: &str) -> Result<(), String> {
        match status {
            vocab::decision_status::PROPOSED | vocab::decision_status::ACCEPTED => Ok(()),
            other => Err(format!(
                "invalid decision status: {other} (expected proposed or accepted)"
            )),
        }
    }

    /// Validate a lifecycle status transition.
    ///
    /// Transition map: proposed -> {accepted, rejected, superseded};
    /// accepted -> {superseded}; rejected and superseded terminal.
    pub fn validate_transition(current: &str, to: &str) -> Result<(), String> {
        if !vocab::decision_transition_allowed(current, to) {
            return Err(format!("invalid transition {current} -> {to}"));
        }
        Ok(())
    }

    /// Transition a decision's status to `to`, enforcing the transition map.
    ///
    /// The `superseded` path reuses [`DecisionModel::supersede`] so the
    /// tombstone semantics are preserved.
    pub fn transition_status(
        conn: &SparqlConnection,
        decision_uri: &Iri<String>,
        to: &str,
    ) -> Result<(), String> {
        if to == vocab::decision_status::SUPERSEDED {
            return Self::supersede(conn, decision_uri);
        }
        let _guard = lock_status_transitions()?;
        let current = Self::query_status(conn, decision_uri)?.ok_or_else(|| {
            format!(
                "cannot transition {}: no zakhor:decisionStatus found",
                decision_uri.as_str()
            )
        })?;
        Self::validate_transition(&current, to)?;
        Self::apply_conditional_transition(conn, decision_uri, &current, to, false, None)
    }

    /// Supersede an existing decision (set its status to `superseded`) and
    /// stamp the transition time into `zakhor:tombstone`.
    ///
    /// Idempotent: a decision that is already superseded keeps its original
    /// tombstone. Fails if the target has no `zakhor:decisionStatus` (i.e. it
    /// is not a decision in this store).
    pub fn supersede(conn: &SparqlConnection, decision_uri: &Iri<String>) -> Result<(), String> {
        let _guard = lock_status_transitions()?;
        Self::supersede_locked(conn, decision_uri, None)
    }

    /// Supersede `decision_uri` and, when supplied, record that
    /// `replacement_uri` supersedes it. The status transition and edge are
    /// written atomically, so a failed validation leaves no dangling edge.
    fn supersede_with_link(
        conn: &SparqlConnection,
        decision_uri: &Iri<String>,
        replacement_uri: Option<&Iri<String>>,
    ) -> Result<(), String> {
        let _guard = lock_status_transitions()?;
        Self::supersede_locked(conn, decision_uri, replacement_uri)
    }

    fn supersede_locked(
        conn: &SparqlConnection,
        decision_uri: &Iri<String>,
        replacement_uri: Option<&Iri<String>>,
    ) -> Result<(), String> {
        let current = Self::query_status(conn, decision_uri)?;
        match current.as_deref() {
            None => Err(format!(
                "cannot supersede {}: no zakhor:decisionStatus found (not a decision?)",
                decision_uri.as_str()
            )),
            Some(vocab::decision_status::SUPERSEDED) => {
                if let Some(replacement_uri) = replacement_uri {
                    Self::insert_supersedes_edge(conn, replacement_uri, decision_uri)?;
                }
                Ok(())
            }
            Some(current) => {
                Self::validate_transition(current, vocab::decision_status::SUPERSEDED)?;
                Self::apply_conditional_transition(
                    conn,
                    decision_uri,
                    current,
                    vocab::decision_status::SUPERSEDED,
                    true,
                    replacement_uri,
                )
            }
        }
    }

    fn insert_supersedes_edge(
        conn: &SparqlConnection,
        replacement_uri: &Iri<String>,
        superseded_uri: &Iri<String>,
    ) -> Result<(), String> {
        let sparql = format!(
            "{}INSERT DATA {{ <{}> <{}> <{}> . }}",
            storage_sparql::prefix_declarations(),
            replacement_uri.as_str(),
            vocab::supersedes_iri().as_str(),
            superseded_uri.as_str(),
        );
        conn.update(&sparql, None::<&Cancellable>)
            .map_err(|e| format!("Failed to record supersedes edge: {}", e))
    }

    /// Apply a status transition only when the decision still has the
    /// validated source status. The atomic `DELETE/INSERT/WHERE` prevents a
    /// concurrent writer from overwriting a terminal state. TinySparql does not
    /// report affected rows from `update`, so verify the result afterward and
    /// return a conflict error when the conditional write did not take effect.
    pub(super) fn apply_conditional_transition(
        conn: &SparqlConnection,
        decision_uri: &Iri<String>,
        expected_status: &str,
        target_status: &str,
        stamp_tombstone: bool,
        replacement_uri: Option<&Iri<String>>,
    ) -> Result<(), String> {
        let expected_lit = storage_sparql::escape_literal(expected_status);
        let target_lit = storage_sparql::escape_literal(target_status);
        let mut insert = if stamp_tombstone {
            format!(
                "<{}> <{}> {} ; <{}> ?superseded_at .",
                decision_uri.as_str(),
                vocab::decision_status_iri().as_str(),
                target_lit,
                vocab::tombstone_iri().as_str(),
            )
        } else {
            format!(
                "<{}> <{}> {} .",
                decision_uri.as_str(),
                vocab::decision_status_iri().as_str(),
                target_lit,
            )
        };
        if let Some(replacement_uri) = replacement_uri {
            insert.push_str(&format!(
                "\n <{}> <{}> <{}> .",
                replacement_uri.as_str(),
                vocab::supersedes_iri().as_str(),
                decision_uri.as_str(),
            ));
        }
        let where_clause = if stamp_tombstone {
            format!(
                "<{}> <{}> {} .\n BIND(NOW() AS ?superseded_at) .",
                decision_uri.as_str(),
                vocab::decision_status_iri().as_str(),
                expected_lit,
            )
        } else {
            format!(
                "<{}> <{}> {} .",
                decision_uri.as_str(),
                vocab::decision_status_iri().as_str(),
                expected_lit,
            )
        };
        let sparql = format!(
            "{}DELETE {{\n <{}> <{}> {} .\n}}\nINSERT {{\n {}\n}}\nWHERE {{\n {}\n}}",
            storage_sparql::prefix_declarations(),
            decision_uri.as_str(),
            vocab::decision_status_iri().as_str(),
            expected_lit,
            insert,
            where_clause,
        );
        conn.update(&sparql, None::<&Cancellable>)
            .map_err(|e| format!("Failed to transition decision status: {}", e))?;

        let actual = Self::query_status(conn, decision_uri)?;
        if actual.as_deref() == Some(target_status) {
            Ok(())
        } else {
            Err(format!(
                "status transition conflict: expected {expected_status} -> {target_status}, found {}",
                actual.as_deref().unwrap_or("<none>")
            ))
        }
    }

    /// Read a decision's current status, if it has one.
    fn query_status(
        conn: &SparqlConnection,
        decision_uri: &Iri<String>,
    ) -> Result<Option<String>, String> {
        let sparql = format!(
            "{}SELECT ?status WHERE {{ <{}> <{}> ?status . }}",
            storage_sparql::prefix_declarations(),
            decision_uri.as_str(),
            vocab::decision_status_iri().as_str(),
        );
        let cursor = conn
            .query(&sparql, None::<&Cancellable>)
            .map_err(|e| format!("SPARQL query failed: {}", e))?;
        let mut status = None;
        while cursor
            .next(None::<&Cancellable>)
            .map_err(|e| format!("Cursor error: {}", e))?
        {
            if let Some(s) = cursor.string(0) {
                status = Some(s.to_string());
                break;
            }
        }
        Ok(status)
    }

    /// Query decisions by status.
    pub fn query_by_status(
        conn: &SparqlConnection,
        status: &str,
        limit: u32,
    ) -> Result<Vec<Iri<String>>, String> {
        let status_lit = storage_sparql::escape_literal(status);
        let sparql = format!(
            "{}SELECT ?d WHERE {{ ?d rdf:type <{}> ; <{}> {} . }} LIMIT {}",
            storage_sparql::prefix_declarations(),
            schema::decision_iri().as_str(),
            vocab::decision_status_iri().as_str(),
            status_lit,
            limit,
        );
        let cursor = conn
            .query(&sparql, None::<&Cancellable>)
            .map_err(|e| format!("SPARQL query failed: {}", e))?;

        let mut results = Vec::new();
        while cursor
            .next(None::<&Cancellable>)
            .map_err(|e| format!("Cursor error: {}", e))?
        {
            if let Some(s) = cursor.string(0) {
                let iri = Iri::parse(s.to_string())
                    .map_err(|e| format!("Invalid decision URI returned from query: {e}"))?;
                results.push(iri);
            }
        }
        Ok(results)
    }
}

/// Build SPARQL for creating a new Decision.
///
/// Unnumbered decisions use a plain `INSERT DATA`. Decisions attached to a
/// repository reserve the next number and insert the decision in one atomic
/// `DELETE/INSERT/WHERE` update, so the counter and decision cannot diverge.
pub(crate) fn build_create_decision_sparql(
    args: &CreateDecisionArgs,
    decision_uri: &Iri<String>,
) -> String {
    let mut sparql = String::with_capacity(2048);
    sparql.push_str(&storage_sparql::prefix_declarations());

    if let Some(repo) = &args.repository_uri {
        let repo = repo.as_str();
        let counter_iri = vocab::repository_next_decision_number_iri().as_str();
        sparql.push_str(&format!(
            "DELETE {{\n  <{}> <{}> ?old_number .\n}}\nINSERT {{\n  <{}> <{}> ?next_number .\n",
            repo, counter_iri, repo, counter_iri,
        ));
        push_decision_triples(&mut sparql, args, decision_uri, Some("?next_number"));
        sparql.push_str(&format!(
            "}}\nWHERE {{\n  <{}> <{}> ?old_number .\n  BIND(?old_number + 1 AS ?next_number) .\n}}\n",
            repo, counter_iri,
        ));
        return sparql;
    }

    sparql.push_str("INSERT DATA {\n");
    push_decision_triples(&mut sparql, args, decision_uri, None);
    sparql.push_str("}\n");
    sparql
}

/// Append the decision's triples for use inside an INSERT template.
fn push_decision_triples(
    sparql: &mut String,
    args: &CreateDecisionArgs,
    decision_uri: &Iri<String>,
    number_term: Option<&str>,
) {
    // Decision node with type and status
    let context_lit = storage_sparql::escape_literal(&args.context);
    let outcome_lit = storage_sparql::escape_literal(&args.outcome);
    let rationale_lit = storage_sparql::escape_literal(&args.rationale);
    let status_lit = storage_sparql::escape_literal(&args.status);

    sparql.push_str(&format!(
        "  <{}> rdf:type <{}> ;\n              <{}> {} ;\n              <{}> {} ;\n              <{}> {} ;\n              <{}> {} .\n",
        decision_uri.as_str(),
        schema::decision_iri().as_str(),
        schema::decision_context_iri().as_str(), context_lit,
        schema::decision_outcome_iri().as_str(), outcome_lit,
        schema::decision_rationale_iri().as_str(), rationale_lit,
        vocab::decision_status_iri().as_str(), status_lit,
    ));

    // Per-repository decision number, bound by the atomic counter update.
    if let Some(number_term) = number_term {
        sparql.push_str(&format!(
            "  <{}> <{}> {} .\n",
            decision_uri.as_str(),
            vocab::decision_number_iri().as_str(),
            number_term,
        ));
    }

    // Alternatives
    for alt in &args.alternatives {
        let alt_lit = storage_sparql::escape_literal(alt);
        sparql.push_str(&format!(
            "  <{}> <{}> {} .\n",
            decision_uri,
            schema::decision_alternative_iri().as_str(),
            alt_lit,
        ));
    }

    // Affects edges
    for aff in &args.affects {
        sparql.push_str(&format!(
            "  <{}> <{}> <{}> .\n",
            decision_uri.as_str(),
            schema::provenance_graph_iri().as_str(),
            aff.as_str(),
        ));
    }

    // prov:wasDerivedFrom
    for df in &args.derived_from {
        sparql.push_str(&format!(
            "  <{}> <{}> <{}> .\n",
            decision_uri.as_str(),
            Prefix::PROV_WAS_DERIVED_FROM,
            df.as_str(),
        ));
    }

    // Conflicts with
    for cw in &args.conflicts_with {
        sparql.push_str(&format!(
            "  <{}> <{}> <{}> .\n",
            decision_uri.as_str(),
            vocab::conflicts_with_iri().as_str(),
            cw.as_str(),
        ));
    }

    // Depends on
    for dpo in &args.depends_on {
        sparql.push_str(&format!(
            "  <{}> <{}> <{}> .\n",
            decision_uri.as_str(),
            vocab::depends_on_iri().as_str(),
            dpo.as_str(),
        ));
    }

    // Project association
    if let Some(ref project) = args.project_uri {
        sparql.push_str(&format!(
            "  <{}> <{}> <{}> .\n",
            decision_uri.as_str(),
            vocab::belongs_to_project_iri().as_str(),
            project.as_str(),
        ));
    }

    // Repository association
    if let Some(ref repo) = args.repository_uri {
        sparql.push_str(&format!(
            "  <{}> <{}> <{}> .\n",
            decision_uri.as_str(),
            vocab::belongs_to_repository_iri().as_str(),
            repo.as_str(),
        ));
    }
}

/// Prepare a repository for numbering: ensure its counter exists, give every
/// legacy unnumbered decision a number, and make the counter at least as high
/// as the highest existing decision number.
fn prepare_repository_numbering(
    conn: &SparqlConnection,
    repository_uri: &Iri<String>,
) -> Result<(), String> {
    ensure_repository_counter(conn, repository_uri)?;
    let repo = repository_uri.as_str();
    let unnumbered = query_unnumbered_repository_decisions(conn, repo)?;
    let counter = read_repository_counter(conn, repo)?;
    let max_existing = max_repository_decision_number(conn, repo)?;
    let start = counter.max(max_existing);
    if start != counter {
        set_repository_counter(conn, repo, start)?;
    }
    for decision_uri in unnumbered {
        assign_number_to_existing_decision(conn, repo, &decision_uri)?;
    }
    Ok(())
}

/// Ensure the repository has a counter triple before the atomic decision
/// creation increments it. `FILTER NOT EXISTS` keeps initialization idempotent
/// when concurrent callers race to create the first decision.
fn ensure_repository_counter(
    conn: &SparqlConnection,
    repository_uri: &Iri<String>,
) -> Result<(), String> {
    let repo = repository_uri.as_str();
    let counter_iri = vocab::repository_next_decision_number_iri().as_str();
    let sparql = format!(
        "{}INSERT {{ <{}> <{}> 0 . }} WHERE {{ FILTER NOT EXISTS {{ <{}> <{}> ?existing . }} }}",
        storage_sparql::prefix_declarations(),
        repo,
        counter_iri,
        repo,
        counter_iri,
    );
    conn.update(&sparql, None::<&Cancellable>)
        .map_err(|e| format!("Failed to initialize repository decision counter: {}", e))
}

fn query_unnumbered_repository_decisions(
    conn: &SparqlConnection,
    repo: &str,
) -> Result<Vec<String>, String> {
    let sparql = format!(
        "{}SELECT ?decision ?added WHERE {{\n  ?decision rdf:type <{}> ;\n            <{}> <{}> .\n  FILTER NOT EXISTS {{ ?decision <{}> ?existing . }}\n  OPTIONAL {{ ?decision nrl:added ?added . }}\n}}\nORDER BY ?added ?decision",
        storage_sparql::prefix_declarations(),
        schema::decision_iri().as_str(),
        vocab::belongs_to_repository_iri().as_str(),
        repo,
        vocab::decision_number_iri().as_str(),
    );
    let cursor = conn
        .query(&sparql, None::<&Cancellable>)
        .map_err(|e| format!("Unnumbered decision query failed: {}", e))?;
    let mut decisions = Vec::new();
    while cursor
        .next(None::<&Cancellable>)
        .map_err(|e| format!("Unnumbered decision cursor error: {}", e))?
    {
        if let Some(uri) = cursor.string(0) {
            decisions.push(uri.to_string());
        }
    }
    Ok(decisions)
}

fn read_repository_counter(conn: &SparqlConnection, repo: &str) -> Result<u64, String> {
    let sparql = format!(
        "{}SELECT ?n WHERE {{ <{}> <{}> ?n . }}",
        storage_sparql::prefix_declarations(),
        repo,
        vocab::repository_next_decision_number_iri().as_str(),
    );
    let cursor = conn
        .query(&sparql, None::<&Cancellable>)
        .map_err(|e| format!("Repository counter query failed: {}", e))?;
    let mut value = 0;
    while cursor
        .next(None::<&Cancellable>)
        .map_err(|e| format!("Repository counter cursor error: {}", e))?
    {
        value = cursor.integer(0).max(0) as u64;
    }
    Ok(value)
}

fn max_repository_decision_number(conn: &SparqlConnection, repo: &str) -> Result<u64, String> {
    let sparql = format!(
        "{}SELECT ?n WHERE {{\n  ?decision rdf:type <{}> ;\n            <{}> <{}> ;\n            <{}> ?n .\n}}",
        storage_sparql::prefix_declarations(),
        schema::decision_iri().as_str(),
        vocab::belongs_to_repository_iri().as_str(),
        repo,
        vocab::decision_number_iri().as_str(),
    );
    let cursor = conn
        .query(&sparql, None::<&Cancellable>)
        .map_err(|e| format!("Existing decision numbers query failed: {}", e))?;
    let mut max = 0;
    while cursor
        .next(None::<&Cancellable>)
        .map_err(|e| format!("Existing decision numbers cursor error: {}", e))?
    {
        let number = cursor.integer(0).max(0) as u64;
        if number > max {
            max = number;
        }
    }
    Ok(max)
}

fn set_repository_counter(conn: &SparqlConnection, repo: &str, value: u64) -> Result<(), String> {
    let counter_iri = vocab::repository_next_decision_number_iri().as_str();
    let sparql = format!(
        "{}DELETE {{ <{}> <{}> ?old . }}\nINSERT {{ <{}> <{}> {} . }}\nWHERE {{ <{}> <{}> ?old . }}",
        storage_sparql::prefix_declarations(),
        repo,
        counter_iri,
        repo,
        counter_iri,
        value,
        repo,
        counter_iri,
    );
    conn.update(&sparql, None::<&Cancellable>)
        .map_err(|e| format!("Failed to initialize repository counter value: {}", e))
}

fn assign_number_to_existing_decision(
    conn: &SparqlConnection,
    repo: &str,
    decision_uri: &str,
) -> Result<(), String> {
    let counter_iri = vocab::repository_next_decision_number_iri().as_str();
    let number_iri = vocab::decision_number_iri().as_str();
    let sparql = format!(
        "{}DELETE {{ <{}> <{}> ?old . }}\nINSERT {{ <{}> <{}> ?next . <{}> <{}> ?next . }}\nWHERE {{\n  <{}> <{}> ?old .\n  <{}> rdf:type <{}> ; <{}> <{}> .\n  FILTER NOT EXISTS {{ <{}> <{}> ?existing . }}\n  BIND(?old + 1 AS ?next) .\n}}",
        storage_sparql::prefix_declarations(),
        repo,
        counter_iri,
        repo,
        counter_iri,
        decision_uri,
        number_iri,
        repo,
        counter_iri,
        decision_uri,
        schema::decision_iri().as_str(),
        vocab::belongs_to_repository_iri().as_str(),
        repo,
        decision_uri,
        number_iri,
    );
    conn.update(&sparql, None::<&Cancellable>)
        .map_err(|e| format!("Failed to backfill decision number: {}", e))
}

fn read_decision_number(
    conn: &SparqlConnection,
    decision_uri: &Iri<String>,
) -> Result<Option<u32>, String> {
    let sparql = format!(
        "{}SELECT ?n WHERE {{ <{}> <{}> ?n . }}",
        storage_sparql::prefix_declarations(),
        decision_uri.as_str(),
        vocab::decision_number_iri().as_str(),
    );
    let cursor = conn
        .query(&sparql, None::<&Cancellable>)
        .map_err(|e| format!("Assigned decision number query failed: {}", e))?;
    let mut number = None;
    while cursor
        .next(None::<&Cancellable>)
        .map_err(|e| format!("Assigned decision number cursor error: {}", e))?
    {
        if number.is_none() {
            let raw = cursor.integer(0).max(0) as u64;
            number = u32::try_from(raw).ok();
        }
    }
    Ok(number)
}
