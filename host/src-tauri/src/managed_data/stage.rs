//! Temporary v2 batch persistence and validation before publication.
use super::{
    now_epoch_seconds, ManagedDataStage, ManagedDataStageDocument, ManagedDataStore,
    ManagedDataV2DocumentOperation, MAX_MANAGED_DATA_BATCH_OPERATIONS, V2_MAX_CHUNK_BYTES,
    V2_MAX_STAGE_BYTES, V2_MAX_STAGE_DECODED_BYTES, V2_STORE_VERSION,
};
use crate::atomic_json::{load_json_document, persist_json_document, AtomicJsonError};
use app_host_kernel::ids::AppId;
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use sha2::{Digest, Sha256};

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
}

pub(super) fn staged_content(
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
