//! One capability call Chat makes for itself, not for a model.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use app_host_kernel::ids::{AppId, CapabilityName, GrantId};
use app_host_kernel::invocation::{InvocationRequest, InvocationResult};
use app_host_kernel::kernel::Kernel;
use app_host_kernel::primitives::capability::CapabilityRef;
use app_host_kernel::primitives::grant::{DataScope, GrantCondition, GrantStatus};
use app_host_kernel::primitives::run::{Initiator, RunTerminalState};
use app_host_kernel::JsonObject;
use serde_json::Value;

use super::ChatHost;
use crate::kernel_access::with_kernel_blocking;
use crate::memory_contract;

/// The namespaces `holder` may use this capability for without a prompt. A
/// prompt for every message would be no automatic step.
pub(crate) fn silent_namespaces(
    kernel: &Kernel,
    holder: &AppId,
    app_id: &AppId,
    capability: &str,
) -> Vec<(String, GrantId)> {
    let target = CapabilityRef {
        provider: app_id.clone(),
        capability: CapabilityName::new(capability),
    };
    let mut namespaces: Vec<(String, GrantId)> = Vec::new();
    for status in kernel.grant_statuses_for(holder) {
        if status.status != GrantStatus::Active
            || status.grant.condition == GrantCondition::RequiresApproval
            || !status.grant.scope.covers(&target)
        {
            continue;
        }
        for namespace in memory_contract::namespaces(&status.grant.data_scope) {
            if !namespaces.iter().any(|(known, _)| known == namespace) {
                namespaces.push((namespace.into(), status.grant.grant_id.clone()));
            }
        }
    }
    namespaces
}

pub(crate) struct AppCall<'a> {
    pub(crate) thread_id: &'a str,
    /// Chat, or the identity of the conversation. Its permissions count.
    pub(crate) holder: &'a AppId,
    pub(crate) app_id: &'a AppId,
    pub(crate) capability: &'a str,
    pub(crate) reason: &'a str,
    pub(crate) goal: &'a str,
    pub(crate) time_left: Duration,
    pub(crate) cancelled: &'a AtomicBool,
}

#[derive(Debug)]
pub(crate) enum Answered {
    Completed(Value),
    TimedOut,
    NotAllowed,
    Failed(String),
}

impl AppCall<'_> {
    /// One call as its own Run. The kernel checks permission and namespace
    /// again. The Run is known unless it could not even start.
    pub(crate) async fn run(
        self,
        host: &Arc<ChatHost>,
        input: JsonObject,
    ) -> (Option<String>, Answered) {
        match memory_contract::scope(self.capability, &input) {
            Some(scope) => self.run_with_scope(host, input, scope).await,
            None => (
                None,
                Answered::Failed("the namespace has an invalid name".into()),
            ),
        }
    }

    pub(crate) async fn run_with_scope(
        self,
        host: &Arc<ChatHost>,
        input: JsonObject,
        data_scope: DataScope,
    ) -> (Option<String>, Answered) {
        if self.time_left.is_zero() {
            return (None, Answered::TimedOut);
        }
        let deadline = Instant::now() + self.time_left;
        let prepared = with_kernel_blocking(host.kernel.clone(), {
            let initiator = Initiator::App {
                app_id: self.holder.clone(),
                reason: self.reason.into(),
            };
            let target = CapabilityRef {
                provider: self.app_id.clone(),
                capability: CapabilityName::new(self.capability),
            };
            let goal = self.goal.to_owned();
            let time_left = self.time_left;
            move |kernel| {
                let run_id = kernel
                    .start_run(initiator, &goal)
                    .map_err(|error| error.to_string())?;
                let prepared = kernel
                    .prepare_invocation_with_timeout(
                        &run_id,
                        &target,
                        InvocationRequest { input, data_scope },
                        time_left,
                    )
                    .map_err(|error| error.to_string());
                Ok((run_id, prepared))
            }
        })
        .await;
        let (run_id, prepared) = match prepared {
            Ok(prepared) => prepared,
            Err(error) => return (None, Answered::Failed(error)),
        };
        host.chat_operations.track(self.thread_id, run_id.clone());
        let kernel = host.kernel.clone();
        let mut execution = tauri::async_runtime::spawn_blocking({
            let run_id = run_id.clone();
            move || {
                crate::invocation_executor::execute(
                    &kernel,
                    &run_id,
                    prepared,
                    RunTerminalState::Failed,
                    |authorized| authorized.execute(),
                )
                .map_err(crate::invocation_executor::Failure::message)
            }
        });
        // Whoever cancels may not know this Run yet, so the flag decides.
        let mut stopped = false;
        let outcome = loop {
            if !stopped && self.cancelled.load(Ordering::Acquire) {
                stopped = true;
                let run_id = run_id.clone();
                let _ = with_kernel_blocking(host.kernel.clone(), move |kernel| {
                    kernel.cancel_pending_invocations_for_run(&run_id);
                    Ok(())
                })
                .await;
            }
            match tokio::time::timeout(Duration::from_millis(100), &mut execution).await {
                Ok(outcome) => break outcome,
                Err(_) => continue,
            }
        }
        .map_err(|error| error.to_string())
        .and_then(|outcome| outcome);
        let answered = match outcome {
            Ok(outcome) => match outcome.result {
                InvocationResult::Completed { result, .. } => Answered::Completed(result),
                _ if Instant::now() >= deadline => Answered::TimedOut,
                InvocationResult::Refused { .. } => Answered::NotAllowed,
                InvocationResult::Failed { error } => Answered::Failed(
                    error
                        .rsplit_once("MCP tool failed: ")
                        .map_or(error.as_str(), |(_, reason)| reason)
                        .to_owned(),
                ),
            },
            Err(error) => Answered::Failed(error),
        };
        (Some(run_id.to_string()), answered)
    }
}
