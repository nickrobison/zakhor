//! Shared lexical scanner for the blocking-call guards in
//! `blocking_fs_on_async_path.rs` and `blocking_ffi_on_async_path.rs`.
//!
//! The detector is deliberately permissive: it tracks brace-delimited
//! `async fn`, test, and `spawn_blocking` scopes lexically rather than
//! parsing Rust. See the individual guards for the contracts they enforce.

use std::path::{Path, PathBuf};

/// Recursively collect every `.rs` file under `dir`, skipping build output.
pub fn rust_sources(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name == "target" {
            continue;
        }
        if path.is_dir() {
            rust_sources(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

/// A tracked scope: the brace depth where it was opened, and whether a body has
/// actually opened yet.
struct Scope {
    depth: i32,
    armed: bool,
}

impl Scope {
    fn new(depth: i32) -> Self {
        Self {
            depth,
            armed: false,
        }
    }

    /// True once the scope's body is definitely closed.
    ///
    /// The two conditions matter separately. `depth < s.depth` catches a scope
    /// that never opened a body at all — a trait's `async fn foo();` signature
    /// would otherwise latch open and mislabel every later call. The armed case
    /// catches a real body closing back to its opening depth, which is the same
    /// depth a bare `#[cfg(test)]` attribute sits at.
    fn is_closed(&self, depth: i32) -> bool {
        depth < self.depth || (self.armed && depth <= self.depth)
    }
}

/// Report `(line_number, line)` for each line matching one of `needles` that
/// sits inside an `async fn` body, is not test code, and is not inside a
/// `spawn_blocking` closure.
pub fn blocking_calls(source: &str, needles: &[&str]) -> Vec<(usize, String)> {
    let mut violations = Vec::new();

    let mut async_fn: Option<Scope> = None;
    let mut test_code: Option<Scope> = None;
    let mut spawn_blocking: Option<Scope> = None;
    let mut depth: i32 = 0;

    for (idx, line) in source.lines().enumerate() {
        let trimmed = line.trim_start();

        // Record scopes *before* applying this line's braces, so a one-line
        // `async fn foo() { ... }` is attributed correctly.
        if trimmed.contains("async fn") {
            async_fn = Some(Scope::new(depth));
        }
        if trimmed.starts_with("#[cfg(test)]")
            || trimmed.starts_with("#[test]")
            || trimmed.starts_with("#[tokio::test]")
        {
            test_code = Some(Scope::new(depth));
        }
        if trimmed.contains("spawn_blocking") {
            spawn_blocking = Some(Scope::new(depth));
        }

        let on_async_path = async_fn.is_some() && test_code.is_none() && spawn_blocking.is_none();
        if on_async_path && needles.iter().any(|needle| line.contains(*needle)) {
            violations.push((idx + 1, line.trim().to_string()));
        }

        depth += line.matches('{').count() as i32 - line.matches('}').count() as i32;

        for scope in [&mut async_fn, &mut test_code, &mut spawn_blocking]
            .into_iter()
            .flatten()
        {
            if depth > scope.depth {
                scope.armed = true;
            }
        }
        for slot in [&mut async_fn, &mut test_code, &mut spawn_blocking] {
            if slot.as_ref().is_some_and(|s| s.is_closed(depth)) {
                *slot = None;
            }
        }
    }

    violations
}

/// Scan every `.rs` file under `search_roots` for blocking-call violations,
/// returning `relative/path:line: text` entries relative to `root`.
pub fn async_path_violations(
    root: &Path,
    search_roots: &[PathBuf],
    needles: &[&str],
) -> Vec<String> {
    let mut sources = Vec::new();
    for dir in search_roots {
        rust_sources(dir, &mut sources);
    }
    sources.sort();

    assert!(
        !sources.is_empty(),
        "source scan found no .rs files under {} — the guard is not actually \
         scanning anything and would pass vacuously",
        root.display()
    );

    let mut violations = Vec::new();
    for path in &sources {
        let Ok(source) = std::fs::read_to_string(path) else {
            continue;
        };
        let relative = path.strip_prefix(root).unwrap_or(path);
        for (line, text) in blocking_calls(&source, needles) {
            violations.push(format!("{}:{line}: {text}", relative.display()));
        }
    }
    violations
}
