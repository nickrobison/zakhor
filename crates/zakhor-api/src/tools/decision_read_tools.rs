//! MCP read tools for decisions (#116): `list_decisions` (the agent-side ADR
//! index) and `get_decision` (full snapshot, by URI or by human code).
//!
//! Both delegate to the shared [`DecisionModel::list`] / [`DecisionModel::get`]
//! implementation that the REST layer uses, so MCP and REST can never show
//! different data for the same store.

use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::{tool, tool_router};
use std::time::Instant;
use tracing::info_span;

use crate::args::{
    DecisionSummaryItem, GetDecisionArgs, GetDecisionResponse, ListDecisionsArgs,
    ListDecisionsResponse,
};
use crate::handler::{MemoryHandler, args_hash};
use zakhor_model::decision::{DecisionModel, validate_list_sort, validate_list_status};

#[tool_router(router = tool_router_decision_read_tools, vis = "pub(crate)")]
impl MemoryHandler {
    #[tool(
        description = "List decisions with optional repository/project scope, status filter, text search, and sort; returns numbered, code-carrying summaries"
    )]
    async fn list_decisions(
        &self,
        Parameters(args): Parameters<ListDecisionsArgs>,
    ) -> Result<Json<ListDecisionsResponse>, String> {
        let span = info_span!(
            "mcp_tool",
            tool = "list_decisions",
            correlation_id = crate::new_correlation_id().to_string(),
            args_hash = %args_hash(&args),
            duration_ms = tracing::field::Empty,
            result = tracing::field::Empty,
        );
        let _guard = span.enter();
        let start = Instant::now();

        // Validate before the blocking task: filters that cannot exist are
        // caller errors, not empty result sets (#96 contract).
        let status = validate_list_status(args.status.as_deref())?;
        let sort = validate_list_sort(args.sort.as_deref())?;
        let model_args = zakhor_model::decision::DecisionListArgs {
            repository_uri: args.repository_uri.clone(),
            project_uri: args.project_uri.clone(),
            status,
            q: args.q.clone().filter(|value| !value.trim().is_empty()),
            sort,
            limit: args.limit.unwrap_or(20).clamp(1, 100),
            offset: args.offset.unwrap_or(0),
        };

        let propagate_span = span.clone();
        let this = self.clone();
        let result = tokio::task::spawn_blocking(move || {
            let _guard = propagate_span.enter();
            let conn = this.conn.clone();
            crate::service::run(|| {
                let page = DecisionModel::list(&conn, &model_args)
                    .map_err(crate::service::ServiceError::internal)?;
                Ok(Json(to_list_decisions_response(page)))
            })
        })
        .await
        .unwrap_or_else(|e| Err(format!("Task join error: {e}")));

        let duration_ms = start.elapsed().as_secs_f64() * 1000.0;
        span.record("result", if result.is_ok() { "success" } else { "error" });
        span.record("duration_ms", duration_ms);
        result
    }

    #[tool(
        description = "Fetch a decision's full graph neighborhood: narrative fields, status, per-repository number and human code, project/repository links, supersede chain, and related links. Resolve by decision URI, or by repository URI + number (ADR-0007-style code)"
    )]
    async fn get_decision(
        &self,
        Parameters(args): Parameters<GetDecisionArgs>,
    ) -> Result<Json<GetDecisionResponse>, String> {
        let span = info_span!(
            "mcp_tool",
            tool = "get_decision",
            correlation_id = crate::new_correlation_id().to_string(),
            args_hash = %args_hash(&args),
            duration_ms = tracing::field::Empty,
            result = tracing::field::Empty,
        );
        let _guard = span.enter();
        let start = Instant::now();

        // The two lookup shapes are mutually exclusive: a caller must not
        // accidentally combine a stale URI with a different code.
        let resolved = match (
            args.decision_uri.as_deref(),
            args.repository_uri.as_deref(),
            args.number,
        ) {
            (Some(uri), None, None) => LookupShape::Uri(uri.to_string()),
            (None, Some(repository_uri), Some(number)) => {
                LookupShape::Code(repository_uri.to_string(), number)
            }
            _ => {
                return Err(
                    "provide exactly one lookup: `decision_uri`, or `repository_uri` + `number`"
                        .to_string(),
                );
            }
        };

        let propagate_span = span.clone();
        let this = self.clone();
        let result = tokio::task::spawn_blocking(move || {
            let _guard = propagate_span.enter();
            let conn = this.conn.clone();
            crate::service::run(|| {
                let decision_uri = match resolved {
                    LookupShape::Uri(uri) => oxiri::Iri::parse(uri).map_err(|e| {
                        crate::service::ServiceError::bad_request(format!(
                            "invalid decision_uri: {e}"
                        ))
                    })?,
                    LookupShape::Code(repository_uri, number) => DecisionModel::resolve_by_number(
                        &conn,
                        &repository_uri,
                        number,
                    )
                    .map_err(crate::service::ServiceError::internal)?
                    .ok_or_else(|| {
                        crate::service::ServiceError::not_found(format!(
                            "no decision with number {number} in repository {repository_uri}"
                        ))
                    })?,
                };
                let snapshot = DecisionModel::get(&conn, &decision_uri)
                    .map_err(crate::service::ServiceError::internal)?
                    .ok_or_else(|| {
                        crate::service::ServiceError::not_found(format!(
                            "Decision not found: {}",
                            decision_uri.as_str()
                        ))
                    })?;
                Ok(Json(GetDecisionResponse::from(snapshot)))
            })
        })
        .await
        .unwrap_or_else(|e| Err(format!("Task join error: {e}")));

        let duration_ms = start.elapsed().as_secs_f64() * 1000.0;
        span.record("result", if result.is_ok() { "success" } else { "error" });
        span.record("duration_ms", duration_ms);
        result
    }
}

enum LookupShape {
    Uri(String),
    Code(String, u32),
}

fn to_list_decisions_response(
    page: zakhor_model::decision::DecisionListPage,
) -> ListDecisionsResponse {
    let count = page.decisions.len();
    let decisions = page
        .decisions
        .into_iter()
        .map(|item| {
            let code = item
                .number
                .as_ref()
                .zip(item.repository_uri.as_deref())
                .and_then(|(number, repo)| {
                    zakhor_common::decision_code::decision_code(repo, *number)
                });
            DecisionSummaryItem {
                id: item.id,
                title: item.outcome,
                status: item.status,
                created: item.created,
                number: item.number,
                code,
            }
        })
        .collect();
    ListDecisionsResponse {
        decisions,
        count,
        total: page.total,
    }
}

impl From<zakhor_model::decision::DecisionSnapshot> for GetDecisionResponse {
    fn from(snapshot: zakhor_model::decision::DecisionSnapshot) -> Self {
        let code = snapshot
            .number
            .as_ref()
            .zip(snapshot.repository_uri.as_deref())
            .and_then(|(number, repo)| zakhor_common::decision_code::decision_code(repo, *number));
        Self {
            id: snapshot.id,
            context: snapshot.context,
            outcome: snapshot.outcome,
            rationale: snapshot.rationale,
            alternatives: snapshot.alternatives,
            status: snapshot.status,
            created: snapshot.created,
            number: snapshot.number,
            code,
            repository_uri: snapshot.repository_uri,
            project_uri: snapshot.project_uri,
            supersedes: snapshot.supersedes,
            superseded_by: snapshot.superseded_by,
            conflicts_with: snapshot.conflicts_with,
            depends_on: snapshot.depends_on,
            affects: snapshot.affects,
            derived_from: snapshot.derived_from,
        }
    }
}
