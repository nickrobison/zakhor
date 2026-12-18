//! Human-readable decision codes (`ADR-0007` style) for numbered decisions.
//!
//! A decision recorded against a repository carries a per-repository number
//! (`zakhor:decisionNumber`). The code is *derived*, never stored: it is the
//! repository's slug (the last path segment of its URI) plus the zero-padded
//! number, so `https://github.com/owner/my-repo` + `7` renders as
//! `my-repo-0007`. Deriving keeps the code stable in spelling while the
//! number stays the only durable identifier.

/// Extract a repository's slug: the last non-empty path segment of its URI.
///
/// Query strings, fragments and trailing slashes are ignored. The scheme and
/// authority never contribute: an authority-only URI (no path segment) has no
/// slug, which the code helper reports as `None` rather than inventing a
/// placeholder from the host name.
pub fn repository_slug(repository_uri: &str) -> Option<&str> {
    let without_scheme = repository_uri.split_once("://")?.1;
    // Everything before the first '/' is the authority and never a slug.
    let path = &without_scheme[without_scheme.find('/')?..];
    let path = path.split(['#', '?']).next().unwrap_or(path);
    let last = path
        .rsplit('/')
        .find(|segment| !segment.is_empty())
        .unwrap_or("");
    if last.is_empty() { None } else { Some(last) }
}

/// The human code for a numbered decision, e.g. `my-repo-0007`.
///
/// `None` when the repository URI has no slug. The number is padded to four
/// digits — the width the ADR naming convention implies — and does not
/// truncate larger numbers (`my-repo-12345`).
pub fn decision_code(repository_uri: &str, number: u32) -> Option<String> {
    repository_slug(repository_uri).map(|slug| format!("{slug}-{number:04}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slug_is_last_path_segment() {
        assert_eq!(
            repository_slug("http://zakhor/ns/repository/my-repo"),
            Some("my-repo")
        );
        assert_eq!(
            repository_slug("https://github.com/owner/repo"),
            Some("repo")
        );
    }

    #[test]
    fn slug_ignores_query_fragment_and_trailing_slash() {
        assert_eq!(
            repository_slug("https://example.org/repos/alpha/?tab=readme#section"),
            Some("alpha")
        );
        assert_eq!(
            repository_slug("https://example.org/repos/alpha/"),
            Some("alpha")
        );
    }

    #[test]
    fn slug_is_none_for_authority_only_uris() {
        assert_eq!(repository_slug("https://example.org"), None);
        assert_eq!(repository_slug(""), None);
    }

    #[test]
    fn code_pads_to_four_digits() {
        assert_eq!(
            decision_code("http://zakhor/ns/repository/my-repo", 7),
            Some("my-repo-0007".to_string())
        );
        assert_eq!(
            decision_code("https://github.com/o/r", 1_234),
            Some("r-1234".to_string())
        );
    }

    #[test]
    fn code_does_not_truncate_large_numbers() {
        assert_eq!(
            decision_code("https://github.com/o/r", 123_456),
            Some("r-123456".to_string())
        );
    }

    #[test]
    fn code_is_none_without_a_slug() {
        assert_eq!(decision_code("https://example.org", 1), None);
    }
}
