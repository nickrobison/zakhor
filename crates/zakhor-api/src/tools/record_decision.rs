use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::{tool, tool_router};
use std::time::Instant;
use tracing::info_span;

use crate::args::{RecordDecisionArgs, RecordDecisionResponse};
use crate::handler::{MemoryHandler, args_hash};
use crate::service::{
    CreateDecisionInput, DecisionOutcome, record_decision as service_record_decision,
};

#[tool_router(router = tool_router_record_decision, vis = "pub(crate)")]
impl MemoryHandler {
    #[tool(
        description = "Record a decision with context, alternatives, and rationale in the knowledge graph"
    )]
    async fn record_decision(
        &self,
        Parameters(args): Parameters<RecordDecisionArgs>,
    ) -> Result<Json<RecordDecisionResponse>, String> {
        let span = info_span!(
            "mcp_tool",
            tool = "record_decision",
            correlation_id = crate::new_correlation_id().to_string(),
            args_hash = %args_hash(&args),
            duration_ms = tracing::field::Empty,
            result = tracing::field::Empty,
        );
        let _guard = span.enter();
        let start = Instant::now();

        let input = CreateDecisionInput {
            context: args.context.clone(),
            outcome: args.decision.clone(),
            alternatives: args.alternatives.clone(),
            rationale: args.rationale.clone(),
            affects: Vec::new(),
            derived_from: Vec::new(),
            project_uri: args.project_uri.clone(),
            repository_uri: args.repository_uri.clone(),
            status: args.status.clone(),
            supersedes: args.supersedes.clone(),
            conflicts_with: Vec::new(),
            depends_on: Vec::new(),
        };
        let mut index_synced = false;

        // Precompute the index text before `input` moves into the blocking
        // task; pure string building, no FFI.
        let index_text = index_text_for(
            &input.context,
            &input.outcome,
            &input.rationale,
            &input.alternatives,
        );

        // DecisionModel::create is synchronous Tracker work; run it on the
        // blocking pool so the async runtime is not blocked.
        let conn = self.conn.clone();
        let result: Result<Json<RecordDecisionResponse>, String> =
            tokio::task::spawn_blocking(move || {
                crate::service::run(|| {
                    let outcome = service_record_decision(&conn, &input)?;
                    Ok(Json(to_record_decision_response(outcome, index_synced)))
                })
            })
            .await
            .unwrap_or_else(|e| Err(format!("record_decision task join error: {e}")));

        // Index the decision so it is retrievable via search. A decision carries
        // no nie:plainTextContent, so without this it would be write-only.
        // Best-effort: the decision is already durable in the graph, so an index
        // failure must not be reported as a failed record_decision call.
        if result.is_ok()
            && let Some(mgr) = self.sync_mgr.clone()
            && let Some(decision_uri) = result.as_ref().ok().map(|resp| resp.0.decision_uri.clone())
        {
            let log_uri = decision_uri;
            let sync_uri = log_uri.clone();
            match tokio::task::spawn_blocking(move || {
                mgr.sync_observation(&sync_uri, &index_text, &[])
            })
            .await
            {
                Ok(Ok(())) => index_synced = true,
                Ok(Err(e)) => {
                    tracing::warn!(error = %e, uri = %log_uri, "Decision stored but index sync failed")
                }
                Err(e) => {
                    tracing::warn!(error = %e, uri = %log_uri, "Decision index sync task failed")
                }
            }
        }

        let duration_ms = start.elapsed().as_secs_f64() * 1000.0;
        span.record("result", if result.is_ok() { "success" } else { "error" });
        span.record("duration_ms", duration_ms);
        let mut resp = result?;
        resp.0.index_synced = index_synced;
        Ok(resp)
    }
}

fn index_text_for(
    context: &str,
    outcome: &str,
    rationale: &str,
    alternatives: &[String],
) -> String {
    zakhor_model::decision::decision_index_text(&zakhor_model::decision::CreateDecisionArgs {
        context: context.to_string(),
        outcome: outcome.to_string(),
        alternatives: alternatives.to_vec(),
        rationale: rationale.to_string(),
        affects: Vec::new(),
        derived_from: Vec::new(),
        supersedes: None,
        conflicts_with: Vec::new(),
        depends_on: Vec::new(),
        project_uri: None,
        repository_uri: None,
        status: "proposed".into(),
    })
}

fn to_record_decision_response(
    outcome: DecisionOutcome,
    index_synced: bool,
) -> RecordDecisionResponse {
    RecordDecisionResponse {
        decision_uri: outcome.decision_uri,
        number: outcome.number,
        code: outcome.code,
        warning: outcome.warning,
        index_synced,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_index_text_contains_narrative_fields() {
        let text = index_text_for("Context", "Decision", "Rationale", &["Option A".into()]);
        assert!(text.contains("Context"));
        assert!(text.contains("Decision"));
        assert!(text.contains("Rationale"));
    }
}
