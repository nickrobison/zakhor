#[derive(Debug, thiserror::Error)]
pub enum ZakhorError {
    #[error("Database error: {0}")]
    Database(String),
    #[error("Not found: {0}")]
    NotFound(String),
    #[error("Validation error: {0}")]
    Validation(String),
    #[error("Internal error: {0}")]
    Internal(String),
}

impl From<ZakhorError> for String {
    fn from(err: ZakhorError) -> Self {
        err.to_string()
    }
}

pub type ZakhorResult<T> = anyhow::Result<T>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_display_database() {
        let err = ZakhorError::Database("connection lost".into());
        assert_eq!(err.to_string(), "Database error: connection lost");
    }

    #[test]
    fn test_display_not_found() {
        let err = ZakhorError::NotFound("item missing".into());
        assert_eq!(err.to_string(), "Not found: item missing");
    }

    #[test]
    fn test_display_validation() {
        let err = ZakhorError::Validation("bad input".into());
        assert_eq!(err.to_string(), "Validation error: bad input");
    }

    #[test]
    fn test_display_internal() {
        let err = ZakhorError::Internal("oops".into());
        assert_eq!(err.to_string(), "Internal error: oops");
    }

    #[test]
    fn test_error_trait() {
        let err = ZakhorError::Database("test".into());
        let err_ref: &dyn std::error::Error = &err;
        assert_eq!(err_ref.to_string(), "Database error: test");
    }

    #[test]
    fn test_into_string() {
        let err = ZakhorError::Validation("bad".into());
        let s: String = err.into();
        assert_eq!(s, "Validation error: bad");
    }
}
