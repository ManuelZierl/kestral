//! Pure persistence port and the complete durable kernel projection.
//!
//! The host owns the storage implementation. The kernel only knows that one
//! candidate state is durably committed before the corresponding in-memory
//! service views become visible.

use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::ids::{AppId, GrantId, RunId};
use crate::primitives::artifact::Artifact;
use crate::primitives::capability::CapabilityRef;
use crate::primitives::grant::DataScope;
use crate::primitives::grant::Grant;
use crate::services::chrome::CapabilityApprovalPrompt;
use crate::services::ledger::LedgerRecord;
use crate::services::registry::InstalledApp;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DurableKernelState {
    pub installed_apps: Vec<InstalledApp>,
    pub grants: Vec<Grant>,
    pub revoked_grant_ids: Vec<GrantId>,
    pub ledger_records: Vec<LedgerRecord>,
    pub artifacts: Vec<Artifact>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub artifact_retention_days: std::collections::BTreeMap<String, u32>,
    /// Host-owned approval UI is not restored; only the validated request is.
    #[serde(default)]
    pub pending_approvals: Vec<DurablePendingApproval>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DurablePendingApproval {
    pub id: u64,
    pub run_id: RunId,
    pub acting_app: AppId,
    pub capability: CapabilityRef,
    pub grant: Grant,
    pub requested_data_scope: DataScope,
    pub provider_content_hash: String,
    pub output_schema: Option<crate::JsonObject>,
    pub input: crate::JsonObject,
    pub deadline: chrono::DateTime<chrono::Utc>,
    pub prompt: CapabilityApprovalPrompt,
}

impl DurableKernelState {
    pub fn empty() -> Self {
        Self {
            installed_apps: Vec::new(),
            grants: Vec::new(),
            revoked_grant_ids: Vec::new(),
            ledger_records: Vec::new(),
            artifacts: Vec::new(),
            artifact_retention_days: Default::default(),
            pending_approvals: Vec::new(),
        }
    }
}

impl Default for DurableKernelState {
    fn default() -> Self {
        Self::empty()
    }
}

pub trait KernelStateStore: Send + Sync {
    fn load(&self) -> Result<Option<DurableKernelState>, String>;
    fn commit(&self, state: &DurableKernelState) -> CommitOutcome;

    /// Optional fast path for a pure Run transition. No grants, manifests,
    /// parked approvals or existing artifacts change. None means the adapter
    /// did not attempt a write and needs the full projection instead.
    fn append(
        &self,
        _prior_len: usize,
        _batch: &[LedgerRecord],
        _produced: &[Artifact],
    ) -> Option<CommitOutcome> {
        None
    }

    /// `state.ledger_records` holds only the suffix after `prefix`.
    fn commit_transition(
        &self,
        prefix: &[LedgerRecord],
        mut state: DurableKernelState,
    ) -> CommitOutcome {
        state.ledger_records.splice(..0, prefix.iter().cloned());
        self.commit(&state)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommitOutcome {
    Committed,
    NotCommitted(String),
    /// The durable write may have taken effect, but the adapter cannot prove
    /// it. The live kernel must not perform another transition from stale
    /// memory; recovery from the durable store is required.
    Indeterminate(String),
}

/// Deterministic adapter for tests and non-persistent embedders.
#[derive(Default)]
pub struct MemoryKernelStateStore {
    state: Mutex<Option<DurableKernelState>>,
}

impl MemoryKernelStateStore {
    pub fn shared() -> Arc<Self> {
        Arc::new(Self::default())
    }
}

impl KernelStateStore for MemoryKernelStateStore {
    fn load(&self) -> Result<Option<DurableKernelState>, String> {
        Ok(self
            .state
            .lock()
            .expect("state store mutex poisoned")
            .clone())
    }

    fn commit(&self, state: &DurableKernelState) -> CommitOutcome {
        *self.state.lock().expect("state store mutex poisoned") = Some(state.clone());
        CommitOutcome::Committed
    }
}
