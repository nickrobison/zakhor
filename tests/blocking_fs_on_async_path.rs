//! Guard for #60: `std::fs` must not block the async runtime.
//!
//! Migrating the existing `std::fs` call sites to `tokio::fs` turned out to be
//! mostly a non-change, because nearly all of them sit in genuinely synchronous
//! code (Tracker/Tantivy constructors, test fixtures, and the
//! `spawn_blocking` body that #71 introduced for model setup). The two sites
//! that were actually reachable from `async fn` were the `--ephemeral` temp-dir
//! setup in `main.rs`, and those are now `tokio::fs`.
//!
//! That leaves no runtime-blocking filesystem call in production code — but that
//! is a property worth *enforcing*, not one worth rediscovering later. This test
//! fails the build if anyone reintroduces `std::fs` on an async path, which is
//! the failure mode #60 is actually about.
//!
//! Deliberately permissive: it does not flag `std::fs` in plain `fn`s, in
//! `#[cfg(test)]` code, or inside a `spawn_blocking` closure, because none of
//! those block a runtime worker.

mod common;

use std::path::Path;

/// Call shapes that perform blocking filesystem I/O when they appear lexically
/// inside an `async fn` body.
const FS_PATTERNS: &[&str] = &["std::fs::"];

#[test]
fn no_blocking_std_fs_calls_on_async_paths() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let violations = common::async_path_violations(
        root,
        &[root.join("crates"), root.join("src")],
        FS_PATTERNS,
    );

    assert!(
        violations.is_empty(),
        "found {} `std::fs::` call(s) on an async path, which block a runtime \
         worker for the duration of the I/O:\n\n{}\n\nUse `tokio::fs` instead, or \
         move the work into `spawn_blocking` if it must be synchronous. \
         See #60.",
        violations.len(),
        violations.join("\n")
    );
}

#[test]
fn detector_flags_std_fs_inside_an_async_fn() {
    // The guard is only worth having if it actually fails. Both shapes below
    // must be reported.
    let multiline = "async fn handler() {\n    std::fs::write(\"a\", b\"b\")?;\n}\n";
    assert_eq!(
        common::blocking_calls(multiline, FS_PATTERNS).len(),
        1,
        "missed std::fs inside a multi-line async fn"
    );

    let single_line = "async fn handler() { std::fs::create_dir_all(p)?; }\n";
    assert_eq!(
        common::blocking_calls(single_line, FS_PATTERNS).len(),
        1,
        "missed std::fs inside a one-line async fn"
    );
}

#[test]
fn detector_allows_sync_test_and_spawn_blocking_contexts() {
    // Plain sync fn: no runtime worker to block.
    assert!(
        common::blocking_calls(
            "fn build() {\n    std::fs::write(\"a\", b\"b\")?;\n}\n",
            FS_PATTERNS,
        )
            .is_empty()
    );

    // Test module.
    assert!(common::blocking_calls(
        "#[cfg(test)]\nmod tests {\n    async fn t() { std::fs::write(\"a\", b\"b\").unwrap(); }\n}\n",
        FS_PATTERNS,
    )
        .is_empty());

    // Deliberately-sync work handed to the blocking pool (#71's model setup).
    assert!(common::blocking_calls(
        "async fn setup() {\n    spawn_blocking(|| {\n        std::fs::create_dir_all(p)?;\n    }).await?;\n}\n",
        FS_PATTERNS,
    )
        .is_empty());
}
