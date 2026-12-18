pub const NAMED_GRAPH_PREFIX: &str = "http://zakhor/ns/graph/";

// --- Decision status constants ---

pub mod decision_status {
    pub const ACTIVE: &str = "active";
    pub const PROPOSED: &str = "proposed";
    pub const ACCEPTED: &str = "accepted";
    pub const REJECTED: &str = "rejected";
    pub const SUPERSEDED: &str = "superseded";
}

/// Every decision status that can exist in the store after the legacy
/// migration (`active` backfills to `accepted`, then the value is rejected).
pub const DECISION_STATUSES: [&str; 4] = [
    decision_status::PROPOSED,
    decision_status::ACCEPTED,
    decision_status::REJECTED,
    decision_status::SUPERSEDED,
];

/// Whether `status` names a real decision status.
pub fn is_valid_decision_status(status: &str) -> bool {
    DECISION_STATUSES.contains(&status)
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
