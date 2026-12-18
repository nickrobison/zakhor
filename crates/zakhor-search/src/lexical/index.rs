//! Tantivy-based lexical full-text search index.
//!
//! This is a **derived projection** of GNOME Tracker data — Tracker is the
//! source of truth; this index provides BM25 keyword search over memory text.
//! The index lives at `<db-path>/lexical/` and is rebuilt from Tracker on
//! demand via [`LexicalIndex::rebuild_from_tracker`].

use std::path::{Path, PathBuf};

use tantivy::collector::TopDocs;
use tantivy::query::QueryParser;
use tantivy::schema::*;
use tantivy::{Index, IndexWriter, TantivyDocument, doc};

use crate::semantic::ScoredDoc;
use zakhor_common::error::{ZakhorError, ZakhorResult};

/// Lexical BM25 search index backed by Tantivy.
///
/// Wraps a Tantivy index with four fields:
/// - `id`: STRING + STORED (not tokenized, retrievable)
/// - `text`: TEXT + STORED (tokenized for BM25, retrievable)
/// - `entity_refs`: STRING + STORED (comma-separated entity URIs)
/// - `kind`: STRING + STORED (document type: observation/decision)
pub struct LexicalIndex {
    index: Index,
    index_path: PathBuf,
    id_field: Field,
    text_field: Field,
    entity_refs_field: Field,
    kind_field: Field,
}

impl LexicalIndex {
    /// Schema version marker file name written into the index directory.
    const SCHEMA_VERSION_MARKER: &'static str = "schema_version";

    /// Version of the lexical index schema this build understands.
    ///
    /// Bumped when the field set or field types change; a mismatch triggers
    /// index recreation (the index is a derived projection of Tracker).
    const SCHEMA_VERSION: &'static str = "2";
}

impl std::fmt::Debug for LexicalIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LexicalIndex")
            .field("index_path", &self.index_path)
            .finish()
    }
}

impl LexicalIndex {
    /// Build the Tantivy schema for the lexical index.
    fn build_schema() -> Schema {
        let mut builder = Schema::builder();
        builder.add_text_field("id", STRING | STORED);
        builder.add_text_field("text", TEXT | STORED);
        builder.add_text_field("entity_refs", STRING | STORED);
        builder.add_text_field("kind", STRING | STORED);
        builder.build()
    }

    /// Create or open a Tantivy index at `<db-path>/lexical/`.
    ///
    /// If the directory exists, the existing index is opened and its schema
    /// version is validated against [`LexicalIndex::SCHEMA_VERSION`]. A missing,
    /// unreadable, or version-mismatched index is recreated (empty) so a corrupt
    /// or stale index degrades to a rebuild rather than refusing to serve —
    /// the index is a derived projection of Tracker, which stays source of truth.
    pub fn new(db_path: &Path) -> ZakhorResult<Self> {
        let index_path = db_path.join("lexical");
        let schema = Self::build_schema();

        let index: Index = if index_path.exists() {
            let version_ok = std::fs::read_to_string(index_path.join(Self::SCHEMA_VERSION_MARKER))
                .map(|v| v.trim() == Self::SCHEMA_VERSION)
                .unwrap_or(false);
            if !version_ok {
                tracing::warn!(
                    path = %index_path.display(),
                    expected = Self::SCHEMA_VERSION,
                    "Lexical index schema version mismatch or missing marker; recreating index"
                );
                let _ = std::fs::remove_dir_all(&index_path);
                std::fs::create_dir_all(&index_path)?;
                Index::create_in_dir(&index_path, schema.clone()).map_err(|e| {
                    ZakhorError::Internal(format!("Failed to create Tantivy index: {e}"))
                })?;
                std::fs::write(
                    index_path.join(Self::SCHEMA_VERSION_MARKER),
                    Self::SCHEMA_VERSION,
                )
                .map_err(|e| {
                    ZakhorError::Internal(format!("Failed to write schema version: {e}"))
                })?;
            }
            Index::open_in_dir(&index_path)
                .map_err(|e| ZakhorError::Internal(format!("Failed to open Tantivy index: {e}")))?
        } else {
            std::fs::create_dir_all(&index_path)
                .map_err(|e| ZakhorError::Internal(format!("Failed to create index dir: {e}")))?;
            let index = Index::create_in_dir(&index_path, schema).map_err(|e| {
                ZakhorError::Internal(format!("Failed to create Tantivy index: {e}"))
            })?;
            std::fs::write(
                index_path.join(Self::SCHEMA_VERSION_MARKER),
                Self::SCHEMA_VERSION,
            )
            .map_err(|e| ZakhorError::Internal(format!("Failed to write schema version: {e}")))?;
            index
        };

        let schema = index.schema();
        let id_field = schema
            .get_field("id")
            .map_err(|e| ZakhorError::Internal(format!("Schema missing id field: {e}")))?;
        let text_field = schema
            .get_field("text")
            .map_err(|e| ZakhorError::Internal(format!("Schema missing text field: {e}")))?;
        let entity_refs_field = schema
            .get_field("entity_refs")
            .map_err(|e| ZakhorError::Internal(format!("Schema missing entity_refs field: {e}")))?;
        let kind_field = schema
            .get_field("kind")
            .map_err(|e| ZakhorError::Internal(format!("Schema missing kind field: {e}")))?;

        Ok(Self {
            index,
            index_path,
            id_field,
            text_field,
            entity_refs_field,
            kind_field,
        })
    }

    /// Add a single document to the index, replacing any existing entry with
    /// the same `id` (idempotent upsert).
    ///
    /// The document is immediately committed so it becomes visible to
    /// subsequent searches. `entity_refs` is stored as a comma-separated
    /// string of entity URIs.
    pub fn add(
        &self,
        id: &str,
        text: &str,
        entity_refs: &[String],
        kind: &str,
    ) -> ZakhorResult<()> {
        let mut writer: IndexWriter = self
            .index
            .writer(50_000_000)
            .map_err(|e| ZakhorError::Internal(format!("Failed to create writer: {e}")))?;

        writer.delete_term(Term::from_field_text(self.id_field, id));
        let refs = entity_refs.join(",");
        writer.add_document(doc!(
            self.id_field => id,
            self.text_field => text,
            self.entity_refs_field => refs,
            self.kind_field => kind,
        ))?;
        writer
            .commit()
            .map_err(|e| ZakhorError::Internal(format!("Failed to commit: {e}")))?;

        Ok(())
    }

    /// Delete the document with the given `id`, if present.
    pub fn delete(&self, id: &str) -> ZakhorResult<()> {
        let mut writer: IndexWriter = self
            .index
            .writer(50_000_000)
            .map_err(|e| ZakhorError::Internal(format!("Failed to create writer: {e}")))?;

        writer.delete_term(Term::from_field_text(self.id_field, id));
        writer
            .commit()
            .map_err(|e| ZakhorError::Internal(format!("Failed to commit: {e}")))?;

        Ok(())
    }

    /// Search the index with BM25 ranking.
    ///
    /// Returns up to `limit` scored documents sorted by decreasing relevance.
    pub fn search(&self, query_str: &str, limit: usize) -> ZakhorResult<Vec<ScoredDoc>> {
        let reader = self
            .index
            .reader()
            .map_err(|e| ZakhorError::Internal(format!("Failed to create reader: {e}")))?;
        reader
            .reload()
            .map_err(|e| ZakhorError::Internal(format!("Failed to reload reader: {e}")))?;
        let searcher = reader.searcher();

        let query_parser = QueryParser::for_index(&self.index, vec![self.text_field]);
        let query = query_parser
            .parse_query(query_str)
            .map_err(|e| ZakhorError::Internal(format!("Failed to parse query: {e}")))?;

        let top_docs = searcher
            .search(&query, &TopDocs::with_limit(limit))
            .map_err(|e| ZakhorError::Internal(format!("Search failed: {e}")))?;

        let mut results = Vec::with_capacity(top_docs.len());
        for (score, doc_address) in top_docs {
            let tantivy_doc = searcher
                .doc::<TantivyDocument>(doc_address)
                .map_err(|e| ZakhorError::Internal(format!("Failed to fetch doc: {e}")))?;

            let id = tantivy_doc
                .get_first(self.id_field)
                .and_then(|v| v.as_str())
                .ok_or_else(|| ZakhorError::Internal("Missing id field in document".into()))?
                .to_string();

            let text = tantivy_doc
                .get_first(self.text_field)
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();

            let kind = tantivy_doc
                .get_first(self.kind_field)
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());

            results.push(ScoredDoc {
                id,
                score: score.into(),
                text,
                kind,
            });
        }

        Ok(results)
    }

    /// The stored `kind` for one document id, if the doc is in the index.
    ///
    /// The fusion layer uses this to type semantic-only hits, which cannot
    /// know their own kind.
    pub fn kind_of(&self, id: &str) -> ZakhorResult<Option<String>> {
        let reader = self
            .index
            .reader()
            .map_err(|e| ZakhorError::Internal(format!("Failed to create reader: {e}")))?;
        reader
            .reload()
            .map_err(|e| ZakhorError::Internal(format!("Failed to reload reader: {e}")))?;
        let searcher = reader.searcher();

        let query_parser = QueryParser::for_index(&self.index, vec![self.id_field]);
        let query = query_parser
            .parse_query(id)
            .map_err(|e| ZakhorError::Internal(format!("Failed to parse query: {e}")))?;

        let top_docs = searcher
            .search(&query, &TopDocs::with_limit(1))
            .map_err(|e| ZakhorError::Internal(format!("Search failed: {e}")))?;

        Ok(top_docs.first().and_then(|(_, doc_address)| {
            let tantivy_doc = searcher.doc::<TantivyDocument>(*doc_address).ok()?;
            tantivy_doc
                .get_first(self.kind_field)
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
        }))
    }

    /// Number of documents currently in the index.
    ///
    /// Returns an error if the reader cannot be opened; callers surface that
    /// rather than reporting a silent zero-document index.
    pub fn num_docs(&self) -> ZakhorResult<u64> {
        let reader = self
            .index
            .reader()
            .map_err(|e| ZakhorError::Internal(format!("Failed to create reader: {e}")))?;
        let searcher = reader.searcher();
        Ok(searcher
            .segment_readers()
            .iter()
            .map(|sr| sr.num_docs() as u64)
            .sum())
    }

    /// Rebuild the entire index from Tracker SPARQL data.
    ///
    /// This deletes all existing documents and re-indexes every indexable
    /// record: observations (`nie:InformationElement`) and decisions
    /// (`zakhor:Decision`), whose text is projected from its `zakhor:`
    /// predicates. `entity_refs` is left empty — that field is reserved for
    /// future entity-linking enrichment.
    pub fn rebuild_from_tracker(&self, conn: &tracker::SparqlConnection) -> ZakhorResult<()> {
        let mut writer: IndexWriter = self
            .index
            .writer(50_000_000)
            .map_err(|e| ZakhorError::Internal(format!("Failed to create writer: {e}")))?;

        writer
            .delete_all_documents()
            .map_err(|e| ZakhorError::Internal(format!("Failed to clear index: {e}")))?;

        for doc in crate::rebuild::fetch_all(conn)? {
            writer.add_document(doc!(
                self.id_field => doc.id,
                self.text_field => doc.text,
                self.entity_refs_field => "",
                self.kind_field => doc.kind.as_str(),
            ))?;
        }

        writer
            .commit()
            .map_err(|e| ZakhorError::Internal(format!("Failed to commit rebuild: {e}")))?;

        Ok(())
    }
}
