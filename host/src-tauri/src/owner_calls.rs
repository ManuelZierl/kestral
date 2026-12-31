//! One capability call apart from any model reply: something the owner just
//! pressed, such as transcribing a recording, or a notification for the owner.
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use app_host_kernel::ids::{AppId, CapabilityName, RunId};
use app_host_kernel::invocation::{InvocationRequest, InvocationResult};
use app_host_kernel::primitives::capability::CapabilityRef;
use app_host_kernel::primitives::grant::DataScope;
use app_host_kernel::primitives::run::{Initiator, RunTerminalState};
use app_host_kernel::Kernel;
use serde::Serialize;
use serde_json::Value;

use crate::invocation_executor;

/// Capabilities that take only what the owner recorded or chose to hear, or that
/// reach the owner. No model or agent is offered them.
pub(crate) fn only_for_owner(capability: &str) -> bool {
    matches!(
        capability,
        crate::dictation::CAPABILITY | crate::read_aloud::CAPABILITY
    ) || capability.starts_with(crate::routines::notices::PREFIX)
}

/// The calls of one kind that are running, by the id the client chose.
pub(crate) struct OwnerCalls {
    kernel: Arc<Mutex<Kernel>>,
    /// Who calls, and so who needs the grant.
    holder: AppId,
    active: Mutex<HashMap<String, RunId>>,
    limit: usize,
}

/// What a call does, in the words of the Run and of its error messages.
pub(crate) struct OwnerCall {
    pub(crate) capability: &'static str,
    pub(crate) reason: &'static str,
    pub(crate) goal: &'static str,
    pub(crate) busy: &'static str,
    pub(crate) refused: &'static str,
    pub(crate) timeout: Duration,
}

impl OwnerCalls {
    pub(crate) fn new(kernel: Arc<Mutex<Kernel>>, holder: AppId, limit: usize) -> Self {
        Self {
            kernel,
            holder,
            active: Mutex::default(),
            limit,
        }
    }

    /// Blocks until the provider answered.
    pub(crate) fn run(
        &self,
        call: &OwnerCall,
        provider: AppId,
        request_id: String,
        input: impl Serialize,
    ) -> Result<Value, String> {
        let input = serde_json::to_value(input).map_err(|error| error.to_string())?;
        let input = serde_json::from_value(input).map_err(|error| error.to_string())?;
        let (run, prepared) = {
            let mut kernel = self.kernel.lock().map_err(|_| "kernel lock poisoned")?;
            let mut active = self.active.lock().map_err(|_| "request lock poisoned")?;
            if active.len() >= self.limit || active.contains_key(&request_id) {
                return Err(call.busy.into());
            }
            if request_id.is_empty() || request_id.len() > 128 {
                return Err("Invalid request ID".into());
            }
            let run = kernel
                .start_run(
                    Initiator::App {
                        app_id: self.holder.clone(),
                        reason: call.reason.into(),
                    },
                    call.goal,
                )
                .map_err(|error| error.to_string())?;
            let prepared = kernel
                .prepare_invocation_with_timeout(
                    &run,
                    &CapabilityRef {
                        provider,
                        capability: CapabilityName::new(call.capability),
                    },
                    InvocationRequest {
                        input,
                        data_scope: DataScope::None,
                    },
                    call.timeout,
                )
                .map_err(|error| error.to_string());
            active.insert(request_id.clone(), run.clone());
            (run, prepared)
        };
        let result = invocation_executor::execute(
            &self.kernel,
            &run,
            prepared,
            RunTerminalState::Failed,
            |token| token.execute(),
        );
        self.active
            .lock()
            .map_err(|_| "request lock poisoned")?
            .remove(&request_id);
        match result
            .map_err(invocation_executor::Failure::message)?
            .result
        {
            InvocationResult::Completed { result, .. } => Ok(result),
            InvocationResult::Refused { .. } => Err(call.refused.into()),
            InvocationResult::Failed { error } => Err(error),
        }
    }

    /// Cancel a call only while `request_id` still names it, so a stale cancel
    /// cannot stop a later one. The caller holds the kernel lock, matching the
    /// order in [`Self::run`].
    pub(crate) fn cancel(&self, kernel: &mut Kernel, request_id: &str) -> Result<(), String> {
        let active = self.active.lock().map_err(|_| "request lock poisoned")?;
        if let Some(run) = active.get(request_id) {
            kernel.cancel_pending_invocations_for_run(run);
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn active(&self) -> HashMap<String, RunId> {
        self.active.lock().unwrap().clone()
    }

    #[cfg(test)]
    pub(crate) fn occupy(&self, request_id: &str, run: RunId) {
        self.active.lock().unwrap().insert(request_id.into(), run);
    }
}
