//! One rollback-journal transaction per kernel transition. No WAL sidecar
//! needs to be included in a quiescent profile copy.
use super::{CommitOutcome, Digest, DurableKernelState, Sha256};
use app_host_kernel::{primitives::artifact::Artifact, services::ledger::LedgerRecord};
use rusqlite::{params, Connection, OpenFlags};
use std::{fs, io::Read, path::Path, time::Duration};

/// A portable export reads in its own transaction while Runs keep
/// committing. A commit that cannot wait for that reader fails with
/// SQLITE_BUSY, which the kernel must treat as indeterminate. Set the wait
/// explicitly instead of relying on the binding's 5-second default.
const BUSY_TIMEOUT: Duration = Duration::from_secs(30);

type Result<T> = std::result::Result<T, String>;
fn error(e: impl std::fmt::Display) -> String {
    format!("kernel database: {e}")
}

pub(super) fn is_database(path: &Path) -> Result<bool> {
    let mut file = match fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(error(e)),
    };
    crate::atomic_json::restrict_existing_file(&file, "kernel state")?;
    let mut header = [0; 16];
    match file.read_exact(&mut header) {
        Ok(()) => Ok(&header == b"SQLite format 3\0"),
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => Ok(false),
        Err(e) => Err(error(e)),
    }
}

fn digest(bytes: &[u8]) -> Vec<u8> {
    Sha256::digest(bytes).to_vec()
}

fn decode<T: serde::de::DeserializeOwned>(bytes: Vec<u8>, checksum: Vec<u8>) -> Result<T> {
    if digest(&bytes) != checksum {
        return Err(error("checksum mismatch"));
    }
    serde_json::from_slice(&bytes).map_err(error)
}

pub(super) struct Database {
    connection: Connection,
    pub has_approvals: bool,
}

impl Database {
    pub fn open(path: &Path) -> Result<Self> {
        let connection = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(error)?;
        connection.busy_timeout(BUSY_TIMEOUT).map_err(error)?;
        connection
            .execute_batch(
                "PRAGMA trusted_schema=OFF; PRAGMA synchronous=FULL; PRAGMA secure_delete=ON;",
            )
            .map_err(error)?;
        let mode: String = connection
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .map_err(error)?;
        if mode != "delete" {
            return Err(error("unsupported journal mode"));
        }
        Ok(Self {
            connection,
            has_approvals: true,
        })
    }

    pub fn read(&mut self) -> Result<DurableKernelState> {
        let tx = self.connection.transaction().map_err(error)?;
        let version: i64 = tx
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(error)?;
        if version != 2 {
            return Err(error("unsupported kernel database version"));
        }
        let (bytes, hash, count, objects): (Vec<u8>, Vec<u8>, i64, i64) = tx
            .query_row(
                "SELECT body,hash,events,objects FROM projection WHERE id=1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .map_err(error)?;
        let mut state: DurableKernelState = decode(bytes, hash)?;
        if !state.ledger_records.is_empty() || !state.artifacts.is_empty() {
            return Err(error("duplicate projection data"));
        }
        {
            let mut query = tx
                .prepare("SELECT seq,body,hash FROM ledger ORDER BY seq")
                .map_err(error)?;
            let mut rows = query.query([]).map_err(error)?;
            while let Some(row) = rows.next().map_err(error)? {
                let record: LedgerRecord =
                    decode(row.get(1).map_err(error)?, row.get(2).map_err(error)?)?;
                if record.sequence != state.ledger_records.len() as u64
                    || record.sequence as i64 != row.get::<_, i64>(0).map_err(error)?
                {
                    return Err(error("non-contiguous ledger"));
                }
                state.ledger_records.push(record);
            }
        }
        {
            let mut query = tx
                .prepare("SELECT id,body,hash FROM artifacts ORDER BY id")
                .map_err(error)?;
            let mut rows = query.query([]).map_err(error)?;
            while let Some(row) = rows.next().map_err(error)? {
                let artifact: Artifact =
                    decode(row.get(1).map_err(error)?, row.get(2).map_err(error)?)?;
                if artifact.artifact_id.as_str() != row.get::<_, String>(0).map_err(error)? {
                    return Err(error("artifact key mismatch"));
                }
                state.artifacts.push(artifact);
            }
        }
        if state.ledger_records.len() as i64 != count || state.artifacts.len() as i64 != objects {
            return Err(error("incomplete projection"));
        }
        self.has_approvals = !state.pending_approvals.is_empty();
        Ok(state)
    }

    pub fn write(
        &mut self,
        prior: usize,
        records: &[LedgerRecord],
        artifacts: &[Artifact],
        metadata: Option<&DurableKernelState>,
    ) -> CommitOutcome {
        let tx = match self.connection.transaction() {
            Ok(tx) => tx,
            Err(e) => return CommitOutcome::NotCommitted(error(e)),
        };
        let stage = || -> Result<()> {
            if let Some(state) = metadata {
                let bytes = serde_json::to_vec(state).map_err(error)?;
                let updated = tx
                    .execute(
                        "UPDATE projection SET body=?1,hash=?2,objects=0 WHERE id=1 AND events=?3",
                        params![bytes, digest(&bytes), prior as i64],
                    )
                    .map_err(error)?;
                if updated != 1 {
                    return Err(error("stale ledger base"));
                }
                tx.execute("DELETE FROM artifacts", []).map_err(error)?;
            }
            let mut insert = tx
                .prepare("INSERT INTO ledger VALUES (?1,?2,?3)")
                .map_err(error)?;
            for (offset, record) in records.iter().enumerate() {
                if record.sequence != (prior + offset) as u64 {
                    return Err(error("invalid ledger suffix"));
                }
                let bytes = serde_json::to_vec(record).map_err(error)?;
                insert
                    .execute(params![record.sequence as i64, bytes, digest(&bytes)])
                    .map_err(error)?;
            }
            let mut insert = tx
                .prepare("INSERT INTO artifacts VALUES (?1,?2,?3)")
                .map_err(error)?;
            for artifact in artifacts {
                let bytes = serde_json::to_vec(artifact).map_err(error)?;
                insert
                    .execute(params![
                        artifact.artifact_id.as_str(),
                        bytes,
                        digest(&bytes)
                    ])
                    .map_err(error)?;
            }
            let updated = tx.execute("UPDATE projection SET events=events+?1,objects=objects+?2 WHERE id=1 AND events=?3",
                params![records.len() as i64,artifacts.len() as i64,prior as i64]).map_err(error)?;
            if updated != 1 {
                return Err(error("stale ledger base"));
            }
            Ok(())
        };
        if let Err(message) = stage() {
            return match tx.rollback() {
                Ok(()) => CommitOutcome::NotCommitted(message),
                Err(e) => CommitOutcome::Indeterminate(format!("{message}; rollback failed: {e}")),
            };
        }
        if let Err(e) = tx.commit() {
            return CommitOutcome::Indeterminate(error(e));
        }
        if let Some(state) = metadata {
            self.has_approvals = !state.pending_approvals.is_empty();
        }
        CommitOutcome::Committed
    }
}

/// Remove abandoned conversion candidates and their rollback journals. Call
/// only under the profile lock, before any connection to `path` exists.
pub(super) fn discard_abandoned_candidates(path: &Path) -> Result<()> {
    let (Some(parent), Some(file_name)) = (path.parent(), path.file_name()) else {
        return Ok(());
    };
    let prefix = format!(".{}.", file_name.to_string_lossy());
    let entries = match fs::read_dir(parent) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(error(e)),
    };
    for entry in entries {
        let entry = entry.map_err(error)?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let candidate = name.strip_prefix(&prefix).and_then(|rest| {
            rest.strip_suffix(".tmp-journal")
                .or(rest.strip_suffix(".tmp"))
        });
        if candidate.is_some_and(|id| uuid::Uuid::parse_str(id).is_ok()) {
            fs::remove_file(entry.path()).map_err(error)?;
        }
    }
    Ok(())
}

pub(super) fn stage_and_replace(path: &Path, mut state: DurableKernelState) -> Result<()> {
    let candidate = crate::atomic_json::temporary_path(path);
    let mut options = fs::OpenOptions::new();
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
        .write(true)
        .create_new(true)
        .open(&candidate)
        .map_err(error)?;
    let result = (|| {
        let mut db = Database::open(&candidate)?;
        db.connection.execute_batch("
            PRAGMA user_version=2;
            CREATE TABLE projection(id INTEGER PRIMARY KEY CHECK(id=1), body BLOB, hash BLOB, events INTEGER, objects INTEGER) STRICT;
            INSERT INTO projection VALUES(1,NULL,NULL,0,0);
            CREATE TABLE ledger(seq INTEGER PRIMARY KEY, body BLOB NOT NULL, hash BLOB NOT NULL) STRICT;
            CREATE TABLE artifacts(id TEXT PRIMARY KEY, body BLOB NOT NULL, hash BLOB NOT NULL) STRICT;
        ").map_err(error)?;
        let records = std::mem::take(&mut state.ledger_records);
        let artifacts = std::mem::take(&mut state.artifacts);
        let outcome = db.write(0, &records, &artifacts, Some(&state));
        if outcome != CommitOutcome::Committed {
            return Err(error(format!("staging failed: {outcome:?}")));
        }
        drop(db);
        state.ledger_records = records;
        state.artifacts = artifacts;
        state
            .artifacts
            .sort_by(|a, b| a.artifact_id.cmp(&b.artifact_id));
        if Database::open(&candidate)?.read()? != state {
            return Err(error("migration verification failed"));
        }
        fs::rename(&candidate, path).map_err(error)
    })();
    if result.is_err() {
        fs::remove_file(candidate).map_err(error)?;
    }
    result
}
