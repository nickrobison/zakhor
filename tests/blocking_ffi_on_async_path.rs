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

mod common;

use std::path::Path;

/// Call shapes that perform blocking FFI when they appear lexically inside an
/// `async fn` body.
const FFI_PATTERNS: &[&str] = &[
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

#[test]
fn no_blocking_ffi_calls_on_async_paths() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let violations = common::async_path_violations(
        root,
        &[root.join("crates/zakhor-api/src")],
        FFI_PATTERNS,
    );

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
            common::blocking_calls(source, FFI_PATTERNS).len(),
            1,
            "missed FFI call ({label}) inside a multi-line async fn"
        );
    }

    let single_line = "async fn handler() { conn.query(&q, None::<&gio::Cancellable>)?; }\n";
    assert_eq!(
        common::blocking_calls(single_line, FFI_PATTERNS).len(),
        1,
        "missed FFI inside a one-line async fn"
    );
}

#[test]
fn detector_allows_sync_test_and_spawn_blocking_contexts() {
    // Plain sync fn: no runtime worker to block.
    assert!(
        common::blocking_calls(
            "fn helper(conn: &SparqlConnection) {\n    let c = conn.query(&q, None::<&gio::Cancellable>);\n}\n",
            FFI_PATTERNS,
        )
            .is_empty()
    );

    // Test module.
    assert!(common::blocking_calls(
        "#[cfg(test)]\nmod tests {\n    async fn t() { let c = conn.query(&q, None::<&gio::Cancellable>); }\n}\n",
        FFI_PATTERNS,
    )
        .is_empty());

    // Deliberately-blocking work handed to the blocking pool (#101).
    assert!(common::blocking_calls(
        "async fn handler() {\n    tokio::task::spawn_blocking(move || {\n        conn.query(&q, None::<&gio::Cancellable>)\n    }).await?;\n}\n",
        FFI_PATTERNS,
    )
        .is_empty());

    // A wrapper that merely names a service fn is not itself an FFI call —
    // the lexical detector cannot see through it, and the sync service fn is
    // allowed to block inside a spawn_blocking region only.
    assert!(common::blocking_calls(
        "async fn handler() {\n    let r = crate::service::traverse_graph(&conn, &id, 1, &[])?;\n}\n",
        FFI_PATTERNS,
    )
        .is_empty());
}
