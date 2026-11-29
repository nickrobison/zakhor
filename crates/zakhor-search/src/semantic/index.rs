use super::simd::cosine_similarity;
use crate::semantic::ScoredDoc;
use fastembed::{EmbeddingModel, InitOptions, TextEmbedding};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Version of the persisted semantic snapshot format.
///
/// Bump when the on-disk layout changes so stale snapshots can be detected and
/// discarded rather than misread.
const SNAPSHOT_VERSION: u32 = 1;

/// A stored document: its id, its embedding, and the text it was derived from.
///
/// The text is retained so that [`ScoredDoc`] results can carry their content.
/// Without it a semantic hit can only report an opaque id.
pub(crate) type SemanticEntry = (String, Vec<f32>, String);

/// Versioned envelope for the persisted semantic vector snapshot.
#[derive(Serialize, Deserialize, Clone, Debug)]
struct SemanticSnapshot {
    version: u32,
    vectors: Vec<SemanticEntry>,
}

/// Rank `entries` against `query_vec` by cosine similarity, best first.
///
/// Pure function: no model required, so it is directly unit-testable.
pub(crate) fn rank_by_similarity(
    entries: &[SemanticEntry],
    query_vec: &[f32],
    limit: usize,
) -> Vec<ScoredDoc> {
    let mut scored: Vec<ScoredDoc> = entries
        .iter()
        .map(|(id, vec, text)| ScoredDoc {
            id: id.clone(),
            score: cosine_similarity(query_vec, vec),
            text: text.clone(),
        })
        .collect();

    scored.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    scored.truncate(limit);
    scored
}

/// In-memory semantic vector index using `fastembed` for local CPU embeddings.
///
/// Uses `BAAI/bge-small-en-v1.5` (384-dim) by default. Snapshots are persisted
/// to `<db-path>/semantic/vectors.bin` via bincode. This index is a *derived
/// projection* — the Tracker SPARQL store remains the source of truth.
pub struct SemanticIndex {
    model: TextEmbedding,
    vectors: Vec<SemanticEntry>,
    snapshot_path: PathBuf,
}

impl SemanticIndex {
    /// Create a new index at `db_path`, loading the model and any existing snapshot.
    ///
    /// `models_cache_dir` is the shared, XDG-conventional model cache directory
    /// used by both FastEmbed and GLiNER (`$XDG_CACHE_HOME/zakhor/models` by
    /// default). The snapshot directory `<db-path>/semantic/` is created if
    /// missing.
    pub fn new(db_path: &Path, models_cache_dir: &Path) -> Result<Self, String> {
        let snapshot_path = db_path.join("semantic").join("vectors.bin");
        let cache_dir = models_cache_dir.to_path_buf();
        let semantic_dir = snapshot_path
            .parent()
            .expect("snapshot path must have parent directory");
        std::fs::create_dir_all(semantic_dir)
            .map_err(|e| format!("Failed to create semantic dir: {}", e))?;
        std::fs::create_dir_all(&cache_dir)
            .map_err(|e| format!("Failed to create model cache dir: {}", e))?;

        tracing::info!("Initialising ONNX inference session (this may take ~30 s on first run)");
        let model = TextEmbedding::try_new(
            InitOptions::new(EmbeddingModel::BGESmallENV15)
                .with_cache_dir(cache_dir)
                .with_execution_providers(vec![ort::ep::CPU::default().build()])
                .with_intra_threads(1)
                .with_show_download_progress(true),
        )
        .map_err(|e| format!("Failed to init embedding model: {}", e))?;
        tracing::info!("ONNX inference session ready");

        let mut index = Self {
            model,
            vectors: Vec::new(),
            snapshot_path,
        };

        if index.snapshot_path.exists() {
            // A snapshot written by an older build may use an incompatible
            // layout. This index is a derived projection — Tracker remains the
            // source of truth — so start empty and let `rebuild_indexes`
            // repopulate rather than refusing to start.
            if let Err(e) = index.load() {
                tracing::warn!(
                    path = %index.snapshot_path.display(),
                    error = %e,
                    "Could not load semantic snapshot; starting empty. Run rebuild_indexes to repopulate."
                );
            }
        }

        Ok(index)
    }

    /// Embed `text` and store the vector under `id`.
    ///
    /// Idempotent: re-adding the same `id` replaces the existing entry rather
    /// than appending a duplicate.
    pub fn add(&mut self, id: &str, text: &str) -> Result<(), String> {
        let embeddings = self
            .model
            .embed(vec![text.to_string()], None)
            .map_err(|e| format!("Embedding failed: {}", e))?;
        let embedding = embeddings
            .into_iter()
            .next()
            .ok_or_else(|| format!("Embedding failed: no vector produced for {}", id))?;
        if let Some(existing) = self.vectors.iter_mut().find(|(eid, _, _)| eid == id) {
            existing.0 = id.to_string();
            existing.1 = embedding;
            existing.2 = text.to_string();
        } else {
            self.vectors
                .push((id.to_string(), embedding, text.to_string()));
        }
        Ok(())
    }

    /// Remove the entry for `id`, if present.
    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.vectors.len();
        self.vectors.retain(|(eid, _, _)| eid != id);
        self.vectors.len() != before
    }

    /// Drop all entries.
    pub fn clear(&mut self) {
        self.vectors.clear();
    }

    /// Search the index by cosine similarity.
    ///
    /// Returns up to `limit` results sorted by descending score.
    /// Returns an empty vec when the index is empty. Embedding failures are
    /// surfaced as errors rather than silently degrading to no results.
    pub fn search(&mut self, query: &str, limit: usize) -> Result<Vec<ScoredDoc>, String> {
        if self.vectors.is_empty() {
            return Ok(Vec::new());
        }

        let query_vec = self
            .model
            .embed(vec![query.to_string()], None)
            .map_err(|e| format!("Embedding failed: {}", e))?;
        let query_vec = query_vec
            .into_iter()
            .next()
            .ok_or_else(|| format!("Embedding failed: no vector produced for query {}", query))?;

        Ok(rank_by_similarity(&self.vectors, &query_vec, limit))
    }

    /// Number of vectors currently in the index.
    pub fn len(&self) -> usize {
        self.vectors.len()
    }

    /// Returns `true` when the index has no vectors.
    #[allow(dead_code)]
    pub fn is_empty(&self) -> bool {
        self.vectors.is_empty()
    }

    /// Persist the vector index to disk via bincode.
    ///
    /// The write is versioned and atomic (temp file + rename) so a crash or an
    /// older build never leaves a half-written snapshot behind.
    pub fn snapshot(&self) -> Result<(), String> {
        let snapshot = SemanticSnapshot {
            version: SNAPSHOT_VERSION,
            vectors: self.vectors.clone(),
        };
        let data = bincode::serialize(&snapshot).map_err(|e| format!("Serialize failed: {}", e))?;
        let tmp_path = self.snapshot_path.with_file_name("vectors.bin.tmp");
        std::fs::write(&tmp_path, data).map_err(|e| format!("Write snapshot failed: {}", e))?;
        std::fs::rename(&tmp_path, &self.snapshot_path)
            .map_err(|e| format!("Rename snapshot failed: {}", e))?;
        Ok(())
    }

    /// Restore the vector index from a versioned bincode snapshot on disk.
    ///
    /// A missing, unreadable, or version-mismatched snapshot is an error so the
    /// caller can start from an empty index rather than misreading stale data.
    pub fn load(&mut self) -> Result<(), String> {
        let data = std::fs::read(&self.snapshot_path)
            .map_err(|e| format!("Read snapshot failed: {}", e))?;
        let snapshot: SemanticSnapshot =
            bincode::deserialize(&data).map_err(|e| format!("Deserialize failed: {}", e))?;
        if snapshot.version != SNAPSHOT_VERSION {
            return Err(format!(
                "Snapshot version mismatch: expected {}, found {}",
                SNAPSHOT_VERSION, snapshot.version
            ));
        }
        self.vectors = snapshot.vectors;
        Ok(())
    }

    /// Rebuild the entire index from the Tracker SPARQL store.
    ///
    /// Clears all existing vectors, re-reads every indexable record
    /// (observations and decisions), and re-embeds each one.
    pub fn rebuild_from_tracker(&mut self, conn: &tracker::SparqlConnection) -> Result<(), String> {
        self.vectors.clear();

        let docs = crate::rebuild::fetch_all(conn)
            .map_err(|e| format!("Failed to read indexable documents: {e}"))?;

        for doc in docs {
            self.add(&doc.id, &doc.text)?;
        }

        Ok(())
    }
}
