use super::{
    is_sha256, AppId, ManagedDataStore, ManagedDocumentRecord, V2_MAX_CHUNK_BYTES,
    V2_MAX_DOCUMENT_BYTES,
};
use sha2::{Digest, Sha256};
use std::io::{Read, Seek, SeekFrom};

const BLOCK: usize = 64 * 1024;
const INTEGRITY: &str = "managed-data document blob failed integrity validation";

// Keep only hashes for the last immutable object (at most 128 blocks).
// Never trust the file's name or modification time as evidence of its bytes.
pub(super) struct BlockIndex {
    digest: String,
    length: usize,
    hashes: Vec<[u8; 32]>,
}

impl ManagedDataStore {
    pub(super) fn read_chunk(
        &self,
        app: &AppId,
        document: &ManagedDocumentRecord,
        offset: u64,
        length: u32,
    ) -> Result<Vec<u8>, String> {
        let end = offset
            .checked_add(u64::from(length))
            .ok_or_else(|| "managed-data document chunk range overflow".to_string())?;
        if length as usize > V2_MAX_CHUNK_BYTES || end > document.content_length {
            return Err(format!("managed-data document chunk must be at most {V2_MAX_CHUNK_BYTES} bytes and within the document"));
        }
        if document.content_length > V2_MAX_DOCUMENT_BYTES as u64 {
            return Err(INTEGRITY.into());
        }
        let path = self.blob_path(app, &document.content_sha256);
        self.reject_linked_path(&path, "managed data blob")?;
        let io = |error| format!("read managed-data document blob failed: {error}");
        let mut file = std::fs::File::open(path).map_err(io)?;
        let metadata = file.metadata().map_err(io)?;
        if !metadata.is_file() || metadata.len() != document.content_length {
            return Err(INTEGRITY.into());
        }
        let size = document.content_length as usize;
        let range = offset as usize..end as usize;
        let mut cached = self
            .verified_blocks
            .lock()
            .map_err(|_| "managed-data block index poisoned")?;
        if let Some(index) = cached
            .as_ref()
            .filter(|index| index.digest == document.content_sha256 && index.length == size)
        {
            let start = range.start / BLOCK * BLOCK;
            let stop = (range.end.div_ceil(BLOCK) * BLOCK).min(size);
            let mut bytes = vec![0; stop - start];
            file.seek(SeekFrom::Start(start as u64)).map_err(io)?;
            file.read_exact(&mut bytes).map_err(io)?;
            for (i, block) in bytes.chunks(BLOCK).enumerate() {
                if <[u8; 32]>::from(Sha256::digest(block)) != index.hashes[start / BLOCK + i] {
                    return Err(INTEGRITY.into());
                }
            }
            return Ok(bytes[range.start - start..range.end - start].to_vec());
        }
        let mut bytes = vec![0; size];
        file.read_exact(&mut bytes).map_err(io)?;
        if format!("sha256-{:x}", Sha256::digest(&bytes)) != document.content_sha256 {
            return Err(INTEGRITY.into());
        }
        *cached = Some(BlockIndex {
            digest: document.content_sha256.clone(),
            length: size,
            hashes: bytes
                .chunks(BLOCK)
                .map(|block| Sha256::digest(block).into())
                .collect(),
        });
        Ok(bytes[range].to_vec())
    }

    pub(super) fn write_blob(
        &self,
        app_id: &AppId,
        hash: &str,
        content: &[u8],
    ) -> Result<bool, String> {
        if !is_sha256(hash) {
            return Err("managed-data blob hash is invalid".into());
        }
        let actual = format!("sha256-{:x}", Sha256::digest(content));
        if actual != hash {
            return Err("managed-data document content digest mismatch".into());
        }
        std::fs::create_dir_all(self.blob_dir(app_id))
            .map_err(|error| format!("create managed-data blob directory failed: {error}"))?;
        let path = self.blob_path(app_id, hash);
        self.reject_linked_path(&path, "managed data blob")?;
        if path.is_file() {
            let existing = std::fs::read(&path)
                .map_err(|error| format!("read existing managed-data blob failed: {error}"))?;
            if existing != content {
                return Err(
                    "managed-data content-addressed blob already exists with different content"
                        .into(),
                );
            }
            return Ok(false);
        }
        if let Err(error) = self.writer.write_and_sync(&path, content) {
            let failure = format!("write managed-data blob failed: {error}");
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                return Err(failure);
            }
            return match self.writer.remove_file(&path) {
                Ok(()) => Err(failure),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Err(failure),
                Err(error) => Err(format!(
                    "{failure}; remove partial managed-data blob failed: {error}"
                )),
            };
        }
        Ok(true)
    }
}
