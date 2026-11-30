pub mod api;
pub mod args;
pub mod handler;
pub mod project;
pub mod server;
pub mod service;
pub mod tool_capture;
pub mod tools;

/// Opaque identifier for a single MCP tool invocation.
///
/// Wrapping the generated string in a newtype keeps the value from being
/// mistaken for an arbitrary string at a call site, and lets correlation IDs
/// be compared, formatted, and validated as one typed thing instead of a free
/// `String` threaded through every tool span.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CorrelationId(u64);

// `PartialOrd` lets callers compare IDs (e.g. to assert monotonicity in a
// test) without leaking the underlying counter.

impl CorrelationId {
    /// The next unique ID for this server process.
    fn next() -> Self {
        static CORRELATION_COUNTER: std::sync::atomic::AtomicU64 =
            std::sync::atomic::AtomicU64::new(0);
        Self(CORRELATION_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
    }
}

impl std::fmt::Display for CorrelationId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "mcp-{:06x}", self.0)
    }
}

impl std::str::FromStr for CorrelationId {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let digits = value
            .strip_prefix("mcp-")
            .ok_or_else(|| format!("correlation ID must start with 'mcp-': {value}"))?;
        let number = u64::from_str_radix(digits, 16)
            .map_err(|_| format!("correlation ID is not a hex counter: {value}"))?;
        Ok(Self(number))
    }
}

/// Generate a unique correlation ID for an MCP request.
///
/// Format: `mcp-000001`, `mcp-000002`, … monotonically increasing
/// within a single server process.
pub fn new_correlation_id() -> CorrelationId {
    CorrelationId::next()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_correlation_id_unique() {
        let id1 = new_correlation_id();
        let id2 = new_correlation_id();
        assert_ne!(id1, id2);
        assert!(id1.to_string().starts_with("mcp-"));
        assert!(id2.to_string().starts_with("mcp-"));
    }

    #[test]
    fn test_correlation_id_monotonic() {
        let id1 = new_correlation_id();
        let id2 = new_correlation_id();
        assert!(
            id1 < id2,
            "correlation IDs should increase: {} < {}",
            id1,
            id2
        );
    }

    #[test]
    fn test_correlation_id_round_trips_through_display() {
        let id = new_correlation_id();
        let parsed: CorrelationId = id.to_string().parse().expect("valid ID");
        assert_eq!(id, parsed);
    }

    #[test]
    fn test_correlation_id_rejects_garbage() {
        assert!("nope".parse::<CorrelationId>().is_err());
        assert!("mcp-zzz".parse::<CorrelationId>().is_err());
        assert!("mcp-000001".parse::<CorrelationId>().is_ok());
    }
}
