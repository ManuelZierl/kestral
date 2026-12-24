//! The engine of the Action Scripts app: a restricted, single-pass action
//! language and the worker that runs it.
//!
//! The engine has no authority and no I/O. It turns one input line into
//! output lines ([`worker::Worker`]); the only effect it can ask for is a
//! host-mediated `tool-request`, which Kestral runs as a child Run under the
//! invoking app's own grants. Rhai is used as a parser and never evaluates
//! anything: only the [`plan::Plan`] built from its syntax tree is followed.

pub mod catalog;
pub mod compile;
pub mod journal;
pub mod plan;
#[cfg(target_arch = "wasm32")]
mod wasm;
pub mod worker;
pub mod write;

/// Version of the accepted grammar and of the plan built from it.
pub const LANGUAGE: &str = "kestral-action-1";

pub const MAX_SOURCE_BYTES: usize = 8 * 1024;
pub const MAX_NODES: usize = 256;
pub const MAX_STEPS: usize = 16;
pub const MAX_RESULT_BYTES: usize = 32 * 1024;
/// A report repeats the results, escaped twice, in its text and transcript.
/// This keeps the longest one below the host's 2 MiB line limit.
pub const MAX_TOTAL_RESULT_BYTES: usize = 64 * 1024;
/// The kernel truncates the input it shows in an approval prompt after this
/// many bytes (`MAX_CAPABILITY_APPROVAL_INPUT_BYTES`; a test compares them).
pub const MAX_APPROVAL_BYTES: usize = 4096;
/// Largest integer every JSON reader on the way represents exactly.
const MAX_INTEGER: i64 = (1 << 53) - 1;

/// Why a script, or a step of it, was not accepted. Nothing was executed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rejected(pub String);

impl std::fmt::Display for Rejected {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for Rejected {}

pub(crate) fn reject<T>(message: impl Into<String>) -> Result<T, Rejected> {
    Err(Rejected(message.into()))
}

pub(crate) fn sha256(value: &impl serde::Serialize) -> String {
    use sha2::{Digest, Sha256};
    // Objects serialize with sorted keys, so equal values have equal digests.
    let bytes = serde_json::to_vec(value).expect("plain JSON data serializes");
    format!("{:x}", Sha256::digest(bytes))
}
