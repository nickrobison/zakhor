//! Shared test helpers for integration tests that build a real Tracker store.

/// Build a real Tracker store in a temp dir (same as the app's test harness).
pub fn test_store(tag: &str) -> tracker::SparqlConnection {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let path = std::env::temp_dir().join(format!(
        "zakhor-test-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&path);
    zakhor_storage::tracker_db::init_db(
        path.to_str().expect("utf-8 temp path"),
        &zakhor_common::config::extraction_defaults::default_relation_labels(),
    )
    .expect("init test db")
}
