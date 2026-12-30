//! Bundled Routines userland app. A trigger selects a fixed request, never
//! grants authority or supplies input from an event. The owner chooses the
//! principal at creation; the ordinary kernel path decides each invocation.
pub(crate) mod notices;
mod store;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use app_host_kernel::ids::{AppId, EventTopic, RunId, SurfaceName};
use app_host_kernel::invocation::{InvocationRequest, InvocationResult, RefusalReason};
use app_host_kernel::kernel::{AuthorizeInvocation, Kernel, PrepareInvocation};
use app_host_kernel::manifest::{seal, AppManifest};
use app_host_kernel::primitives::capability::CapabilityRef;
use app_host_kernel::primitives::grant::{DataScope, GrantOrigin};
use app_host_kernel::primitives::run::{Initiator, RunTerminalState};
use app_host_kernel::primitives::surface::{SurfaceDeclaration, SurfaceKind};
use app_host_kernel::services::chrome::{ChromeNotice, TrustedChrome};
use app_host_kernel::services::ledger::LedgerEvent;
use app_host_kernel::services::router::AppEventEnvelope;
use app_host_kernel::JsonObject;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::agent_worker::KernelInvokerClient;
use crate::approval_facts::{ApprovalFacts, ApprovalSources};
use crate::config::HostConfigService;
use crate::identities;
use crate::owner_calls::OwnerCalls;
use crate::startup_grants::PermissionMemory;
use notices::NoticeEvent;
use store::Trigger;
pub(crate) use store::{Routine, RoutineSpec, Store};

/// What routines may touch. The store lock is taken before the kernel's.
pub(crate) struct RoutineHost {
    pub(crate) store: Mutex<Store>,
    pub(crate) chrome: Arc<dyn TrustedChrome>,
    pub(crate) kernel: Arc<Mutex<Kernel>>,
    pub(crate) kernel_invoker: KernelInvokerClient,
    pub(crate) config: Arc<Mutex<HostConfigService>>,
    pub(crate) identities: Arc<Mutex<identities::Store>>,
    pub(crate) permission_memory: Arc<PermissionMemory>,
    pub(crate) approval_sources: ApprovalSources,
    pub(crate) notice_calls: OwnerCalls,
}

fn app_id() -> AppId {
    AppId::new("routines")
}

// Each approved topic has a separate, grant-free subscriber. Adding a trigger
// never changes the app manifest or replaces the app's existing grants.
fn feed_id(topic: &str) -> AppId {
    AppId::new(format!("routines.feed.{topic}"))
}

pub fn manifest(topic: Option<&str>) -> AppManifest {
    AppManifest {
        app_id: topic.map(feed_id).unwrap_or_else(app_id),
        version: "1.0.0".into(),
        display_name: topic.map_or_else(|| "Routines".into(), |t| format!("Routines: {t}")),
        description: "Run scheduled and event-triggered capabilities under ordinary grants.".into(),
        capabilities: vec![],
        surfaces: if topic.is_some() {
            vec![]
        } else {
            vec![SurfaceDeclaration {
                name: SurfaceName::new("routines"),
                title: "Routines".into(),
                description: "Manage triggers, budgets and Run history".into(),
                kind: SurfaceKind::Panel,
                intents: vec![],
            }]
        },
        agents: vec![],
        skills: vec![],
        assistant_profiles: vec![],
        automations: vec![],
        connectors: vec![],
        config_declarations: vec![],
        artifact_types: vec![],
        extension_points: vec![],
        extension_contributions: vec![],
        grant_requests: vec![],
        event_subscriptions: topic.into_iter().map(EventTopic::new).collect(),
    }
}

fn store(host: &RoutineHost) -> Result<MutexGuard<'_, Store>, String> {
    host.store
        .lock()
        .map_err(|_| "routine store lock poisoned".into())
}

fn kernel(host: &RoutineHost) -> Result<MutexGuard<'_, Kernel>, String> {
    host.kernel
        .lock()
        .map_err(|_| "kernel lock poisoned".into())
}

pub fn list(host: &RoutineHost) -> Result<Vec<Routine>, String> {
    Ok(store(host)?.all().to_vec())
}

fn validate_identity(host: &RoutineHost, request: &RoutineSpec) -> Result<(), String> {
    if let Some(identity_id) = &request.identity_id {
        let identity = host
            .identities
            .lock()
            .map_err(|_| "identity store lock poisoned".to_string())?
            .get(identity_id.as_str())
            .ok_or_else(|| format!("unknown routine identity: {identity_id}"))?;
        let config = host
            .config
            .lock()
            .map_err(|_| "config lock poisoned".to_string())?;
        let profile = config
            .selectable_chat_llm_profile(&identity.spec.profile_id)
            .map_err(|error| {
                format!(
                    "routine identity '{}' has an unavailable LLM profile: {error}",
                    identity_id
                )
            })?;
        if profile.egress_zone.as_str() != identity.zone {
            return Err("The identity's model zone has changed".into());
        }
        let agent = request.capability.capability.as_str() == "agent.run";
        if agent && request.capability.provider.as_str() != identity.spec.agent_app_id {
            return Err("Routine must use the identity's selected agent".into());
        }
        if (agent || request.capability.provider == crate::llm_provider::llm_provider_app_id())
            && request.input.get("profile").and_then(|v| v.as_str())
                != Some(identity.spec.profile_id.as_str())
        {
            return Err("Specify the identity's pinned profile in the routine input".into());
        }
    }
    Ok(())
}

/// Validate a definition against the installed target, and give an event
/// trigger its host feed.
async fn prepare_definition(host: &Arc<RoutineHost>, request: &RoutineSpec) -> Result<(), String> {
    request.validate()?;
    validate_identity(host, request)?;
    let target = request.clone();
    crate::kernel_access::with_kernel_blocking(host.kernel.clone(), move |kernel| {
        kernel
            .installed_app(&target.holder())
            .map_err(|e| e.to_string())?;
        let declaration = kernel
            .capability_declaration(&target.capability)
            .map_err(|e| e.to_string())?;
        let validator =
            jsonschema::validator_for(&serde_json::Value::Object(declaration.input_schema.clone()))
                .map_err(|e| e.to_string())?;
        validator
            .validate(&serde_json::Value::Object(target.input.clone()))
            .map_err(|e| e.to_string())?;
        Ok(())
    })
    .await?;
    if let Trigger::Event { topic, .. } = &request.trigger {
        crate::kernel_access::install_kernel_app_phased(
            host.kernel.clone(),
            host.permission_memory.clone(),
            seal(manifest(Some(topic))),
            BTreeMap::new(),
            GrantOrigin::SystemBundled,
        )
        .await?;
    }
    Ok(())
}

pub async fn create(host: Arc<RoutineHost>, request: RoutineSpec) -> Result<(), String> {
    prepare_definition(&host, &request).await?;
    let routine = Routine::new(request)?;
    blocking(move || store(&host)?.add(routine)).await
}

/// Replace a definition. It grants nothing, and it keeps history, the pause
/// state and the runs already charged to the budget.
pub async fn update(
    host: Arc<RoutineHost>,
    id: String,
    request: RoutineSpec,
) -> Result<(), String> {
    prepare_definition(&host, &request).await?;
    blocking(move || store(&host)?.update(&id, |r| r.redefine(request))).await
}

/// Cancel whatever the routine still has open, then forget it.
pub fn delete(host: &RoutineHost, id: &str) -> Result<(), String> {
    set_paused(host, id, true, "Deleted by owner")?;
    store(host)?.remove(id)
}

#[derive(Serialize)]
pub(crate) struct Preview {
    /// The resources a run with these inputs asks for, as the action path
    /// derives them. `None` leaves the choice to the definition.
    data_scope: Option<DataScope>,
    next_at: Option<DateTime<Utc>>,
}

/// What an unsaved definition would ask for and when it would first run.
pub async fn preview(host: Arc<RoutineHost>, request: RoutineSpec) -> Result<Preview, String> {
    let next_at = request.trigger.next(Utc::now())?;
    let data_scope =
        crate::kernel_access::with_kernel_blocking(host.kernel.clone(), move |kernel| {
            let scope = if request.capability.provider == crate::llm_provider::llm_provider_app_id()
            {
                request
                    .input
                    .get("profile")
                    .and_then(|value| value.as_str())
                    .map(|profile| DataScope::Resources {
                        resource_ids: vec![crate::llm_provider::llm_profile_resource_id(profile)],
                    })
            } else {
                Some(crate::tool_mapping::invocation_data_scope(
                    kernel,
                    &request.holder(),
                    &request.capability,
                    &request.input,
                ))
                .filter(|scope| *scope != DataScope::None)
            };
            Ok(scope)
        })
        .await?;
    Ok(Preview {
        data_scope,
        next_at,
    })
}

pub async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| e.to_string())?
}

fn notify(
    host: &RoutineHost,
    name: String,
    run_id: Option<RunId>,
    message: String,
) -> Result<(), String> {
    host.chrome
        .show_notice(ChromeNotice::RoutineStatus {
            routine_name: name,
            run_id,
            message,
        })
        .map_err(|e| e.to_string())
}

pub fn pause(host: &RoutineHost, id: &str, paused: bool) -> Result<(), String> {
    if !paused {
        let spec = store(host)?.get(id)?.spec.clone();
        validate_identity(host, &spec)?;
    }
    set_paused(host, id, paused, "Paused by owner")
}

/// Stop the routines that act as an identity which no longer exists.
pub(crate) fn pause_for_identity(
    host: &RoutineHost,
    identity: &str,
    reason: &str,
) -> Result<(), String> {
    let affected = store(host)?
        .all()
        .iter()
        .filter(|r| {
            r.spec
                .identity_id
                .as_ref()
                .is_some_and(|id| id.as_str() == identity)
        })
        .map(|r| r.id.clone())
        .collect::<Vec<_>>();
    for id in affected {
        set_paused(host, &id, true, reason)?;
    }
    Ok(())
}

fn set_paused(host: &RoutineHost, id: &str, paused: bool, reason: &str) -> Result<(), String> {
    let active = {
        let mut state = store(host)?;
        state.update(id, |r| {
            if paused {
                r.pause(reason, None);
                Ok(())
            } else {
                r.resume()
            }
        })?;
        if paused {
            state.get(id)?.active.iter().cloned().collect::<Vec<_>>()
        } else {
            Vec::new()
        }
    };
    if paused {
        let mut k = kernel(host)?;
        for run_id in &active {
            // Cancelling a live Run also stops its agent and the steps below
            // it. A Run interrupted by a restart left only a parked step.
            if k.run_view(run_id).map_err(|e| e.to_string())?.is_active() {
                k.cancel_pending_invocations_for_run(run_id);
                k.end_run(run_id, RunTerminalState::Cancelled)
                    .map_err(|e| e.to_string())?;
            } else {
                end_descendants(&mut k, run_id, RunTerminalState::Cancelled)?;
            }
        }
        drop(k);
        store(host)?.update(id, |r| {
            r.active.clear();
            if !active.is_empty() {
                r.record(None, "Cancelled active Runs because the routine was paused");
            }
            Ok(())
        })?;
    }
    Ok(())
}

/// End every active Run below `root`, including its parked requests.
fn end_descendants(
    kernel: &mut Kernel,
    root: &RunId,
    terminal: RunTerminalState,
) -> Result<(), String> {
    for run_id in kernel.active_run_ids() {
        let below = run_id != *root
            && kernel
                .run_lineage(&run_id)
                .map_err(|e| e.to_string())?
                .contains(root);
        if below {
            kernel
                .end_run(&run_id, terminal)
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

enum Dispatch {
    Waiting,
    Done(InvocationResult),
}

fn execute(host: &RoutineHost, authorization: AuthorizeInvocation) -> Result<Dispatch, String> {
    match authorization {
        AuthorizeInvocation::Refused(result) => Ok(Dispatch::Done(result)),
        AuthorizeInvocation::Authorized(token) => {
            let executed = token.execute();
            kernel(host)?
                .finalize_invocation(executed)
                .map(Dispatch::Done)
                .map_err(|e| e.to_string())
        }
    }
}

fn invoke(host: &RoutineHost, spec: &RoutineSpec, run_id: &RunId) -> Result<Dispatch, String> {
    validate_identity(host, spec)?;
    let prepared = {
        let mut kernel = kernel(host)?;
        let scope = crate::tool_mapping::invocation_data_scope(
            &kernel,
            &spec.holder(),
            &spec.capability,
            &spec.input,
        );
        if scope != DataScope::None && scope != spec.data_scope {
            return Err("The requested resource scope does not match the input".into());
        }
        kernel
            .limit_children(run_id, spec.budget.max_children)
            .map_err(|e| e.to_string())?;
        let request = InvocationRequest {
            input: spec.input.clone(),
            data_scope: spec.data_scope.clone(),
        };
        match kernel
            .prepare_invocation_with_timeout(
                run_id,
                &spec.capability,
                request,
                Duration::from_secs(spec.approval_ttl_seconds),
            )
            .map_err(|e| e.to_string())?
        {
            PrepareInvocation::Refused(result) => return Ok(Dispatch::Done(result)),
            PrepareInvocation::Prepared(token) if token.requires_approval() => {
                kernel.park_invocation(token).map_err(|e| e.to_string())?;
                return Ok(Dispatch::Waiting);
            }
            PrepareInvocation::Prepared(token) => token,
        }
    };
    let approval = prepared.await_approval();
    let authorization = kernel(host)?
        .authorize_invocation(approval)
        .map_err(|e| e.to_string())?;
    execute(host, authorization)
}

/// Execute an admitted Run and record how it ended.
fn run(
    host: &RoutineHost,
    id: &str,
    run_id: RunId,
    action: impl FnOnce() -> Result<Dispatch, String>,
) -> Result<(), String> {
    let unattended = host.kernel_invoker.approvals().enter(&run_id);
    let outcome = action();
    let step_expired = unattended.step_expired();
    drop(unattended);
    finish(host, id, run_id, outcome, step_expired)
}

fn finish(
    host: &RoutineHost,
    id: &str,
    run_id: RunId,
    outcome: Result<Dispatch, String>,
    step_expired: bool,
) -> Result<(), String> {
    let target = {
        let capability = store(host)?.get(id)?.spec.capability.clone();
        action_name(&*kernel(host)?, &capability)
    };
    let mut terminal = RunTerminalState::Failed;
    let mut expired = step_expired;
    let mut message = match &outcome {
        Ok(Dispatch::Waiting) => {
            let mut state = store(host)?;
            let (apps, deadline) = {
                let kernel = kernel(host)?;
                let waiting = kernel.waiting_approvals();
                let own = waiting.iter().find(|p| p.prompt.run_id == run_id);
                (notices::apps(&kernel), own.map(|p| p.deadline))
            };
            return state.update(id, |r| {
                if r.active.contains(&run_id) {
                    r.announce(NoticeEvent::ApprovalNeeded, Some(&run_id), deadline, &apps);
                    r.record(Some(run_id), "Waiting for approval");
                }
                Ok(())
            });
        }
        Ok(Dispatch::Done(InvocationResult::Completed { result, artifacts })) => {
            terminal = RunTerminalState::Completed;
            expired = false;
            let count = match artifacts.len() {
                0 => String::new(),
                1 => " · 1 artifact".into(),
                n => format!(" · {n} artifacts"),
            };
            format!("Completed{count} · {}", preview_of(result))
        }
        Ok(Dispatch::Done(InvocationResult::Refused { reason })) => {
            match reason {
                RefusalReason::ApprovalExpired => expired = true,
                RefusalReason::ApprovalDenied => terminal = RunTerminalState::Refused,
                _ => {}
            }
            refusal_message(reason, &target)
        }
        Ok(Dispatch::Done(InvocationResult::Failed { error })) => {
            format!("Failed: {}", clipped(error))
        }
        Err(error) => format!("Could not run: {}", clipped(error)),
    };
    if expired {
        // Nobody answered in time. That says nothing about the provider, so
        // it does not count toward the failure limit.
        terminal = RunTerminalState::Refused;
        message = if step_expired {
            "A step's approval request expired before the run could finish".into()
        } else {
            "The approval request expired".into()
        };
    }
    // Who refused or cancelled it knows already.
    let own_decision = matches!(
        &outcome,
        Ok(Dispatch::Done(InvocationResult::Refused {
            reason: RefusalReason::ApprovalDenied | RefusalReason::Cancelled
        }))
    );
    let (child_limit, apps) = {
        let mut kernel = kernel(host)?;
        let hit = kernel.child_limit_hit(&run_id);
        if hit {
            terminal = RunTerminalState::Failed;
        }
        if kernel
            .run_view(&run_id)
            .map_err(|e| e.to_string())?
            .is_active()
        {
            kernel
                .end_run(&run_id, terminal)
                .map_err(|e| e.to_string())?;
        }
        (hit, notices::apps(&kernel))
    };
    let (name, reason) = {
        let mut state = store(host)?;
        state.update(id, |r| {
            if expired && !child_limit {
                r.settle(&run_id, &message);
            } else {
                let success = terminal == RunTerminalState::Completed;
                r.finish(&run_id, success, child_limit, &message);
            }
            if r.paused || terminal != RunTerminalState::Completed {
                if !own_decision {
                    r.announce(NoticeEvent::Failed, Some(&run_id), None, &apps);
                }
            } else {
                r.announce(NoticeEvent::Completed, Some(&run_id), None, &apps);
            }
            Ok(())
        })?;
        let r = state.get(id)?;
        (r.spec.name.clone(), r.pause_reason.clone())
    };
    // A run that worked needs no interruption; history keeps its result.
    if terminal != RunTerminalState::Completed || reason.is_some() {
        notify(host, name, Some(run_id), reason.unwrap_or(message))?;
    }
    outcome.map(|_| ())
}

/// A decision nothing in this process waits for: the routine's own action, or
/// a step whose agent did not survive a restart.
struct Decided {
    id: String,
    root: RunId,
    run_id: RunId,
    capability: CapabilityRef,
    authorization: AuthorizeInvocation,
}

impl Decided {
    fn settle(self, host: &RoutineHost) -> Result<(), String> {
        if self.run_id == self.root {
            let authorization = self.authorization;
            return run(host, &self.id, self.root, || execute(host, authorization));
        }
        // The interrupted agent cannot continue. Only this approved request
        // runs, with the exact input the owner reviewed, and only once.
        let unattended = host.kernel_invoker.approvals().enter(&self.run_id);
        let outcome = crate::invocation_executor::resume(
            &host.kernel,
            &self.run_id,
            Ok(self.authorization),
            RunTerminalState::Refused,
            |token| token.execute(),
        );
        drop(unattended);
        let step = action_name(&*kernel(host)?, &self.capability);
        let message = match outcome.map(|outcome| outcome.result) {
            Ok(InvocationResult::Completed { .. }) => {
                format!("Step {step} completed after a restart; the interrupted Run did not resume")
            }
            Ok(InvocationResult::Refused { reason }) => {
                format!(
                    "Step {step} from the interrupted Run: {}",
                    refusal_message(&reason, &step)
                )
            }
            Ok(InvocationResult::Failed { .. }) => {
                format!("Step {step} from the interrupted Run failed; see Run history")
            }
            Err(failure) => format!(
                "Step {step} from the interrupted Run: {}",
                failure.message()
            ),
        };
        let name = {
            let mut state = store(host)?;
            let interrupted = is_interrupted(&*kernel(host)?, &self.root)?;
            state.update(&self.id, |r| {
                if interrupted {
                    // The answer can arrive before startup paused the routine.
                    r.pause_once(INTERRUPTED_STEP, &self.root);
                    r.settle(&self.root, &message);
                } else {
                    r.record(Some(self.root.clone()), &message);
                }
                Ok(())
            })?;
            state.get(&self.id)?.spec.name.clone()
        };
        notify(host, name, Some(self.run_id), message)
    }
}

/// The routine that owns a Run, with the routine's own Run above it.
fn owner<'a>(state: &'a Store, kernel: &Kernel, run_id: &RunId) -> Option<(&'a Routine, RunId)> {
    let lineage = kernel.run_lineage(run_id).ok()?;
    state.all().iter().find_map(|r| {
        let root = lineage.iter().find(|run| r.active.contains(run))?;
        Some((r, root.clone()))
    })
}

fn is_interrupted(kernel: &Kernel, root: &RunId) -> Result<bool, String> {
    kernel
        .run_view(root)
        .map(|view| !view.is_active())
        .map_err(|e| e.to_string())
}

/// History keeps a short excerpt of a result, never the whole of it.
const PREVIEW_CHARS: usize = 400;

fn clipped(text: &str) -> String {
    let mut clipped: String = text.chars().take(PREVIEW_CHARS).collect();
    if clipped.len() < text.len() {
        clipped.push('…');
    }
    clipped
}

fn preview_of(result: &serde_json::Value) -> String {
    let text = result
        .pointer("/message/content")
        .and_then(|content| content.as_str())
        .map_or_else(|| result.to_string(), str::to_string);
    clipped(&text)
}

/// An action by its app's name, as history and notices show it.
fn action_name(kernel: &Kernel, capability: &CapabilityRef) -> String {
    let app = kernel.installed_app(&capability.provider).map_or_else(
        |_| capability.provider.to_string(),
        |app| app.manifest.display_name.clone(),
    );
    format!("{} ({app})", capability.capability)
}

fn refusal_message(reason: &RefusalReason, target: &str) -> String {
    use RefusalReason as Reason;
    match reason {
        Reason::NoGrant => format!("Not allowed: no permission to use {target}"),
        Reason::GrantRevoked => format!("Not allowed: the permission to use {target} was revoked"),
        Reason::GrantExpired => format!("Not allowed: the permission to use {target} has expired"),
        Reason::ApprovalDenied => "You did not allow this run".into(),
        Reason::ApprovalExpired => "The approval request expired".into(),
        Reason::Cancelled => "Cancelled".into(),
        Reason::DataEgressBlocked => {
            "Not allowed: a local-only artifact may not be sent to a cloud model".into()
        }
    }
}

#[derive(Serialize)]
pub(crate) struct Pending {
    run_id: RunId,
    holder: AppId,
    effect: app_host_kernel::primitives::capability::CapabilityEffect,
    description: String,
    routine_name: String,
    capability: CapabilityRef,
    input: JsonObject,
    data_scope: DataScope,
    expires_at: DateTime<Utc>,
    origin: Origin,
    /// What the host knows about the input, stated next to it.
    facts: ApprovalFacts,
}

/// What an approval will continue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Origin {
    /// The routine's configured action.
    Routine,
    /// A step of an agent that is still waiting.
    Step,
    /// A step whose agent was interrupted by a restart. Approval runs only
    /// this step.
    InterruptedStep,
}

pub fn approvals(host: &RoutineHost) -> Result<Vec<Pending>, String> {
    let state = store(host)?;
    let kernel = kernel(host)?;
    let mut pending = Vec::new();
    for p in kernel.waiting_approvals() {
        let Some((r, root)) = owner(&state, &kernel, &p.prompt.run_id) else {
            continue;
        };
        let origin = if root == p.prompt.run_id {
            Origin::Routine
        } else if is_interrupted(&kernel, &root)? {
            Origin::InterruptedStep
        } else {
            Origin::Step
        };
        pending.push(Pending {
            run_id: p.prompt.run_id,
            holder: p.prompt.app_id,
            effect: p.prompt.effect,
            description: p.prompt.capability_description,
            routine_name: r.spec.name.clone(),
            capability: p.prompt.capability,
            input: p.input,
            data_scope: p.prompt.data_scope,
            expires_at: p.deadline,
            origin,
            facts: ApprovalFacts::default(),
        });
    }
    // Looking at files must not hold the kernel or the routines.
    drop(kernel);
    drop(state);
    for request in &mut pending {
        request.facts = host
            .approval_sources
            .describe(&request.capability, &request.input);
    }
    Ok(pending)
}

/// Record the owner's decision and return. Approved work continues in the
/// background: it may itself wait for another answer from the same inbox.
pub fn resolve(host: &Arc<RoutineHost>, run_id: RunId, approved: bool) -> Result<(), String> {
    if let Some(decided) = decide(host, run_id, approved)? {
        let host = host.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let id = decided.id.clone();
            if let Err(error) = decided.settle(&host) {
                eprintln!("Routine {id} failed after its approval: {error}");
            }
        });
    }
    Ok(())
}

fn decide(host: &RoutineHost, run_id: RunId, approved: bool) -> Result<Option<Decided>, String> {
    let state = store(host)?;
    let (r, root) = owner(&state, &*kernel(host)?, &run_id).ok_or("Unknown routine Run")?;
    if approved {
        validate_identity(host, &r.spec)?;
    }
    let mut k = kernel(host)?;
    let pending = k
        .waiting_approvals()
        .into_iter()
        .find(|p| p.prompt.run_id == run_id)
        .ok_or("Approval no longer pending")?;
    let interrupted = is_interrupted(&k, &root)?;
    let authorization = if approved {
        // An interrupted Run paused its routine; its leftover step stays
        // answerable without resuming the schedule.
        if r.paused && !interrupted {
            return Err("Cannot approve a paused or changed routine".into());
        }
        let mut children = r.spec.budget.max_children;
        if root == run_id {
            if r.spec.holder() != pending.prompt.app_id
                || r.spec.input != pending.input
                || r.spec.capability != pending.prompt.capability
                || r.spec.data_scope != pending.prompt.data_scope
            {
                return Err("Cannot approve a paused or changed routine".into());
            }
        } else {
            children = children.saturating_sub(children_started(&k, &root)?);
        }
        if root == run_id || interrupted {
            k.limit_children(&run_id, children)
                .map_err(|e| e.to_string())?;
        }
        k.approve_waiting(pending.request_id)
            .map_err(|e| e.to_string())?
    } else {
        AuthorizeInvocation::Refused(
            k.deny_waiting(pending.request_id)
                .map_err(|e| e.to_string())?,
        )
    };
    Ok(host
        .kernel_invoker
        .approvals()
        .deliver(pending.request_id, authorization)
        .map(|authorization| Decided {
            id: r.id.clone(),
            root,
            run_id,
            capability: pending.prompt.capability,
            authorization,
        }))
}

/// Child Runs a routine Run already used. A restart loses the kernel's live
/// counter, and an approval must not refill it.
fn children_started(kernel: &Kernel, root: &RunId) -> Result<u32, String> {
    let mut below = BTreeSet::from([root.clone()]);
    for record in kernel.records() {
        if let LedgerEvent::RunStarted {
            run_id,
            initiator:
                Initiator::Run { parent_run_id, .. } | Initiator::DelegatedRun { parent_run_id, .. },
            ..
        } = &record.event
        {
            if below.contains(parent_run_id) {
                below.insert(run_id.clone());
            }
        }
    }
    u32::try_from(below.len() - 1).map_err(|e| e.to_string())
}

fn tick(host: &Arc<RoutineHost>) -> Result<(), String> {
    notices::dispatch(host)?;
    for id in due(host)? {
        let host = host.clone();
        tauri::async_runtime::spawn_blocking(move || {
            if let Err(error) = fire(&host, &id, false) {
                eprintln!("Routine {id} failed: {error}");
            }
        });
    }
    Ok(())
}

/// Settle expired approvals, drain event feeds and return the routines whose
/// schedule or event trigger is due now.
fn due(host: &RoutineHost) -> Result<BTreeSet<String>, String> {
    let state = store(host)?;
    if state.all().is_empty() {
        return Ok(BTreeSet::new());
    }
    let now = Utc::now();
    let mut due = BTreeSet::new();
    let mut feeds = BTreeMap::new();
    let mut k = kernel(host)?;
    let approvals = host.kernel_invoker.approvals();
    let mut decided = Vec::new();
    let mut history = Vec::new();
    let mut asking = Vec::new();
    for settled in k.expire_waiting().map_err(|e| e.to_string())? {
        let refused = AuthorizeInvocation::Refused(InvocationResult::Refused {
            reason: settled.reason,
        });
        let Some((r, root)) = owner(&state, &k, &settled.run_id) else {
            approvals.deliver(settled.request_id, refused);
            continue;
        };
        match approvals.deliver(settled.request_id, refused) {
            None => history.push((
                r.id.clone(),
                root,
                format!(
                    "Step {}: {}",
                    action_name(&k, &settled.capability),
                    refusal_message(&settled.reason, &action_name(&k, &settled.capability))
                ),
            )),
            Some(authorization) => decided.push(Decided {
                id: r.id.clone(),
                root,
                run_id: settled.run_id,
                capability: settled.capability,
                authorization,
            }),
        }
    }
    let waiting = k.waiting_approvals();
    approvals.release_vanished(&waiting.iter().map(|p| p.request_id).collect::<Vec<_>>());
    for p in waiting {
        if approvals.announce(p.request_id) {
            if let Some((r, root)) = owner(&state, &k, &p.prompt.run_id) {
                let step = action_name(&k, &p.prompt.capability);
                history.push((
                    r.id.clone(),
                    root,
                    format!("Step {step} waits for approval"),
                ));
                asking.push((r.id.clone(), p.prompt.run_id, p.deadline));
            }
        }
    }
    for r in state.all() {
        if r.paused {
            continue;
        }
        // Do not drain an event while no slot is available: the event must
        // remain available for the next scheduler pass.
        if r.active.len() >= r.spec.budget.max_concurrent {
            continue;
        }
        if r.next_at.is_some_and(|at| at <= now) {
            due.insert(r.id.clone());
        }
        if let Trigger::Event { topic, .. } = &r.spec.trigger {
            let events = match feeds.entry(topic) {
                std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::btree_map::Entry::Vacant(entry) => {
                    let feed = feed_id(topic);
                    entry.insert(k.drain_inbox(&feed).map_err(|e| e.to_string())?)
                }
            };
            let holder = r.spec.holder();
            if events
                .iter()
                .any(|event| r.spec.trigger.accepts(&holder, event))
            {
                due.insert(r.id.clone());
            }
        }
    }
    let apps = notices::apps(&k);
    drop(k);
    drop(state);
    for (id, run_id, deadline) in asking {
        store(host)?.update(&id, |r| {
            r.announce(
                NoticeEvent::ApprovalNeeded,
                Some(&run_id),
                Some(deadline),
                &apps,
            );
            Ok(())
        })?;
    }
    for (id, root, message) in history {
        store(host)?.update(&id, |r| {
            r.record(Some(root), &message);
            Ok(())
        })?;
    }
    for step in decided {
        let id = step.id.clone();
        if let Err(error) = step.settle(host) {
            eprintln!("Routine {id} could not record an expired approval: {error}");
        }
    }
    Ok(due)
}

const INTERRUPTED: &str = "Paused: interrupted Run; check activity before resuming";
const INTERRUPTED_STEP: &str =
    "Paused: a restart interrupted this Run; one step still waits for approval";

/// On restart only durable waiting requests may survive. Never replay a
/// provider effect whose outcome was interrupted by a crash.
fn recover(host: &RoutineHost) -> Result<(), String> {
    let mut state = store(host)?;
    let mut k = kernel(host)?;
    // Work this process already owns: parked requests, and any of them the
    // owner answered before startup finished.
    let mut alive = BTreeSet::new();
    let parked = k.waiting_approvals().into_iter().map(|p| p.prompt.run_id);
    let executing = k
        .active_run_ids()
        .into_iter()
        .filter(|run| k.executing_deadline(run).is_some());
    for run_id in parked.chain(executing) {
        alive.extend(k.run_lineage(&run_id).map_err(|e| e.to_string())?);
    }
    let mut interrupted = Vec::new();
    for r in state.all() {
        for root in &r.active {
            if !alive.contains(root) {
                // A request can end while the host starts, for example with
                // its disconnected MCP server. Close what it left behind.
                end_descendants(&mut k, root, RunTerminalState::Interrupted)?;
                if !is_interrupted(&k, root)? {
                    k.end_run(root, RunTerminalState::Interrupted)
                        .map_err(|e| e.to_string())?;
                }
                interrupted.push((r.id.clone(), root.clone(), INTERRUPTED));
            } else if is_interrupted(&k, root)? {
                interrupted.push((r.id.clone(), root.clone(), INTERRUPTED_STEP));
            }
        }
    }
    let apps = notices::apps(&k);
    drop(k);
    for (id, root, reason) in interrupted {
        state.update(&id, |r| {
            r.announce(NoticeEvent::Failed, Some(&root), None, &apps);
            if reason == INTERRUPTED {
                r.active.remove(&root);
            }
            r.pause_once(reason, &root);
            Ok(())
        })?;
    }
    Ok(())
}

pub fn start(host: &Arc<RoutineHost>) -> Result<(), String> {
    recover(host)?;
    let weak = Arc::downgrade(host);
    std::thread::Builder::new()
        .name("routines".into())
        .spawn(move || loop {
            std::thread::sleep(Duration::from_secs(1));
            let Some(host) = weak.upgrade() else {
                break;
            };
            if let Err(error) = tick(&host) {
                eprintln!("Routine dispatch failed: {error}");
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Start an owner test. Admission errors are reported; the Run itself goes on
/// in the background because it may wait for an approval.
pub fn test(host: &Arc<RoutineHost>, id: &str) -> Result<(), String> {
    if let Some((spec, run_id)) = admit(host, id, true)? {
        let (host, id) = (host.clone(), id.to_string());
        tauri::async_runtime::spawn_blocking(move || {
            if let Err(error) = run(&host, &id, run_id.clone(), || invoke(&host, &spec, &run_id)) {
                eprintln!("Routine {id} test failed: {error}");
            }
        });
    }
    Ok(())
}

pub fn fire(host: &RoutineHost, id: &str, manual: bool) -> Result<(), String> {
    match admit(host, id, manual)? {
        Some((spec, run_id)) => run(host, id, run_id.clone(), || invoke(host, &spec, &run_id)),
        None => Ok(()),
    }
}

// The store serializes admissions, including owner test runs. Persist the
// rolling charge and active Run before any provider can execute.
fn admit(
    host: &RoutineHost,
    id: &str,
    manual: bool,
) -> Result<Option<(RoutineSpec, RunId)>, String> {
    let now = Utc::now();
    let mut state = store(host)?;
    let r = state.get(id)?;
    if !manual && (r.paused || r.next_at.is_some_and(|at| at > now)) {
        return Ok(None);
    }
    let spec = r.spec.clone();
    let active_for_holder: usize = state
        .all()
        .iter()
        .filter(|other| other.spec.holder() == spec.holder())
        .map(|other| other.active.len())
        .sum();
    if active_for_holder >= 8 {
        return if manual {
            Err("This identity already has eight active routine Runs".into())
        } else {
            Ok(None)
        };
    }
    let mut started = None;
    let mut skipped = false;
    let result = state.update(id, |r| {
        if !r.reserve(now, manual)? {
            skipped = true;
            // Once per stretch, so a fast schedule does not fill the history.
            const SKIPPED: &str = "Skipped: the previous run is still open";
            if r.history
                .first()
                .is_none_or(|entry| entry.message != SKIPPED)
            {
                r.record(None, SKIPPED);
            }
            return Ok(());
        }
        if r.paused {
            return Ok(());
        }
        let initiator = Initiator::App {
            app_id: spec.holder(),
            reason: format!("routine:{id}"),
        };
        let run = match kernel(host)?.start_run(initiator, &spec.name) {
            Ok(run) => run,
            Err(_) => {
                r.pause(
                    "Paused: unable to start Run for the selected principal",
                    None,
                );
                return Ok(());
            }
        };
        r.active.insert(run.clone());
        r.record(
            Some(run.clone()),
            if manual { "Test started" } else { "Triggered" },
        );
        started = Some(run);
        Ok(())
    });
    if let Err(error) = result {
        drop(state);
        if let Some(run) = started {
            kernel(host)?
                .end_run(&run, RunTerminalState::Failed)
                .map_err(|e| e.to_string())?;
        }
        return Err(error);
    }
    if skipped {
        return Ok(None);
    }
    let Some(run) = started else {
        let reason = state
            .get(id)?
            .pause_reason
            .clone()
            .ok_or("Missing pause reason")?;
        if !manual {
            let apps = notices::apps(&*kernel(host)?);
            state.update(id, |r| {
                r.announce(NoticeEvent::Failed, None, None, &apps);
                Ok(())
            })?;
        }
        drop(state);
        notify(host, spec.name, None, reason.clone())?;
        return Err(reason);
    };
    Ok(Some((spec, run)))
}
