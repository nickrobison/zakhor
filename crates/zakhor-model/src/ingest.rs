//! Ingestion pipeline entry points.
//!
//! The stage bodies live in [`crate::pipeline::IngestionPipeline`]; this module
//! holds the public entry points. Both are async: the stages drive SPARQL
//! through an FFI-backed connection whose work belongs off the runtime, and
//! callers reach them from async tool handlers. A synchronous variant used to
//! live alongside these and had no callers.

use gio::Cancellable;
use std::sync::Arc;
use tracker::SparqlConnection;
use tracker::prelude::SparqlConnectionExtManual;

use crate::errors::IngestionError;
use crate::extraction::ExtractionPipeline;
use crate::pipeline::{IngestResult, IngestionPipeline, StoreObservationArgs};
use zakhor_common::vocab::ObservationUri;

impl IngestionPipeline {
    pub async fn ingest(
        &mut self,
        conn: Arc<SparqlConnection>,
        args: StoreObservationArgs,
        correlation_id: &str,
    ) -> Result<IngestResult, IngestionError> {
        let (entity_count, relation_count) = (args.entities.len(), args.relations.len());
        let prepared = self.prepare_ingest(args, correlation_id)?;

        // Stage 4: Persist + Index Sync (concurrent via tokio::join!)
        let persist_conn = conn.clone();
        let sync_manager = self.sync_manager.clone();
        let uuid_urn_for_sync = prepared.uuid_urn.clone();
        let text = prepared.text.clone();
        let entity_uris = prepared.entity_uris.clone();

        let persist_fut = tokio::task::spawn_blocking(move || {
            persist_conn
                .update(&prepared.sparql, None::<&Cancellable>)
                .map_err(|e| {
                    IngestionError::Persist(
                        format!("SPARQL update failed: {}", e),
                        "persist",
                        Some(Box::new(e)),
                    )
                })
        });

        let sync_fut = tokio::task::spawn_blocking(move || {
            if let Some(ref mgr) = sync_manager {
                mgr.sync_observation(&uuid_urn_for_sync, &text, &entity_uris)
                    .map_err(|e| {
                        IngestionError::Sync(format!("index sync failed: {}", e), "sync", None)
                    })
            } else {
                Ok(())
            }
        });

        let (persist_result, sync_result) = tokio::join!(persist_fut, sync_fut);

        // Handle persist result (must succeed — propagate errors)
        match persist_result {
            Err(join_err) => {
                return Err(IngestionError::Join(
                    format!("persist task panicked: {}", join_err),
                    "join",
                    Some(Box::new(join_err)),
                ));
            }
            Ok(Err(ingest_err)) => {
                tracing::error!(error = %ingest_err, "Stage 4 [persist] failed");
                return Err(ingest_err);
            }
            Ok(Ok(())) => {
                tracing::debug!("Stage 4 [persist] SPARQL update succeeded");
            }
        }

        // Handle sync result (must succeed — surface index errors to caller)
        match sync_result {
            Err(join_err) => {
                return Err(IngestionError::Join(
                    format!("index sync task panicked: {}", join_err),
                    "sync",
                    Some(Box::new(join_err)),
                ));
            }
            Ok(Err(sync_err)) => {
                return Err(sync_err);
            }
            Ok(Ok(())) => {
                tracing::debug!("Stage 4 [sync] index sync succeeded");
            }
        }

        // Stage 5: Track
        let triple_count = self.track_provenance(&prepared.uuid_urn, prepared.provenance_triples);

        Ok(IngestResult {
            // tracker generates this urn:uuid itself, so well-formedness is an
            // invariant here rather than untrusted input.
            observation_uri: ObservationUri::parse(prepared.uuid_urn)
                .expect("tracker-generated urn:uuid is always a well-formed IRI"),
            triple_count,
            entity_count,
            relation_count,
        })
    }

    pub async fn extract_and_ingest(
        &mut self,
        conn: Arc<SparqlConnection>,
        text: &str,
        extraction: &ExtractionPipeline,
        correlation_id: &str,
    ) -> Result<IngestResult, IngestionError> {
        // Extraction runs before the ingest stages, so without this check an
        // empty document reaches the ONNX graph and surfaces as a tensor
        // reshape failure from deep inside the runtime rather than as the
        // validation error it is.
        if text.trim().is_empty() {
            return Err(IngestionError::Validation(
                "observation text must not be empty".to_string(),
                "validate",
                None,
            ));
        }

        let text_len = text.len();

        let (entities, relations) = extraction
            .extract_entities_and_relations(text, correlation_id)
            .await
            .map_err(|e| {
                IngestionError::Build(
                    format!("extraction failed: {}", e),
                    "build",
                    Some(Box::new(e)),
                )
            })?;
        tracing::debug!(
            entity_count = entities.len(),
            relation_count = relations.len(),
            "NER+RE extraction complete (shared pass)"
        );

        let args = StoreObservationArgs {
            text: text.to_string(),
            entities,
            relations,
        };

        tracing::info!(
            text_len,
            entity_count = args.entities.len(),
            relation_count = args.relations.len(),
            "Starting 5-stage async ingest from extracted results"
        );
        self.ingest(conn, args, correlation_id).await
    }
}
