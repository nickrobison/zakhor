// IRI constructor functions — re-exported from zakhor_common::vocab (single canonical source):

pub use zakhor_common::vocab::{
    belongs_to_project_iri, belongs_to_repository_iri, conflicts_with_iri, constraint_iri,
    decision_alternative_iri, decision_context_iri, decision_iri, decision_number_iri,
    decision_outcome_iri, decision_rationale_iri, decision_status_iri, depends_on_iri, entity_iri,
    evidence_for_iri, graph_importance_iri, has_entity_iri, has_relation_iri, issue_iri,
    observation_content_iri, observation_created_at_iri, observation_iri, project_iri,
    provenance_graph_iri, provenance_quality_iri, repository_iri,
    repository_next_decision_number_iri, session_id_iri, supersedes_iri, timestamp_iri,
    tombstone_iri, tool_arguments_iri, tool_call_iri as schema_tool_call_iri, tool_name_iri,
};
