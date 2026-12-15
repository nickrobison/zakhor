//! Guard for #101 (part B): Tracker SPARQL and search-index FFI must not run
//! on the async runtime.
//!
//! The Tracker FFI (`conn.query`, cursor iteration, cursor column reads) and
//! the Tantivy index APIs (`lexical.search`, `rebuild_all`) are blocking
//! calls: they wait on the Tracker miner/fs daemon or do synchronous I/O, and
//! running them inside an `async fn` stalls a tokio worker for the duration.
//! Issue #101 part B wrapped every handler-side call in
//! `tokio::task::spawn_blocking`; this test fails the build if anyone
//! reintroduces a raw call on an async path.
//!
//! Like `blocking_fs_on_async_path.rs` (#60), the detector is deliberately
//! permissive and purely lexical:
//! - it does not flag the calls in plain `fn`s — service-layer functions such
//!   as `service::traverse_graph` or `tool_capture::capture_tool_call` are
//!   synchronous by design and only block a runtime worker when a handler
//!   calls them inline, which the scanner cannot see. The handlers themselves
//!   wrap those calls in `spawn_blocking`; a call appearing lexically inside
//!   an `async fn` body therefore always means an inline (unwrapped) call.
//! - it skips `#[cfg(test)]`/`#[test]` code and everything inside a
//!   `spawn_blocking` closure region, because neither blocks a runtime worker.

use std::path::{Path, PathBuf};

/// Call shapes that perform blocking FFI when they appear lexically inside an
/// `async fn` body.
const FFI_PATTERNS: [&str; 5] = [
    // Tracker SPARQL query (SparqlConnection::query).
    ".query(",
    // Tracker cursor iteration (SparqlCursorExtManual::next).
    ".next(None::<&gio::Cancellable>)",
    // Tracker cursor column read.
    "cursor.string(",
    // Tantivy lexical/semantic index search.
    ".search(",
    // Full index rebuild from Tracker.
    "rebuild_all(",
];

/// Recursively collect every `.rs` file under `dir`, skipping build output.
fn rust_sources(dir: &Path, out: &mut Vec<PathBuf>) {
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
    /// `depth < s.depth` catches a scope that never opened a body at all;
    /// `armed && depth <= s.depth` catches a real body closing back to its
    /// opening depth (the same depth a bare attribute sits at, which is why
    /// `armed` is required before an equality pop).
    fn is_closed(&self, depth: i32) -> bool {
        depth < self.depth || (self.armed && depth <= self.depth)
    }
}

/// Report `(line_number, line)` for each FFI call pattern that sits inside an
/// `async fn` body, is not test code, and is not inside a `spawn_blocking`
/// closure.
///
/// Brace-depth tracking is enough here: `async fn` bodies, `#[cfg(test)]`
/// modules, and `spawn_blocking` closures all delimit themselves with braces we
/// can watch unwind. It is not a Rust parser, and it does not need to be — the
/// failure it must catch (someone calling Tracker or an index API directly in a
/// handler) always shows up as a call lexically inside an async body.
fn blocking_ffi_calls(source: &str) -> Vec<(usize, String)> {
    let mut violations = Vec::new();

    let mut async_fn: Option<Scope> = None;
    let mut test_code: Option<Scope> = None;
    let mut spawn_blocking: Option<Scope> = None;
    let mut depth: i32 = 0;

    for (idx, line) in source.lines().enumerate() {
        let trimmed = line.trim_start();

        // Record scopes *before* applying this line's braces, so a one-line
        // `async fn foo() { conn.query(..) }` is attributed correctly.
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
        if on_async_path {
            for pattern in FFI_PATTERNS {
                if line.contains(pattern) {
                    violations.push((idx + 1, line.trim().to_string()));
                    break;
                }
            }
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

#[test]
fn no_blocking_ffi_calls_on_async_paths() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut sources = Vec::new();
    rust_sources(&root.join("crates/zakhor-api/src"), &mut sources);
    sources.sort();

    assert!(
        !sources.is_empty(),
        "source scan found no .rs files under {} — the guard is not actually \
         scanning anything and would pass vacuously",
        root.join("crates/zakhor-api/src").display()
    );

    let mut violations = Vec::new();
    for path in &sources {
        let Ok(source) = std::fs::read_to_string(path) else {
            continue;
        };
        let relative = path.strip_prefix(root).unwrap_or(path);
        for (line, text) in blocking_ffi_calls(&source) {
            violations.push(format!("{}:{line}: {text}", relative.display()));
        }
    }

    assert!(
        violations.is_empty(),
        "found {} blocking Tracker/index FFI call(s) on an async path, which \
         stall a tokio runtime worker for the duration of the call:\n\n{}\n\n\
         Wrap the call in `tokio::task::spawn_blocking` (clone owned data into \
         the closure) and await it. See #101.",
        violations.len(),
        violations.join("\n")
    );
}

#[test]
fn detector_flags_ffi_inside_an_async_fn() {
    // The guard is only worth having if it actually fails. Each pattern shape
    // must be reported when it appears in an async fn body.
    let cases = [
        (
            "async fn handler() {\n    let cursor = conn.query(&sparql, None::<&gio::Cancellable>)?;\n}\n",
            ".query(",
        ),
        (
            "async fn handler() {\n    while cursor.next(None::<&gio::Cancellable>)? {}\n}\n",
            ".next(",
        ),
        (
            "async fn handler() {\n    let s = cursor.string(0).unwrap_or_default();\n}\n",
            "cursor.string(",
        ),
        (
            "async fn handler() {\n    let docs = mgr.lexical.search(q, 10)?;\n}\n",
            ".search(",
        ),
        (
            "async fn handler() {\n    mgr.rebuild_all(&conn)?;\n}\n",
            "rebuild_all(",
        ),
    ];
    for (source, label) in cases {
        assert_eq!(
            blocking_ffi_calls(source).len(),
            1,
            "missed FFI call ({label}) inside a multi-line async fn"
        );
    }

    let single_line = "async fn handler() { conn.query(&q, None::<&gio::Cancellable>)?; }\n";
    assert_eq!(
        blocking_ffi_calls(single_line).len(),
        1,
        "missed FFI inside a one-line async fn"
    );
}

#[test]
fn detector_allows_sync_test_and_spawn_blocking_contexts() {
    // Plain sync fn: no runtime worker to block.
    assert!(
        blocking_ffi_calls(
            "fn helper(conn: &SparqlConnection) {\n    let c = conn.query(&q, None::<&gio::Cancellable>);\n}\n"
        )
        .is_empty()
    );

    // Test module.
    assert!(blocking_ffi_calls(
        "#[cfg(test)]\nmod tests {\n    async fn t() { let c = conn.query(&q, None::<&gio::Cancellable>); }\n}\n"
    )
    .is_empty());

    // Deliberately-blocking work handed to the blocking pool (#101).
    assert!(blocking_ffi_calls(
        "async fn handler() {\n    tokio::task::spawn_blocking(move || {\n        conn.query(&q, None::<&gio::Cancellable>)\n    }).await?;\n}\n"
    )
    .is_empty());

    // A wrapper that merely names a service fn is not itself an FFI call —
    // the lexical detector cannot see through it, and the sync service fn is
    // allowed to block inside a spawn_blocking region only.
    assert!(blocking_ffi_calls(
        "async fn handler() {\n    let r = crate::service::traverse_graph(&conn, &id, 1, &[])?;\n}\n"
    )
    .is_empty());
}
