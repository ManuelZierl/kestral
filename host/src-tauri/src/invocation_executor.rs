//! Blocking execution of one prepared, single-invocation Run. Each adapter
//! owns input and scope selection. Only kernel transitions take the mutex.
use app_host_kernel::ids::RunId;
use app_host_kernel::invocation::{InvocationResult, RefusalReason};
use app_host_kernel::primitives::run::RunTerminalState;
use app_host_kernel::{
    AuthorizeInvocation, AuthorizedInvocation, ExecutedInvocation, Kernel, PrepareInvocation,
};
use std::sync::{Mutex, MutexGuard};

pub(crate) struct Outcome {
    pub result: InvocationResult,
    pub dispatched: bool,
}

pub(crate) struct Failure {
    pub detail: String,
    pub dispatched: bool,
}

impl Failure {
    pub fn message(self) -> String {
        if self.dispatched {
            format!("The action may have executed, but recording failed: {}. Verify its effects before retrying.", self.detail)
        } else {
            self.detail
        }
    }
}

pub(crate) fn execute(
    kernel: &Mutex<Kernel>,
    run: &RunId,
    prepared: Result<PrepareInvocation, String>,
    refusal: RunTerminalState,
    dispatch: impl FnOnce(AuthorizedInvocation) -> ExecutedInvocation,
) -> Result<Outcome, Failure> {
    let authorized = prepared.and_then(|prepared| match prepared {
        PrepareInvocation::Refused(result) => Ok(AuthorizeInvocation::Refused(result)),
        PrepareInvocation::Prepared(token) => {
            let approval = token.await_approval();
            lock(kernel)?
                .authorize_invocation(approval)
                .map_err(|e| e.to_string())
        }
    });
    resume(kernel, run, authorized, refusal, dispatch)
}

/// Second half of [`execute`]: dispatch, record and close a Run whose approval
/// was already decided, for example in the routine approval inbox.
pub(crate) fn resume(
    kernel: &Mutex<Kernel>,
    run: &RunId,
    authorized: Result<AuthorizeInvocation, String>,
    refusal: RunTerminalState,
    dispatch: impl FnOnce(AuthorizedInvocation) -> ExecutedInvocation,
) -> Result<Outcome, Failure> {
    let mut dispatched = false;
    let result = (|| {
        let token = match authorized? {
            AuthorizeInvocation::Refused(result) => return Ok(result),
            AuthorizeInvocation::Authorized(token) => token,
        };
        dispatched = true;
        let executed = dispatch(token);
        lock(kernel)?
            .finalize_invocation(executed)
            .map_err(|e| e.to_string())
    })();
    let terminal = terminal_state(&result, refusal);
    let close = lock(kernel)
        .and_then(|mut kernel| kernel.end_run(run, terminal).map_err(|e| e.to_string()));
    match (result, close) {
        (Ok(result), Ok(())) => Ok(Outcome { result, dispatched }),
        (Err(detail), Ok(())) => Err(Failure { detail, dispatched }),
        (result, Err(error)) => {
            let prefix = result
                .err()
                .map(|message| format!("{message}; "))
                .unwrap_or_default();
            Err(Failure {
                detail: format!("{prefix}failed to close run: {error}"),
                dispatched,
            })
        }
    }
}

fn lock(kernel: &Mutex<Kernel>) -> Result<MutexGuard<'_, Kernel>, String> {
    kernel.lock().map_err(|_| "kernel lock poisoned".into())
}

fn terminal_state(
    result: &Result<InvocationResult, String>,
    refusal: RunTerminalState,
) -> RunTerminalState {
    match result {
        Ok(InvocationResult::Completed { .. }) => RunTerminalState::Completed,
        Ok(InvocationResult::Refused {
            reason: RefusalReason::Cancelled,
        }) => RunTerminalState::Cancelled,
        Ok(InvocationResult::Refused { .. }) => refusal,
        Ok(InvocationResult::Failed { .. }) | Err(_) => RunTerminalState::Failed,
    }
}

#[cfg(test)]
mod tests;
