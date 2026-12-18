//! Background index sync manager.
//!
//! Bridges Tracker SPARQL operations with the lexical (Tantivy) and semantic
//! (Fastembed) search indexes. Provides full rebuild and incremental sync.
//!
//! The design avoids GLib event loops (tracker-rs `Notifier` requires GLib) —
//! all sync is triggered explicitly by the MCP `rebuild_indexes` tool or the
//! `--rebuild-indexes` CLI flag.

use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::lexical::LexicalIndex;
use crate::semantic::SemanticIndex;
use zakhor_common::error::{ZakhorError, ZakhorResult};

/// Coordinates lexical + semantic index rebuild and incremental sync.
///
/// Wraps a [`LexicalIndex`] (thread-safe, `&self` methods) and a
/// [`SemanticIndex`] (requires `&mut self`, protected by a `Mutex`).
///
/// **The semantic index is initialized lazily** (via `OnceLock`) — either
/// by a background task spawned at startup or by `get_or_init` on first
/// use. This avoids blocking server startup on model download/load.
pub struct IndexSyncManager {
    pub lexical: LexicalIndex,
    db_path: std::path::PathBuf,
    models_cache_dir: std::path::PathBuf,
    semantic: OnceLock<Mutex<SemanticIndex>>,
    rebuild_in_progress: Mutex<bool>,
    last_rebuild_finished_at_ms: Mutex<Option<u64>>,
    last_rebuild_error: Mutex<Option<String>>,
    embedding_enabled: bool,
}

impl std::fmt::Debug for IndexSyncManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IndexSyncManager").finish()
    }
}

impl IndexSyncManager {
    /// Create or open both indexes at `db_path`.
    ///
    /// The lexical index lives at `<db-path>/lexical/`, the semantic index
    /// lives at `<db-path>/semantic/`. An existing index is opened (not
    /// overwritten) — call [`rebuild_all`](Self::rebuild_all) to re-index
    /// from Tracker.
    pub fn new(
        db_path: &Path,
        embedding_enabled: bool,
        models_cache_dir: std::path::PathBuf,
    ) -> ZakhorResult<Self> {
        let lexical = LexicalIndex::new(db_path)?;
        Ok(Self {
            lexical,
            db_path: db_path.to_path_buf(),
            models_cache_dir,
            semantic: OnceLock::new(),
            rebuild_in_progress: Mutex::new(false),
            last_rebuild_finished_at_ms: Mutex::new(None),
            last_rebuild_error: Mutex::new(None),
            embedding_enabled,
        })
    }

    /// Ensure the semantic index is initialized, loading any persisted snapshot.
    ///
    /// Initialization is lazy: the embedding model is only loaded once a caller
    /// actually needs semantic search. The first such call pays the model-load
    /// cost; later calls reuse the initialized cell. Model-load failures are
    /// returned as errors rather than panicking, so a missing or corrupt model
    /// degrades search instead of taking down the caller.
    fn ensure_semantic(&self) -> ZakhorResult<std::sync::MutexGuard<'_, SemanticIndex>> {
        if !self.embedding_enabled {
            return Err(
                ZakhorError::Internal("Embeddings are disabled via config".to_string()).into(),
            );
        }
        if self.semantic.get().is_none() {
            let span = tracing::info_span!(
                "semantic_lazy_init",
                model = "BGESmallENV15",
                cache = %self.models_cache_dir.display(),
            );
            let _enter = span.enter();
            let sem = SemanticIndex::new(&self.db_path, &self.models_cache_dir)
                .map_err(|e| ZakhorError::Internal(format!("Semantic index init failed: {e}")))?;
            // A concurrent caller may have won the race; either value is
            // equivalent, and `set` reports whether this one was stored.
            let _ = self.semantic.set(Mutex::new(sem));
        }
        self.semantic
            .get()
            .ok_or_else(|| ZakhorError::Internal("Semantic index unavailable".to_string()))?
            .lock()
            .map_err(|e| ZakhorError::Internal(format!("Semantic lock poisoned: {e}")))
            .map_err(Into::into)
    }

    /// Full rebuild: delete all docs from both indexes, re-query every
    /// indexable record from Tracker, re-index both Tantivy and Fastembed,
    /// then snapshot the semantic index to disk.
    ///
    /// Updates `rebuild_in_progress`, `last_rebuild_finished_at_ms` and
    /// `last_rebuild_error` automatically. Returns immediately with `Err` if a
    /// rebuild is already in progress.
    pub fn rebuild_all(&self, conn: &tracker::SparqlConnection) -> ZakhorResult<()> {
        let mut guard = self
            .rebuild_in_progress
            .lock()
            .map_err(|e| ZakhorError::Internal(format!("Rebuild progress lock poisoned: {e}")))?;
        if *guard {
            return Err(ZakhorError::Internal("Rebuild already in progress".to_string()).into());
        }
        *guard = true;

        let result = (|| -> ZakhorResult<()> {
            // Lexical rebuild — uses &self, no mutex
            self.lexical.rebuild_from_tracker(conn)?;

            // Semantic rebuild — lazy-init the model on first call
            if self.embedding_enabled {
                let mut guard = self.ensure_semantic()?;
                guard
                    .rebuild_from_tracker(conn)
                    .map_err(|e| ZakhorError::Internal(format!("Semantic rebuild failed: {e}")))?;
                guard
                    .snapshot()
                    .map_err(|e| ZakhorError::Internal(format!("Semantic snapshot failed: {e}")))?;
            }

            // Record the finish timestamp and error state
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64;
            if let Ok(mut ts) = self.last_rebuild_finished_at_ms.lock() {
                *ts = Some(now);
            }
            if let Ok(mut err) = self.last_rebuild_error.lock() {
                *err = None;
            }

            Ok(())
        })();

        if result.is_err()
            && let Ok(mut err) = self.last_rebuild_error.lock()
        {
            *err = Some("last rebuild attempt failed".to_string());
        }

        *guard = false;
        drop(guard);

        result
    }

    /// Whether semantic (embedding) search is enabled by configuration.
    ///
    /// When `false`, hybrid search silently degrades to lexical-only; callers
    /// should surface that to the user rather than implying full recall.
    pub fn semantic_enabled(&self) -> bool {
        self.embedding_enabled
    }

    /// Number of vectors in the semantic index (0 if not yet initialized or disabled).
    pub fn semantic_len(&self) -> usize {
        if !self.embedding_enabled {
            return 0;
        }
        self.semantic
            .get()
            .and_then(|m| m.lock().ok().map(|g| g.len()))
            .unwrap_or(0)
    }

    /// Search the semantic index (lazy-init safe, returns empty vec if disabled).
    ///
    /// Embedding/lookup failures are surfaced as errors rather than silently
    /// degrading to no results. Disabled + uninitialized both yield an empty
    /// result set the caller treats as lexical-only.
    pub fn semantic_search(
        &self,
        query: &str,
        limit: usize,
    ) -> ZakhorResult<Vec<crate::ScoredDoc>> {
        if !self.embedding_enabled {
            return Ok(Vec::new());
        }
        let mut guard = self.ensure_semantic()?;
        Ok(guard
            .search(query, limit)
            .map_err(|e| ZakhorError::Internal(format!("Semantic search failed: {e}")))?)
    }

    /// Returns `true` if a full-index rebuild is currently running.
    pub fn is_rebuild_in_progress(&self) -> bool {
        self.rebuild_in_progress.lock().map(|g| *g).unwrap_or(false)
    }

    /// Returns the error from the last full rebuild attempt, or `None` when
    /// the last attempt succeeded (or none has run yet).
    pub fn last_rebuild_error(&self) -> Option<String> {
        self.last_rebuild_error.lock().ok().and_then(|g| g.clone())
    }

    /// Returns the UNIX-millis timestamp of the last completed rebuild, or
    /// `None` if no rebuild has finished yet.
    pub fn last_rebuild_ms(&self) -> Option<u64> {
        self.last_rebuild_finished_at_ms
            .lock()
            .ok()
            .and_then(|g| *g)
    }

    /// Incremental sync: add or update a single observation in both indexes.
    ///
    /// `entity_refs` is a comma-separated list of entity URIs stored in the
    /// lexical index for future entity-aware search.
    ///
    /// Re-adding the same id upserts rather than duplicates, and the semantic
    /// index is snapshotted so incremental state survives a restart.
    pub fn sync_observation(
        &self,
        id: &str,
        text: &str,
        entity_refs: &[String],
    ) -> ZakhorResult<()> {
        self.sync_document(id, text, entity_refs, crate::rebuild::DocKind::Observation)
    }

    /// Incremental sync for one decision: both indexes, tagged as a
    /// `decision` doc so search can return typed decision cards (#116).
    pub fn sync_decision(&self, id: &str, text: &str) -> ZakhorResult<()> {
        self.sync_document(id, text, &[], crate::rebuild::DocKind::Decision)
    }

    /// Shared incremental sync body: one doc into both indexes with a kind.
    fn sync_document(
        &self,
        id: &str,
        text: &str,
        entity_refs: &[String],
        kind: crate::rebuild::DocKind,
    ) -> ZakhorResult<()> {
        // Lexical add — &self, no mutex
        self.lexical.add(id, text, entity_refs, kind.as_str())?;

        // Semantic add — lazy-init the model on first call
        if self.embedding_enabled {
            let mut guard = self.ensure_semantic()?;
            guard
                .add(id, text)
                .map_err(|e| ZakhorError::Internal(format!("Semantic add failed: {e}")))?;
            // Snapshot after every incremental change so restart parity holds.
            guard
                .snapshot()
                .map_err(|e| ZakhorError::Internal(format!("Semantic snapshot failed: {e}")))?;
        }

        Ok(())
    }

    /// Remove a document from both indexes by id and snapshot the semantic
    /// index, so a superseded decision disappears from search immediately.
    pub fn remove_document(&self, id: &str) -> ZakhorResult<()> {
        self.lexical.delete(id)?;

        if self.embedding_enabled {
            let mut guard = self.ensure_semantic()?;
            guard.remove(id);
            guard
                .snapshot()
                .map_err(|e| ZakhorError::Internal(format!("Semantic snapshot failed: {e}")))?;
        }

        Ok(())
    }
}
