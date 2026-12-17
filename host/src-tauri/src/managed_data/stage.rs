//! Temporary v2 batch persistence and validation before publication.
use super::{
    apply_mutation_v2, contract_digest, generation_conflict, mutation_operation, now_epoch_seconds,
    receipt_result, request_digest, require_document_operation, require_operation, trim_receipts,
    validate_batch_declarations, validate_batch_record_operations, validate_document_metadata,
    validate_document_operation_input, validate_id, validate_mutation_id, validate_stage_id,
    validate_v2_state, ManagedDataDocument, ManagedDataReceipt, ManagedDataStage,
    ManagedDataStageDocument, ManagedDataStore, ManagedDataV2DocumentOperation,
    ManagedDataV2Envelope, ManagedDataV2Request, ManagedDocumentRecord, ManagedDocumentRecordView,
    MAX_MANAGED_DATA_BATCH_OPERATIONS, STORE_VERSION, V2_MAX_BATCH_APPEND_OPERATIONS,
    V2_MAX_CHUNK_BYTES, V2_MAX_STAGE_BYTES, V2_MAX_STAGE_DECODED_BYTES, V2_STAGE_TTL_SECONDS,
    V2_STORE_VERSION,
};
use crate::atomic_json::{load_json_document, persist_json_document, AtomicJsonError};
use crate::package::{HostManagedDataRef, ManagedDataOperation, ManagedDocumentOperation};
use app_host_kernel::ids::AppId;
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use chrono::Utc;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

impl ManagedDataStore {
    pub(super) fn persist_stage(
        &self,
        app_id: &AppId,
        stage: &ManagedDataStage,
    ) -> Result<(), String> {
        self.validate_stage_size(stage)?;
        persist_json_document(
            &self.stage_path(app_id),
            stage,
            "managed data v2 batch",
            self.writer.as_ref(),
        )
        .map_err(AtomicJsonError::into_message)
    }

    pub(super) fn load_stage(&self, app_id: &AppId) -> Result<Option<ManagedDataStage>, String> {
        if !self.stage_path(app_id).exists() {
            return Ok(None);
        }
        let stage: ManagedDataStage =
            load_json_document(&self.stage_path(app_id), "managed data v2 batch")?
                .ok_or_else(|| "managed data v2 batch disappeared".to_string())?;
        if stage.version != V2_STORE_VERSION {
            return Err("unsupported managed-data v2 batch version".into());
        }
        self.validate_stage_size(&stage)?;
        Ok(Some(stage))
    }

    pub(super) fn cleanup_expired_stage(&self, app_id: &AppId) -> Result<(), String> {
        if let Some(stage) = self.load_stage(app_id)? {
            if stage.expires_at <= now_epoch_seconds() {
                std::fs::remove_file(self.stage_path(app_id)).map_err(|error| {
                    format!("remove expired managed-data batch failed: {error}")
                })?;
            }
        }
        Ok(())
    }

    pub(super) fn validate_stage_size(&self, stage: &ManagedDataStage) -> Result<(), String> {
        if stage.records.len().saturating_add(stage.documents.len())
            > MAX_MANAGED_DATA_BATCH_OPERATIONS as usize
        {
            return Err(format!(
                "managed-data batch exceeds the {MAX_MANAGED_DATA_BATCH_OPERATIONS}-operation host limit"
            ));
        }
        let bytes = serde_json::to_vec(stage)
            .map_err(|error| format!("serialize managed-data batch failed: {error}"))?;
        if bytes.len() > V2_MAX_STAGE_BYTES {
            return Err(format!(
                "managed-data batch exceeds the {V2_MAX_STAGE_BYTES}-byte limit"
            ));
        }
        let mut decoded_total = 0usize;
        for document in stage.documents.values() {
            if matches!(
                &document.operation,
                ManagedDataV2DocumentOperation::UpdateMetadata { .. }
                    | ManagedDataV2DocumentOperation::Delete { .. }
            ) && !document.chunks.is_empty()
            {
                return Err(
                    "managed-data metadata-only and delete operations cannot contain content chunks"
                        .into(),
                );
            }
            for chunk in document.chunks.values() {
                let decoded = BASE64
                    .decode(chunk.as_bytes())
                    .map_err(|_| "managed-data staged chunk is invalid base64".to_string())?;
                if decoded.is_empty() || decoded.len() > V2_MAX_CHUNK_BYTES {
                    return Err(format!(
                        "managed-data staged chunks must be 1-{V2_MAX_CHUNK_BYTES} decoded bytes"
                    ));
                }
                decoded_total = decoded_total
                    .checked_add(decoded.len())
                    .ok_or_else(|| "managed-data staged content quota overflow".to_string())?;
            }
        }
        if decoded_total > V2_MAX_STAGE_DECODED_BYTES {
            return Err("managed-data staged decoded content exceeds the 64 MiB host limit".into());
        }
        Ok(())
    }

    /// Stage, publish, or discard a v2 batch. Staged work stays invisible
    /// until `CommitBatch` publishes it atomically.
    pub(super) fn execute_v2_batch(
        &self,
        app_id: &AppId,
        contract: HostManagedDataRef<'_>,
        mut state: ManagedDataV2Envelope,
        request: ManagedDataV2Request,
    ) -> Result<Value, String> {
        match request {
            ManagedDataV2Request::BeginBatch {
                mutation_id,
                expected_generation,
                operations,
                documents,
            } => {
                let digest = request_digest(&ManagedDataV2Request::BeginBatch {
                    mutation_id: mutation_id.clone(),
                    expected_generation,
                    operations: operations.clone(),
                    documents: documents.clone(),
                })?;
                validate_mutation_id(&mutation_id)?;
                if let Some(result) = receipt_result(&state.receipts, &mutation_id, &digest)? {
                    return Ok(result);
                }
                if state.generation != expected_generation {
                    return Err(generation_conflict(expected_generation, state.generation));
                }
                if let Some(existing) = self.load_stage(app_id)? {
                    if let Some(result) = receipt_result(&existing.receipts, &mutation_id, &digest)?
                    {
                        return Ok(result);
                    }
                    return Err(
                        "managed-data already has an active batch; commit or abort it first".into(),
                    );
                }
                validate_batch_declarations(contract, &operations, &documents)?;
                let batch_id = Uuid::new_v4().to_string();
                let mut staged_documents = BTreeMap::new();
                let mut document_ids = Vec::new();
                let mut stage_ids = BTreeSet::new();
                let mut document_targets = BTreeSet::new();
                for operation in documents {
                    let (id, stage_id) = match &operation {
                        ManagedDataV2DocumentOperation::Create { stage_id, .. }
                        | ManagedDataV2DocumentOperation::Replace { stage_id, .. } => {
                            validate_stage_id(stage_id)?;
                            if !stage_ids.insert(stage_id.clone()) {
                                return Err(format!(
                                    "managed-data batch contains duplicate stageId '{stage_id}'"
                                ));
                            }
                            let id = match &operation {
                                ManagedDataV2DocumentOperation::Create { .. } => {
                                    Uuid::new_v4().to_string()
                                }
                                ManagedDataV2DocumentOperation::Replace { id, .. } => {
                                    validate_id(id)?;
                                    id.clone()
                                }
                                ManagedDataV2DocumentOperation::UpdateMetadata { .. }
                                | ManagedDataV2DocumentOperation::Delete { .. } => unreachable!(),
                            };
                            (id, stage_id.clone())
                        }
                        ManagedDataV2DocumentOperation::UpdateMetadata { id, .. }
                        | ManagedDataV2DocumentOperation::Delete { id, .. } => {
                            validate_id(id)?;
                            (id.clone(), String::new())
                        }
                    };
                    if !document_targets.insert(id.clone()) {
                        return Err(format!(
                            "managed-data batch targets document '{id}' more than once"
                        ));
                    }
                    validate_document_operation_input(contract, &operation, &state)?;
                    staged_documents.insert(
                        id.clone(),
                        ManagedDataStageDocument {
                            stage_id: stage_id.clone(),
                            operation,
                            chunks: BTreeMap::new(),
                        },
                    );
                    if !stage_id.is_empty() {
                        document_ids.push(serde_json::json!({
                            "stageId": stage_id,
                            "documentId": id,
                        }));
                    }
                }
                let stage = ManagedDataStage {
                    version: V2_STORE_VERSION,
                    batch_id: batch_id.clone(),
                    expected_generation,
                    contract_digest: digest.clone(),
                    records: operations,
                    documents: staged_documents,
                    receipts: BTreeMap::new(),
                    expires_at: now_epoch_seconds().saturating_add(V2_STAGE_TTL_SECONDS),
                };
                self.persist_stage(app_id, &stage)?;
                let result = serde_json::json!({
                    "batchId": batch_id,
                    "generation": state.generation,
                    "documents": document_ids,
                });
                // The begin receipt belongs to the durable stage, not the
                // published state. Incomplete work therefore remains invisible.
                let mut stage = stage;
                stage.receipts.insert(
                    mutation_id,
                    ManagedDataReceipt {
                        digest,
                        result: result.clone(),
                        generation: state.generation,
                        recorded_at: Utc::now().to_rfc3339(),
                    },
                );
                self.persist_stage(app_id, &stage)?;
                Ok(result)
            }
            ManagedDataV2Request::AppendBatchOperations {
                mutation_id,
                batch_id,
                operations,
            } => {
                validate_mutation_id(&mutation_id)?;
                if operations.is_empty() || operations.len() > V2_MAX_BATCH_APPEND_OPERATIONS {
                    return Err(format!(
                    "managed-data batch operation appends must contain 1-{V2_MAX_BATCH_APPEND_OPERATIONS} operations"
                ));
                }
                let mut stage = self
                    .load_stage(app_id)?
                    .ok_or_else(|| "managed-data batch does not exist".to_string())?;
                if stage.batch_id != batch_id || stage.expires_at <= now_epoch_seconds() {
                    return Err("managed-data batch is expired or unknown".into());
                }
                let digest = request_digest(&ManagedDataV2Request::AppendBatchOperations {
                    mutation_id: mutation_id.clone(),
                    batch_id: batch_id.clone(),
                    operations: operations.clone(),
                })?;
                if let Some(result) = receipt_result(&stage.receipts, &mutation_id, &digest)? {
                    return Ok(result);
                }
                validate_batch_record_operations(contract, &operations)?;
                let limit = contract.limits.batch_operations.ok_or_else(|| {
                    "managed-data contract is missing batch_operations".to_string()
                })? as usize;
                let staged_operations = stage.records.len() + stage.documents.len();
                if staged_operations.saturating_add(operations.len()) > limit {
                    return Err(format!(
                        "managed-data batch exceeds its {limit}-operation limit"
                    ));
                }
                stage.records.extend(operations);
                let result = serde_json::json!({
                    "batchId": batch_id,
                    "appended": stage.records.len() + stage.documents.len(),
                });
                stage.receipts.insert(
                    mutation_id,
                    ManagedDataReceipt {
                        digest,
                        result: result.clone(),
                        generation: state.generation,
                        recorded_at: Utc::now().to_rfc3339(),
                    },
                );
                trim_receipts(&mut stage.receipts)?;
                self.persist_stage(app_id, &stage)?;
                Ok(result)
            }
            ManagedDataV2Request::AppendDocumentChunk {
                mutation_id,
                batch_id,
                document_id,
                chunk_index,
                content_base64,
            } => {
                validate_mutation_id(&mutation_id)?;
                let mut stage = self
                    .load_stage(app_id)?
                    .ok_or_else(|| "managed-data batch does not exist".to_string())?;
                if stage.batch_id != batch_id || stage.expires_at <= now_epoch_seconds() {
                    return Err("managed-data batch is expired or unknown".into());
                }
                let digest = request_digest(&ManagedDataV2Request::AppendDocumentChunk {
                    mutation_id: mutation_id.clone(),
                    batch_id: batch_id.clone(),
                    document_id: document_id.clone(),
                    chunk_index,
                    content_base64: content_base64.clone(),
                })?;
                if let Some(result) = receipt_result(&stage.receipts, &mutation_id, &digest)? {
                    return Ok(result);
                }
                let bytes = BASE64
                    .decode(content_base64.as_bytes())
                    .map_err(|_| "managed-data document chunk is not valid base64".to_string())?;
                if bytes.is_empty() || bytes.len() > V2_MAX_CHUNK_BYTES {
                    return Err(format!(
                        "managed-data document chunks must be 1-{V2_MAX_CHUNK_BYTES} bytes"
                    ));
                }
                let document = stage.documents.get_mut(&document_id).ok_or_else(|| {
                    "managed-data batch does not contain that document".to_string()
                })?;
                if matches!(
                    document.operation,
                    ManagedDataV2DocumentOperation::UpdateMetadata { .. }
                        | ManagedDataV2DocumentOperation::Delete { .. }
                ) {
                    return Err(
                    "managed-data metadata-only and delete operations do not accept content chunks".into(),
                );
                }
                if document.chunks.contains_key(&chunk_index) {
                    return Err("managed-data document chunk index was already written".into());
                }
                document.chunks.insert(chunk_index, BASE64.encode(bytes));
                self.validate_stage_size(&stage)?;
                let result = serde_json::json!({ "batchId": batch_id, "documentId": document_id, "chunkIndex": chunk_index });
                stage.receipts.insert(
                    mutation_id,
                    ManagedDataReceipt {
                        digest,
                        result: result.clone(),
                        generation: state.generation,
                        recorded_at: Utc::now().to_rfc3339(),
                    },
                );
                trim_receipts(&mut stage.receipts)?;
                self.persist_stage(app_id, &stage)?;
                Ok(result)
            }
            ManagedDataV2Request::CommitBatch {
                mutation_id,
                batch_id,
            } => {
                validate_mutation_id(&mutation_id)?;
                let digest = request_digest(&ManagedDataV2Request::CommitBatch {
                    mutation_id: mutation_id.clone(),
                    batch_id: batch_id.clone(),
                })?;
                if let Some(result) = receipt_result(&state.receipts, &mutation_id, &digest)? {
                    return Ok(result);
                }
                let stage = self
                    .load_stage(app_id)?
                    .ok_or_else(|| "managed-data batch does not exist".to_string())?;
                if stage.batch_id != batch_id || stage.expires_at <= now_epoch_seconds() {
                    return Err("managed-data batch is expired or unknown".into());
                }
                if state.generation != stage.expected_generation {
                    return Err(generation_conflict(
                        stage.expected_generation,
                        state.generation,
                    ));
                }
                let result =
                    self.commit_stage(app_id, contract, &digest, &mut state, stage, mutation_id)?;
                Ok(result)
            }
            ManagedDataV2Request::AbortBatch {
                mutation_id,
                batch_id,
            } => {
                validate_mutation_id(&mutation_id)?;
                let digest = request_digest(&ManagedDataV2Request::AbortBatch {
                    mutation_id: mutation_id.clone(),
                    batch_id: batch_id.clone(),
                })?;
                if let Some(result) = receipt_result(&state.receipts, &mutation_id, &digest)? {
                    return Ok(result);
                }
                let stage = self
                    .load_stage(app_id)?
                    .ok_or_else(|| "managed-data batch does not exist".to_string())?;
                if stage.batch_id != batch_id {
                    return Err("managed-data batch id does not match".into());
                }
                let result = serde_json::json!({ "batchId": batch_id, "aborted": true, "generation": state.generation });
                state.receipts.insert(
                    mutation_id,
                    ManagedDataReceipt {
                        digest,
                        result: result.clone(),
                        generation: state.generation,
                        recorded_at: Utc::now().to_rfc3339(),
                    },
                );
                self.persist_v2_current(app_id, contract, &contract_digest(contract)?, &mut state)?;
                let _ = std::fs::remove_file(self.stage_path(app_id));
                Ok(result)
            }
            _ => unreachable!(),
        }
    }

    pub(super) fn commit_stage(
        &self,
        app_id: &AppId,
        contract: HostManagedDataRef<'_>,
        request_digest: &str,
        state: &mut ManagedDataV2Envelope,
        stage: ManagedDataStage,
        mutation_id: String,
    ) -> Result<Value, String> {
        let contract_digest = contract_digest(contract)?;
        let mut candidate = state.clone();
        let mut new_blobs = Vec::new();
        let mut state_persisted = false;
        let outcome = (|| -> Result<Value, String> {
            let mut record_results = Vec::new();
            let mut record_document = ManagedDataDocument {
                version: STORE_VERSION,
                generation: candidate.generation.max(1),
                contract_digest: contract_digest.to_string(),
                collections: std::mem::take(&mut candidate.collections),
            };
            for operation in stage.records {
                let (collection, required) = mutation_operation(&operation);
                let declaration =
                    require_operation(contract, collection, ManagedDataOperation::Transaction)?;
                if !declaration.operations.contains(&required) {
                    return Err(format!(
                        "managed-data collection '{collection}' does not permit {required:?}"
                    ));
                }
                record_results.push(apply_mutation_v2(
                    &mut record_document,
                    contract,
                    operation,
                )?);
            }
            candidate.collections = record_document.collections;
            let mut document_results = Vec::new();
            for (id, staged) in &stage.documents {
                match &staged.operation {
                    ManagedDataV2DocumentOperation::Delete {
                        collection,
                        expected_revision,
                        ..
                    } => {
                        require_document_operation(
                            contract,
                            collection,
                            ManagedDocumentOperation::Delete,
                        )?;
                        let documents =
                            candidate.documents.get_mut(collection).ok_or_else(|| {
                                format!("managed-data document '{id}' does not exist")
                            })?;
                        let current = documents.get(id).ok_or_else(|| {
                            format!("managed-data document '{id}' does not exist")
                        })?;
                        if current.revision != *expected_revision {
                            return Err(format!("managed-data document changed; expected revision {expected_revision}, found {}", current.revision));
                        }
                        let revision = current.revision;
                        documents.remove(id);
                        document_results.push(
                        serde_json::json!({ "id": id, "deleted": true, "revision": revision + 1 }),
                    );
                    }
                    ManagedDataV2DocumentOperation::Create {
                        collection,
                        metadata,
                        content_length,
                        content_sha256,
                        ..
                    } => {
                        require_document_operation(
                            contract,
                            collection,
                            ManagedDocumentOperation::Create,
                        )?;
                        let declaration = contract.documents.get(collection).ok_or_else(|| {
                            format!("unknown managed-data document collection '{collection}'")
                        })?;
                        validate_document_metadata(metadata, declaration, collection)?;
                        let content = staged_content(staged, *content_length, content_sha256)?;
                        if self.write_blob(app_id, content_sha256, &content)? {
                            new_blobs.push(content_sha256.clone());
                        }
                        let now = Utc::now().to_rfc3339();
                        let document = ManagedDocumentRecord {
                            id: id.clone(),
                            revision: 1,
                            created_at: now.clone(),
                            updated_at: now,
                            metadata: metadata.clone(),
                            content_sha256: content_sha256.clone(),
                            content_length: *content_length,
                        };
                        candidate
                            .documents
                            .entry(collection.clone())
                            .or_default()
                            .insert(id.clone(), document.clone());
                        document_results.push(
                            serde_json::to_value(ManagedDocumentRecordView::from(&document))
                                .map_err(|error| error.to_string())?,
                        );
                    }
                    ManagedDataV2DocumentOperation::Replace {
                        collection,
                        expected_revision,
                        metadata,
                        content_length,
                        content_sha256,
                        ..
                    } => {
                        require_document_operation(
                            contract,
                            collection,
                            ManagedDocumentOperation::Replace,
                        )?;
                        let declaration = contract.documents.get(collection).ok_or_else(|| {
                            format!("unknown managed-data document collection '{collection}'")
                        })?;
                        validate_document_metadata(metadata, declaration, collection)?;
                        let content = staged_content(staged, *content_length, content_sha256)?;
                        let documents =
                            candidate.documents.get_mut(collection).ok_or_else(|| {
                                format!("managed-data document '{id}' does not exist")
                            })?;
                        let current = documents.get(id).ok_or_else(|| {
                            format!("managed-data document '{id}' does not exist")
                        })?;
                        if current.revision != *expected_revision {
                            return Err(format!("managed-data document changed; expected revision {expected_revision}, found {}", current.revision));
                        }
                        if self.write_blob(app_id, content_sha256, &content)? {
                            new_blobs.push(content_sha256.clone());
                        }
                        let current = documents.get_mut(id).ok_or_else(|| {
                            format!("managed-data document '{id}' does not exist")
                        })?;
                        current.revision = current
                            .revision
                            .checked_add(1)
                            .ok_or_else(|| "managed-data document revision overflow".to_string())?;
                        current.updated_at = Utc::now().to_rfc3339();
                        current.metadata = metadata.clone();
                        current.content_sha256 = content_sha256.clone();
                        current.content_length = *content_length;
                        document_results.push(
                            serde_json::to_value(ManagedDocumentRecordView::from(&*current))
                                .map_err(|error| error.to_string())?,
                        );
                    }
                    ManagedDataV2DocumentOperation::UpdateMetadata {
                        collection,
                        id,
                        expected_revision,
                        metadata,
                    } => {
                        require_document_operation(
                            contract,
                            collection,
                            ManagedDocumentOperation::UpdateMetadata,
                        )?;
                        let declaration = contract.documents.get(collection).ok_or_else(|| {
                            format!("unknown managed-data document collection '{collection}'")
                        })?;
                        validate_document_metadata(metadata, declaration, collection)?;
                        let documents =
                            candidate.documents.get_mut(collection).ok_or_else(|| {
                                format!("managed-data document '{id}' does not exist")
                            })?;
                        let current = documents.get_mut(id).ok_or_else(|| {
                            format!("managed-data document '{id}' does not exist")
                        })?;
                        if current.revision != *expected_revision {
                            return Err(format!(
                            "managed-data document changed; expected revision {expected_revision}, found {}",
                            current.revision
                        ));
                        }
                        current.revision = current
                            .revision
                            .checked_add(1)
                            .ok_or_else(|| "managed-data document revision overflow".to_string())?;
                        current.updated_at = Utc::now().to_rfc3339();
                        current.metadata = metadata.clone();
                        document_results.push(
                            serde_json::to_value(ManagedDocumentRecordView::from(&*current))
                                .map_err(|error| error.to_string())?,
                        );
                    }
                }
            }
            validate_v2_state(&candidate, contract, self, app_id)?;
            let result = serde_json::json!({ "generation": candidate.generation + 1, "records": record_results, "documents": document_results });
            candidate.receipts.insert(
                mutation_id,
                ManagedDataReceipt {
                    digest: request_digest.to_string(),
                    result: result.clone(),
                    generation: candidate.generation + 1,
                    recorded_at: Utc::now().to_rfc3339(),
                },
            );
            trim_receipts(&mut candidate.receipts)?;
            match self.persist_v2_atomic(app_id, contract, &contract_digest, &mut candidate) {
                Ok(()) => {
                    state_persisted = true;
                    Ok(result)
                }
                Err(error) => {
                    if error.is_indeterminate() {
                        state_persisted = true;
                    }
                    Err(error.into_message())
                }
            }
        })();
        let result = match outcome {
            Ok(result) => result,
            Err(error) => {
                if !state_persisted {
                    if let Err(cleanup) = self.remove_created_blobs(app_id, &new_blobs) {
                        return Err(format!("{error}; {cleanup}"));
                    }
                }
                return Err(error);
            }
        };
        *state = candidate;
        let _ = std::fs::remove_file(self.stage_path(app_id));
        Ok(result)
    }
}

fn staged_content(
    stage: &ManagedDataStageDocument,
    length: u64,
    hash: &str,
) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    for (expected, (index, value)) in stage.chunks.iter().enumerate() {
        if *index as usize != expected {
            return Err("managed-data document chunks are incomplete or out of order".into());
        }
        bytes.extend(
            BASE64
                .decode(value.as_bytes())
                .map_err(|_| "managed-data staged chunk is invalid base64".to_string())?,
        );
    }
    if bytes.len() as u64 != length || format!("sha256-{:x}", Sha256::digest(&bytes)) != hash {
        return Err(
            "managed-data document content length or digest does not match its declaration".into(),
        );
    }
    Ok(bytes)
}
