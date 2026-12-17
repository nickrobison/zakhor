pub const NAMED_GRAPH_PREFIX: &str = "http://zakhor/ns/graph/";

// --- Decision status constants ---

pub mod decision_status {
    pub const ACTIVE: &str = "active";
    pub const PROPOSED: &str = "proposed";
    pub const ACCEPTED: &str = "accepted";
    pub const REJECTED: &str = "rejected";
    pub const SUPERSEDED: &str = "superseded";
}

/// Lifecycle transition map: `proposed -> {accepted, rejected, superseded}`;
/// `accepted -> {superseded}`; `rejected` and `superseded` are terminal.
pub fn allowed_decision_transitions(from: &str) -> &'static [&'static str] {
    match from {
        decision_status::PROPOSED => &[
            decision_status::ACCEPTED,
            decision_status::REJECTED,
            decision_status::SUPERSEDED,
        ],
        decision_status::ACCEPTED => &[decision_status::SUPERSEDED],
        _ => &[],
    }
}

/// Whether `from -> to` is a legal lifecycle transition.
pub fn decision_transition_allowed(from: &str, to: &str) -> bool {
    allowed_decision_transitions(from).contains(&to)
}
