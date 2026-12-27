//! Durable approvals for steps nested below an unattended routine Run.
//!
//! The kernel owns the parked request; this module only connects it to the
//! thread that waits for the answer. While that thread lives, the decision is
//! handed to it and its agent continues. The connection is deliberately not
//! persisted: after a restart the request is still answerable, but nothing
//! waits for it, and `routines` runs that one step on its own.
use std::collections::{BTreeMap, HashMap};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use app_host_kernel::ids::RunId;
use app_host_kernel::invocation::{InvocationResult, RefusalReason};
use app_host_kernel::{AuthorizeInvocation, Kernel, PreparedInvocation};
use chrono::Utc;

/// How long before the routine's own deadline a nested request expires, so
/// the agent can still finish without the step. At most half the time left.
const FINISH_RESERVE: Duration = Duration::from_secs(600);
const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// Lock order: the kernel mutex always comes before this state.
#[derive(Default)]
pub(crate) struct ApprovalInbox {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// Unattended Runs executing in this process, and whether a request below
    /// them expired.
    scopes: HashMap<RunId, bool>,
    waiters: BTreeMap<u64, Waiter>,
}

struct Waiter {
    lineage: Vec<RunId>,
    decision: Sender<AuthorizeInvocation>,
    announced: bool,
}

/// Marks a Run as unattended while its action executes.
pub(crate) struct UnattendedRun {
    inbox: Arc<ApprovalInbox>,
    run_id: RunId,
}

impl UnattendedRun {
    pub fn step_expired(&self) -> bool {
        self.inbox.state().scopes.get(&self.run_id) == Some(&true)
    }
}

impl Drop for UnattendedRun {
    fn drop(&mut self) {
        self.inbox.state().scopes.remove(&self.run_id);
    }
}

pub(crate) enum Approval {
    /// Outside a routine: the caller asks trusted chrome.
    Live(PreparedInvocation),
    Parked(ParkedStep),
}

/// The only receiver of one parked decision. Dropping it leaves the request
/// parked for the owner.
pub(crate) struct ParkedStep {
    request_id: u64,
    decision: Receiver<AuthorizeInvocation>,
    inbox: Arc<ApprovalInbox>,
}

impl Drop for ParkedStep {
    fn drop(&mut self) {
        self.inbox.state().waiters.remove(&self.request_id);
    }
}

impl ApprovalInbox {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn enter(self: &Arc<Self>, run_id: &RunId) -> UnattendedRun {
        self.state().scopes.insert(run_id.clone(), false);
        UnattendedRun {
            inbox: self.clone(),
            run_id: run_id.clone(),
        }
    }

    /// Park a request made below an unattended Run. The owner's time comes out
    /// of the routine's remaining deadline and never extends it.
    pub fn park(
        self: &Arc<Self>,
        kernel: &Mutex<Kernel>,
        run_id: &RunId,
        token: PreparedInvocation,
    ) -> Result<Approval, String> {
        let mut kernel = lock(kernel)?;
        let lineage = kernel.run_lineage(run_id).map_err(|e| e.to_string())?;
        if !lineage
            .iter()
            .any(|run| self.state().scopes.contains_key(run))
        {
            return Ok(Approval::Live(token));
        }
        let deadline = lineage
            .get(1)
            .and_then(|parent| kernel.executing_deadline(parent))
            .ok_or("approval request has no executing parent invocation")?;
        let left = (deadline - Utc::now()).to_std().unwrap_or_default();
        let request_id = kernel
            .park_invocation_with_timeout(token, left - FINISH_RESERVE.min(left / 2))
            .map_err(|e| e.to_string())?;
        // Registered under the same kernel lock that made the request
        // visible, so no decision can miss its waiter.
        let (sender, decision) = mpsc::channel();
        self.state().waiters.insert(
            request_id,
            Waiter {
                lineage,
                decision: sender,
                announced: false,
            },
        );
        Ok(Approval::Parked(ParkedStep {
            request_id,
            decision,
            inbox: self.clone(),
        }))
    }

    /// Hand a recorded decision to the thread waiting for it. Returned when
    /// nothing waits, so the caller must settle the step itself.
    pub fn deliver(
        &self,
        request_id: u64,
        decision: AuthorizeInvocation,
    ) -> Option<AuthorizeInvocation> {
        let mut state = self.state();
        let Some(waiter) = state.waiters.remove(&request_id) else {
            return Some(decision);
        };
        if matches!(
            decision,
            AuthorizeInvocation::Refused(InvocationResult::Refused {
                reason: RefusalReason::ApprovalExpired
            })
        ) {
            for run in &waiter.lineage {
                if let Some(expired) = state.scopes.get_mut(run) {
                    *expired = true;
                }
            }
        }
        waiter.decision.send(decision).err().map(|error| error.0)
    }

    /// Release waiters whose request ended with its Run or app.
    pub fn release_vanished(&self, waiting: &[u64]) {
        self.state().waiters.retain(|request_id, waiter| {
            let waits = waiting.contains(request_id);
            if !waits {
                let _ =
                    waiter
                        .decision
                        .send(AuthorizeInvocation::Refused(InvocationResult::Refused {
                            reason: RefusalReason::Cancelled,
                        }));
            }
            waits
        });
    }

    /// Whether this process holds a waiter for the request, and whether this
    /// is the first time anyone asks.
    pub fn announce(&self, request_id: u64) -> bool {
        self.state()
            .waiters
            .get_mut(&request_id)
            .is_some_and(|waiter| !std::mem::replace(&mut waiter.announced, true))
    }

    /// Whether work below this Run waits for the owner. That time does not
    /// count toward the Run's own execution budget.
    pub fn waits_below(&self, run_id: &RunId) -> bool {
        self.state()
            .waiters
            .values()
            .any(|waiter| waiter.lineage[1..].contains(run_id))
    }

    /// Obtain the per-use approval for one prepared invocation: durably below
    /// a routine, through live trusted chrome everywhere else.
    pub fn authorize(
        self: &Arc<Self>,
        kernel: &Mutex<Kernel>,
        run_id: &RunId,
        token: PreparedInvocation,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<AuthorizeInvocation, String> {
        if token.requires_approval() {
            match self.park(kernel, run_id, token)? {
                Approval::Parked(step) => step.wait(kernel, cancelled),
                Approval::Live(token) => ask(kernel, token),
            }
        } else {
            ask(kernel, token)
        }
    }
}

impl ParkedStep {
    /// Wait without a kernel lock until the owner answers, the request ends,
    /// or the work that needs the answer stops.
    pub fn wait(
        self,
        kernel: &Mutex<Kernel>,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<AuthorizeInvocation, String> {
        loop {
            match self.decision.recv_timeout(POLL_INTERVAL) {
                Ok(decision) => return Ok(decision),
                Err(RecvTimeoutError::Timeout) if !cancelled() => {}
                Err(_) => {
                    // Decisions are recorded and delivered under the kernel
                    // lock, so holding it settles who was first.
                    let mut kernel = lock(kernel)?;
                    return match self.decision.try_recv() {
                        Ok(decision) => Ok(decision),
                        Err(_) => kernel
                            .abandon_waiting(self.request_id)
                            .map(AuthorizeInvocation::Refused)
                            .map_err(|e| e.to_string()),
                    };
                }
            }
        }
    }
}

fn ask(kernel: &Mutex<Kernel>, token: PreparedInvocation) -> Result<AuthorizeInvocation, String> {
    let approval = token.await_approval();
    lock(kernel)?
        .authorize_invocation(approval)
        .map_err(|e| e.to_string())
}

fn lock(kernel: &Mutex<Kernel>) -> Result<MutexGuard<'_, Kernel>, String> {
    kernel.lock().map_err(|_| "kernel lock poisoned".into())
}
