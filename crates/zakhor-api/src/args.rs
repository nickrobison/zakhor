use oxiri::Iri;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use zakhor_common::vocab::{EntityUri, ObservationUri, ProjectUri, RepositoryUri};

#[derive(Deserialize, Serialize, JsonSchema, utoipa::ToSchema)]
pub struct RebuildIndexesArgs {}

#[derive(Deserialize, Serialize, JsonSchema, utoipa::ToSchema)]
pub struct QueryEntitiesArgs {
    pub pattern: String,
    pub limit: u32,
}

#[derive(Deserialize, Serialize, JsonSchema, utoipa::ToSchema)]
pub struct TraverseGraphArgs {
    pub start_id: String,
    pub depth: u32,
    pub edge_types: Vec<String>,
}

#[derive(Deserialize, Serialize, JsonSchema, utoipa::ToSchema)]
pub struct SearchHybridArgs {
    pub query: String,
    pub limit: u32,
}

#[derive(Deserialize, Serialize, JsonSchema, utoipa::ToSchema)]
pub struct RecordDecisionArgs {
    pub context: String,
    pub decision: String,
    pub alternatives: Vec<String>,
    pub rationale: String,
    /// Optional project URI to associate this decision with.
    pub project_uri: Option<String>,
    /// Optional repository URI; when present the decision gets the next
    /// per-repository number.
    pub repository_uri: Option<String>,
    /// Optional initial status: `proposed` (default) or `accepted`.
    pub status: Option<String>,
    /// Optional URI of an existing decision this one supersedes. The target's
    /// status transitions to `superseded` and its transition time is recorded
    /// in `zakhor:tombstone`.
    pub supersedes: Option<String>,
}

#[derive(Deserialize, Serialize, JsonSchema, utoipa::ToSchema)]
pub struct ExtractAndStoreArgs {
    #[schemars(with = "String")]
    #[schema(value_type = String)]
    pub uri: EntityUri,
    pub text: String,
}

#[derive(Serialize, Deserialize, JsonSchema, utoipa::ToSchema)]
pub struct ExtractAndStoreResponse {
    #[schemars(with = "String")]
    #[schema(value_type = String)]
    pub observation_uri: ObservationUri,
    pub entity_count: u64,
    pub relation_count: u64,
}

#[derive(Serialize, Deserialize, JsonSchema, utoipa::ToSchema)]
pub struct StoreObservationResponse {
    #[schemars(with = "String")]
    #[schema(value_type = String)]
    pub observation_uri: ObservationUri,
    pub triple_count: u64,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema, utoipa::ToSchema)]
pub struct EntityResult {
    #[schemars(with = "String")]
    #[schema(value_type = String)]
    pub uri: EntityUri,
    pub label: String,
}

#[derive(Serialize, Deserialize, JsonSchema, utoipa::ToSchema)]
pub struct QueryEntitiesResponse {
    pub entities: Vec<EntityResult>,
    pub count: u64,
}

#[derive(Clone, Serialize, Deserialize, JsonSchema, utoipa::ToSchema)]
pub struct TripleResult {
    pub subject: String,
    pub predicate: String,
    pub object: String,
}

#[derive(Serialize, Deserialize, JsonSchema, utoipa::ToSchema)]
pub struct TraverseGraphResponse {
    pub triples: Vec<TripleResult>,
    pub count: u64,
    /// True when the traversal hit [`MAX_TRAVERSE_TRIPLES`] and stopped early.
    pub truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

#[derive(Serialize, Deserialize, JsonSchema, utoipa::ToSchema)]
pub struct SearchResult {
    pub id: String,
    pub score: f64,
    pub text: String,
    /// The document type the index carries: `observation` or `decision`.
    /// `None` when the hit came from a semantic-only path that cannot know it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
}

#[derive(Serialize, Deserialize, JsonSchema, utoipa::ToSchema)]
pub struct SearchHybridResponse {
    pub results: Vec<SearchResult>,
    pub count: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

#[derive(Serialize, Deserialize, JsonSchema, utoipa::ToSchema)]
pub struct RecordDecisionResponse {
    #[schemars(with = "String")]
    #[schema(value_type = String)]
    pub decision_uri: Iri<String>,
    /// Present when the decision was stored but its `supersedes` transition
    /// failed. The decision is durable; callers must not retry.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    /// Whether the decision was also written to the search indexes.
    pub index_synced: bool,
}

#[derive(Deserialize, Serialize, JsonSchema, utoipa::ToSchema)]
pub struct CreateProjectArgs {
    pub name: String,
    pub description: Option<String>,
}

#[derive(Deserialize, Serialize, JsonSchema, utoipa::ToSchema)]
pub struct LinkToProjectArgs {
    #[schemars(with = "String")]
    #[schema(value_type = String)]
    pub entity_uri: EntityUri,
    #[schemars(with = "String")]
    #[schema(value_type = String)]
    pub project_uri: ProjectUri,
}

#[derive(Serialize, Deserialize, JsonSchema, utoipa::ToSchema)]
pub struct CreateProjectResponse {
    #[schemars(with = "String")]
    #[schema(value_type = String)]
    pub project_uri: ProjectUri,
}

#[derive(Deserialize, Serialize, JsonSchema, utoipa::ToSchema)]
pub struct CreateRepositoryArgs {
    pub name: String,
    pub description: Option<String>,
}

#[derive(Deserialize, Serialize, JsonSchema, utoipa::ToSchema)]
pub struct LinkToRepositoryArgs {
    #[schemars(with = "String")]
    #[schema(value_type = String)]
    pub entity_uri: EntityUri,
    #[schemars(with = "String")]
    #[schema(value_type = String)]
    pub repository_uri: RepositoryUri,
}

#[derive(Serialize, Deserialize, JsonSchema, utoipa::ToSchema)]
pub struct CreateRepositoryResponse {
    #[schemars(with = "String")]
    #[schema(value_type = String)]
    pub repository_uri: RepositoryUri,
}

#[derive(Deserialize, Serialize, JsonSchema, utoipa::ToSchema)]
pub struct AdminInjectToolCallArgs {
    pub tool_name: String,
    pub arguments: serde_json::Value,
    pub session_id: String,
}

#[derive(Serialize, Deserialize, JsonSchema, utoipa::ToSchema)]
pub struct AdminInjectToolCallResponse {
    // A ToolCall node IRI. Not one of the six vocabulary instance-IRI shapes,
    // so it stays a validated-by-construction String rather than gaining a
    // newtype; the plan forbids new vocabulary definitions.
    pub uri: String,
}

#[derive(Deserialize, Serialize, JsonSchema, utoipa::ToSchema)]
pub struct ListDecisionsArgs {
    /// Scope the list to one repository (its URI).
    pub repository_uri: Option<String>,
    /// Scope the list to one project (its URI).
    pub project_uri: Option<String>,
    /// Filter by status: `proposed`, `accepted`, `rejected`, `superseded`.
    pub status: Option<String>,
    /// Substring search over the decision outcome.
    pub q: Option<String>,
    /// Sort: `created` (newest first, default) or `modified`.
    pub sort: Option<String>,
    /// Page size, clamped to [1, 100]; defaults to 20.
    pub limit: Option<u32>,
    /// Rows to skip, for offset pagination.
    pub offset: Option<u32>,
}

#[derive(Serialize, Deserialize, JsonSchema, utoipa::ToSchema)]
pub struct DecisionSummaryItem {
    pub id: String,
    /// The decision outcome; also the display title.
    pub title: String,
    pub status: String,
    pub created: Option<String>,
    pub number: Option<u32>,
    /// Human code (`<repo-slug>-<number>`); derived, never stored.
    pub code: Option<String>,
}

#[derive(Serialize, Deserialize, JsonSchema, utoipa::ToSchema)]
pub struct ListDecisionsResponse {
    pub decisions: Vec<DecisionSummaryItem>,
    pub count: usize,
    pub total: usize,
}

#[derive(Deserialize, Serialize, JsonSchema, utoipa::ToSchema)]
pub struct GetDecisionArgs {
    /// The decision's URI (mutually exclusive with `repository_uri`+`number`).
    pub decision_uri: Option<String>,
    /// A repository URI; together with `number` resolves the human code
    /// (`<repo-slug>-<number>`, e.g. `ADR-0007` style) to its decision.
    pub repository_uri: Option<String>,
    /// The per-repository decision number to resolve.
    pub number: Option<u32>,
}

#[derive(Serialize, Deserialize, JsonSchema, utoipa::ToSchema)]
pub struct GetDecisionResponse {
    pub id: String,
    pub context: String,
    pub outcome: String,
    pub rationale: String,
    pub alternatives: Vec<String>,
    pub status: String,
    pub created: Option<String>,
    pub number: Option<u32>,
    pub code: Option<String>,
    pub repository_uri: Option<String>,
    pub project_uri: Option<String>,
    pub supersedes: Vec<String>,
    /// Decisions superseding this one.
    pub superseded_by: Vec<String>,
    pub conflicts_with: Vec<String>,
    pub depends_on: Vec<String>,
    pub affects: Vec<String>,
    pub derived_from: Vec<String>,
}
