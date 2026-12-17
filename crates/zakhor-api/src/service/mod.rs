//! Transport-agnostic operation logic used by both the HTTP admin API and the
//! MCP tool server.
//!
//! Every function receives what it needs explicitly and returns a transport
//! agnostic response. Converting a [`ServiceError`] into an axum response or an
//! `rmcp` error stays in the calling transport, so each keeps its own status
//! codes and error strings.

mod decision;
mod entity;
mod search;
mod traversal;

pub mod rebuild;

pub use decision::{CreateDecisionInput, DecisionOutcome, record_decision};
pub use entity::query_entities;
pub use search::{SearchMode, SearchRequest, clamp_limit, search};

pub use traversal::{MAX_TRAVERSE_DEPTH, MAX_TRAVERSE_TRIPLES, traverse_graph};

/// The single error type shared by the service layer.
#[derive(Debug)]
pub enum ServiceError {
    /// A validation problem with the caller-supplied arguments.
    BadRequest(String),
    /// The requested resource does not exist.
    NotFound(String),
    /// The operation conflicts with the current state, e.g. a rebuild already
    /// running.
    Conflict(String),
    /// A failure inside the underlying store or dependency.
    Internal(String),
    /// The graph schema is not installed in the store.
    MissingSchema(String),
    /// A backing store query could not be executed at all (tracker
    /// unavailable, index not initialised). Results would be silently empty,
    /// so this is surfaced as a real failure instead.
    Unavailable(String),
}

impl ServiceError {
    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::BadRequest(message.into())
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::NotFound(message.into())
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        Self::Conflict(message.into())
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::Internal(message.into())
    }

    pub fn missing_schema(message: impl Into<String>) -> Self {
        Self::MissingSchema(message.into())
    }

    pub fn unavailable(message: impl Into<String>) -> Self {
        Self::Unavailable(message.into())
    }

    /// Whether the graph schema is absent, i.e. the store exists but has not
    /// been initialised. Distinct from a failed query.
    pub fn is_missing_schema(&self) -> bool {
        matches!(self, Self::MissingSchema(_))
    }
}

pub type ServiceResult<T> = Result<T, ServiceError>;

impl std::fmt::Display for ServiceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadRequest(message)
            | Self::NotFound(message)
            | Self::Conflict(message)
            | Self::MissingSchema(message)
            | Self::Unavailable(message)
            | Self::Internal(message) => f.write_str(message),
        }
    }
}

/// Run a store operation and map its error into the MCP tool's string form.
///
/// The HTTP transport keeps its own mapping so it can choose status codes; the
/// MCP transport has a single string error channel and uses this.
pub fn run<T>(operation: impl FnOnce() -> ServiceResult<T>) -> Result<T, String> {
    operation().map_err(|error| match error {
        ServiceError::BadRequest(message) => message,
        ServiceError::NotFound(message) => message,
        ServiceError::Conflict(message) => message,
        ServiceError::MissingSchema(message) => {
            format!("Knowledge graph schema is not initialised: {message}")
        }
        ServiceError::Unavailable(message) => format!("Backing store unavailable: {message}"),
        ServiceError::Internal(message) => message,
    })
}
