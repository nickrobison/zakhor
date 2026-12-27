use gio::Cancellable;
use oxiri::Iri;
use tracker::SparqlConnection;
use tracker::prelude::{SparqlConnectionExtManual, SparqlCursorExtManual};
use zakhor_common::vocab;
use zakhor_storage::schema;
use zakhor_storage::sparql::{self as storage_sparql, Prefix};

/// `xsd:integer` IRI for typed numeric literals in generated SPARQL.
const XSD_INTEGER: &str = "http://www.w3.org/2001/XMLSchema#integer";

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
    /// Per-repository decision number, assigned by the service layer when
    /// `repository_uri` is present.
    pub number: Option<u32>,
}

/// Result of creating a Decision.
#[derive(Clone, Debug)]
pub struct CreateDecisionResult {
    pub decision_uri: Iri<String>,
    pub status: String,
    /// Set when the decision was created but its `supersedes` transition
    /// failed (e.g. the target has no `zakhor:decisionStatus`). The decision
    /// is already durable, so callers must surface this warning instead of
    /// reporting a failed write and inviting a retry that duplicates it.
    pub supersedes_warning: Option<String>,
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
/// Decisions are created directly with `active` status (no Candidate/Proposed
/// states). They can be related via `supersedes`, `conflictsWith`, and
/// `dependsOn` edges. Status transitions: active -> superseded (when a newer
/// Decision supersedes this one). A supersede records the transition time in
/// `zakhor:tombstone`, which the background cleanup uses to enforce its
/// 30-day staleness window.
pub struct DecisionModel;

impl DecisionModel {
    /// Create a new Decision directly with `active` status.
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

        let sparql = build_create_decision_sparql(&args, &decision_uri);
        conn.update(&sparql, None::<&Cancellable>)
            .map_err(|e| format!("Failed to create decision: {}", e))?;

        let mut supersedes_warning = None;
        if let Some(ref superseded) = args.supersedes
            && let Err(error) = Self::supersede(conn, superseded)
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
        let current = Self::query_status(conn, decision_uri)?.ok_or_else(|| {
            format!(
                "cannot transition {}: no zakhor:decisionStatus found",
                decision_uri.as_str()
            )
        })?;
        Self::validate_transition(&current, to)?;
        let sparql = format!(
            "{}DELETE {{\n <{}> <{}> ?old_status .\n}}\nINSERT {{\n <{}> <{}> {} .\n}}\nWHERE {{\n <{}> <{}> ?old_status .\n}}",
            storage_sparql::prefix_declarations(),
            decision_uri.as_str(),
            vocab::decision_status_iri().as_str(),
            decision_uri.as_str(),
            vocab::decision_status_iri().as_str(),
            storage_sparql::escape_literal(to),
            decision_uri.as_str(),
            vocab::decision_status_iri().as_str(),
        );
        conn.update(&sparql, None::<&Cancellable>)
            .map_err(|e| format!("Failed to transition decision status: {}", e))
    }

    /// Supersede an existing decision (set its status to `superseded`) and
    /// stamp the transition time into `zakhor:tombstone`.
    ///
    /// Idempotent: a decision that is already superseded keeps its original
    /// tombstone. Fails if the target has no `zakhor:decisionStatus` (i.e. it
    /// is not a decision in this store).
    pub fn supersede(conn: &SparqlConnection, decision_uri: &Iri<String>) -> Result<(), String> {
        let current = Self::query_status(conn, decision_uri)?;
        match current.as_deref() {
            None => Err(format!(
                "cannot supersede {}: no zakhor:decisionStatus found (not a decision?)",
                decision_uri.as_str()
            )),
            Some(vocab::decision_status::SUPERSEDED) => Ok(()),
            Some(_) => {
                let superseded_lit =
                    storage_sparql::escape_literal(vocab::decision_status::SUPERSEDED);
                let sparql = format!(
                    "{}DELETE {{ <{}> <{}> ?old_status . }} \
                     INSERT {{ <{}> <{}> {} ; <{}> ?superseded_at . }} \
                     WHERE {{ <{}> <{}> ?old_status . BIND(NOW() AS ?superseded_at) . }}",
                    storage_sparql::prefix_declarations(),
                    decision_uri.as_str(),
                    vocab::decision_status_iri().as_str(),
                    decision_uri.as_str(),
                    vocab::decision_status_iri().as_str(),
                    superseded_lit,
                    vocab::tombstone_iri().as_str(),
                    decision_uri.as_str(),
                    vocab::decision_status_iri().as_str(),
                );
                conn.update(&sparql, None::<&Cancellable>)
                    .map_err(|e| format!("Failed to supersede decision: {}", e))
            }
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

/// Build SPARQL INSERT for creating a new Decision.
pub(crate) fn build_create_decision_sparql(
    args: &CreateDecisionArgs,
    decision_uri: &Iri<String>,
) -> String {
    let mut sparql = String::with_capacity(2048);
    sparql.push_str(&storage_sparql::prefix_declarations());
    sparql.push_str("INSERT DATA {\n");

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

    // Per-repository decision number (written only when a number was
    // assigned by the service layer).
    if let Some(number) = args.number {
        let number_lit = format!("\"{}\"^^<{}>", number, XSD_INTEGER);
        sparql.push_str(&format!(
            "  <{}> <{}> {} .\n",
            decision_uri.as_str(),
            vocab::decision_number_iri().as_str(),
            number_lit,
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

    // Supersedes
    if let Some(ref s) = args.supersedes {
        sparql.push_str(&format!(
            "  <{}> <{}> <{}> .\n",
            decision_uri.as_str(),
            vocab::supersedes_iri().as_str(),
            s.as_str(),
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

    sparql.push_str("}\n");
    sparql
}
