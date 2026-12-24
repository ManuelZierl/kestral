//! Bundled Routines userland app. A trigger selects a fixed request, never
//! grants authority or supplies input from an event. The owner chooses the
//! principal at creation; the ordinary kernel path decides each invocation.
mod store;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, MutexGuard};
use std::time::Duration;

use app_host_kernel::ids::{AppId, EventTopic, RunId, SurfaceName};
use app_host_kernel::invocation::{InvocationRequest, InvocationResult};
use app_host_kernel::kernel::{AuthorizeInvocation, Kernel, PrepareInvocation};
use app_host_kernel::manifest::{seal, AppManifest};
use app_host_kernel::primitives::capability::CapabilityRef;
use app_host_kernel::primitives::grant::{DataScope, GrantOrigin};
use app_host_kernel::primitives::run::{Initiator, RunTerminalState};
use app_host_kernel::primitives::surface::{SurfaceDeclaration, SurfaceKind};
use app_host_kernel::services::chrome::ChromeNotice;
use app_host_kernel::services::router::AppEventEnvelope;
use app_host_kernel::JsonObject;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::Host;
use store::Trigger;
pub(crate) use store::{Routine, RoutineSpec, Store};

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

fn store(host: &Host) -> Result<MutexGuard<'_, Store>, String> {
    host.routines
        .lock()
        .map_err(|_| "routine store lock poisoned".into())
}

fn kernel(host: &Host) -> Result<MutexGuard<'_, Kernel>, String> {
    host.kernel
        .lock()
        .map_err(|_| "kernel lock poisoned".into())
}

pub fn list(host: &Host) -> Result<Vec<Routine>, String> {
    Ok(store(host)?.all().to_vec())
}

fn validate_identity(host: &Host, request: &RoutineSpec) -> Result<(), String> {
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
async fn prepare_definition(host: &Arc<Host>, request: &RoutineSpec) -> Result<(), String> {
    request.validate()?;
    validate_identity(host, request)?;
    let target = request.clone();
    crate::with_kernel_blocking(host.clone(), move |kernel| {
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
        crate::install_kernel_app_phased(
            host.clone(),
            seal(manifest(Some(topic))),
            BTreeMap::new(),
            GrantOrigin::SystemBundled,
        )
        .await?;
    }
    Ok(())
}

pub async fn create(host: Arc<Host>, request: RoutineSpec) -> Result<(), String> {
    prepare_definition(&host, &request).await?;
    let routine = Routine::new(request)?;
    blocking(move || store(&host)?.add(routine)).await
}

/// Replace a definition. It grants nothing, and it keeps history, the pause
/// state and the runs already charged to the budget.
pub async fn update(host: Arc<Host>, id: String, request: RoutineSpec) -> Result<(), String> {
    prepare_definition(&host, &request).await?;
    blocking(move || store(&host)?.update(&id, |r| r.redefine(request))).await
}

/// Cancel whatever the routine still has open, then forget it.
pub fn delete(host: &Host, id: &str) -> Result<(), String> {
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
pub async fn preview(host: Arc<Host>, request: RoutineSpec) -> Result<Preview, String> {
    let next_at = request.trigger.next(Utc::now())?;
    let data_scope = crate::with_kernel_blocking(host, move |kernel| {
        let scope = if request.capability.provider == crate::llm_provider::llm_provider_app_id() {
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

fn notify(host: &Host, name: String, run_id: Option<RunId>, message: String) -> Result<(), String> {
    host.routine_chrome
        .show_notice(ChromeNotice::RoutineStatus {
            routine_name: name,
            run_id,
            message,
        })
        .map_err(|e| e.to_string())
}

pub fn pause(host: &Host, id: &str, paused: bool) -> Result<(), String> {
    if !paused {
        let spec = store(host)?.get(id)?.spec.clone();
        validate_identity(host, &spec)?;
    }
    set_paused(host, id, paused, "Paused by owner")
}

/// Stop the routines that act as an identity which no longer exists.
pub(crate) fn pause_for_identity(host: &Host, identity: &str, reason: &str) -> Result<(), String> {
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

fn set_paused(host: &Host, id: &str, paused: bool, reason: &str) -> Result<(), String> {
    let active = {
        let mut state = store(host)?;
        state.update(id, |r| {
            if paused {
                r.pause(reason);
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
            k.cancel_pending_invocations_for_run(run_id);
            k.end_run(run_id, RunTerminalState::Cancelled)
                .map_err(|e| e.to_string())?;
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

enum Dispatch {
    Waiting,
    Done(InvocationResult),
}

fn execute(host: &Host, authorization: AuthorizeInvocation) -> Result<Dispatch, String> {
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

fn invoke(host: &Host, spec: &RoutineSpec, run_id: &RunId) -> Result<Dispatch, String> {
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

fn finish(
    host: &Host,
    id: &str,
    run_id: RunId,
    outcome: Result<Dispatch, String>,
) -> Result<(), String> {
    let target = store(host)?.get(id)?.spec.capability.clone();
    let target = format!(
        "{}/{}",
        target.provider.as_str(),
        target.capability.as_str()
    );
    let (success, message) = match &outcome {
        Ok(Dispatch::Waiting) => {
            return store(host)?.update(id, |r| {
                if r.active.contains(&run_id) {
                    r.record(Some(run_id), "Waiting for approval");
                }
                Ok(())
            });
        }
        Ok(Dispatch::Done(InvocationResult::Completed { result, artifacts })) => {
            let count = match artifacts.len() {
                0 => String::new(),
                1 => " · 1 artifact".into(),
                n => format!(" · {n} artifacts"),
            };
            (true, format!("Completed{count} · {}", preview_of(result)))
        }
        Ok(Dispatch::Done(InvocationResult::Refused { reason })) => {
            (false, refusal_message(reason, &target))
        }
        Ok(Dispatch::Done(InvocationResult::Failed { error })) => {
            (false, format!("Failed: {}", clipped(error)))
        }
        Err(error) => (false, format!("Could not run: {}", clipped(error))),
    };
    let child_limit = {
        let mut kernel = kernel(host)?;
        let hit = kernel.child_limit_hit(&run_id);
        if kernel
            .run_view(&run_id)
            .map_err(|e| e.to_string())?
            .is_active()
        {
            let terminal = if success && !hit {
                RunTerminalState::Completed
            } else {
                RunTerminalState::Failed
            };
            kernel
                .end_run(&run_id, terminal)
                .map_err(|e| e.to_string())?;
        }
        hit
    };
    let (name, reason) = {
        let mut state = store(host)?;
        state.update(id, |r| {
            r.finish(&run_id, success && !child_limit, child_limit, &message);
            Ok(())
        })?;
        let r = state.get(id)?;
        (r.spec.name.clone(), r.pause_reason.clone())
    };
    // A run that worked needs no interruption; history keeps its result.
    if !success || reason.is_some() {
        notify(host, name, Some(run_id), reason.unwrap_or(message))?;
    }
    outcome.map(|_| ())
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

fn refusal_message(reason: &app_host_kernel::invocation::RefusalReason, target: &str) -> String {
    use app_host_kernel::invocation::RefusalReason as Reason;
    match reason {
        Reason::NoGrant => format!("Not allowed: no permission to use {target}"),
        Reason::GrantRevoked => format!("Not allowed: the permission to use {target} was revoked"),
        Reason::GrantExpired => format!("Not allowed: the permission to use {target} has expired"),
        Reason::ApprovalDenied => "You did not allow this run".into(),
        Reason::Cancelled => "Cancelled, or the approval request expired".into(),
        other => format!("Refused: {other:?}"),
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
}

pub fn approvals(host: &Host) -> Result<Vec<Pending>, String> {
    let state = store(host)?;
    let waiting = kernel(host)?.waiting_approvals();
    waiting
        .into_iter()
        .map(|p| {
            let r = state
                .all()
                .iter()
                .find(|r| r.active.contains(&p.prompt.run_id))
                .ok_or("Waiting Run has no routine")?;
            Ok(Pending {
                run_id: p.prompt.run_id,
                holder: p.prompt.app_id,
                effect: p.prompt.effect,
                description: p.prompt.capability_description,
                routine_name: r.spec.name.clone(),
                capability: p.prompt.capability,
                input: p.input,
                data_scope: p.prompt.data_scope,
                expires_at: p.deadline,
            })
        })
        .collect()
}

pub fn resolve(host: &Host, run_id: RunId, approved: bool) -> Result<(), String> {
    let state = store(host)?;
    let r = state
        .all()
        .iter()
        .find(|r| r.active.contains(&run_id))
        .ok_or("Unknown routine Run")?;
    let id = r.id.clone();
    if approved {
        validate_identity(host, &r.spec)?;
    }
    let mut k = kernel(host)?;
    let pending = k
        .waiting_approvals()
        .into_iter()
        .find(|p| p.prompt.run_id == run_id)
        .ok_or("Approval no longer pending")?;
    if approved
        && (r.paused
            || r.spec.holder() != pending.prompt.app_id
            || r.spec.input != pending.input
            || r.spec.capability != pending.prompt.capability
            || r.spec.data_scope != pending.prompt.data_scope)
    {
        return Err("Cannot approve a paused or changed routine".into());
    }
    let authorization = if approved {
        k.limit_children(&run_id, r.spec.budget.max_children)
            .map_err(|e| e.to_string())?;
        k.approve_waiting(pending.request_id)
            .map_err(|e| e.to_string())?
    } else {
        AuthorizeInvocation::Refused(
            k.deny_waiting(pending.request_id)
                .map_err(|e| e.to_string())?,
        )
    };
    drop(k);
    drop(state);
    let result = execute(host, authorization);
    finish(host, &id, run_id, result)
}

fn tick(host: &Arc<Host>) -> Result<(), String> {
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
fn due(host: &Host) -> Result<BTreeSet<String>, String> {
    let state = store(host)?;
    if state.all().is_empty() {
        return Ok(BTreeSet::new());
    }
    let now = Utc::now();
    let mut due = BTreeSet::new();
    let mut feeds = BTreeMap::new();
    let mut k = kernel(host)?;
    let waiting = k.waiting_approvals();
    let expired = k.expire_waiting().map_err(|e| e.to_string())?;
    let mut expired_runs = Vec::new();
    for r in state.all() {
        for p in &waiting {
            if expired.contains(&p.request_id) && r.active.contains(&p.prompt.run_id) {
                expired_runs.push((r.id.clone(), p.prompt.run_id.clone()));
            }
        }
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
    drop(k);
    drop(state);
    for (id, run) in expired_runs {
        finish(
            host,
            &id,
            run,
            Ok(Dispatch::Done(InvocationResult::Refused {
                reason: app_host_kernel::invocation::RefusalReason::Cancelled,
            })),
        )?;
    }
    Ok(due)
}

pub fn start(host: &Arc<Host>) -> Result<(), String> {
    // On restart only durable waiting requests may survive. Never replay a
    // provider effect whose outcome was interrupted by a crash.
    let mut state = store(host)?;
    let waiting: BTreeSet<_> = kernel(host)?
        .waiting_approvals()
        .into_iter()
        .map(|p| p.prompt.run_id)
        .collect();
    let stale: Vec<_> = state
        .all()
        .iter()
        .filter(|r| !r.active.is_subset(&waiting))
        .map(|r| r.id.clone())
        .collect();
    for id in stale {
        state.update(&id, |r| {
            r.active.retain(|run| waiting.contains(run));
            r.pause("Paused: interrupted Run; check activity before resuming");
            Ok(())
        })?;
    }
    drop(state);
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

// The store serializes admissions, including owner test runs. Persist the
// rolling charge and active Run before any provider can execute.
pub fn fire(host: &Host, id: &str, manual: bool) -> Result<(), String> {
    let now = Utc::now();
    let mut state = store(host)?;
    let r = state.get(id)?;
    if !manual && (r.paused || r.next_at.is_some_and(|at| at > now)) {
        return Ok(());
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
            Ok(())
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
                r.pause("Paused: unable to start Run for the selected principal");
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
        drop(state);
        return Ok(());
    }
    let Some(run) = started else {
        let reason = state
            .get(id)?
            .pause_reason
            .clone()
            .ok_or("Missing pause reason")?;
        drop(state);
        notify(host, spec.name, None, reason.clone())?;
        return Err(reason);
    };
    drop(state);
    let result = invoke(host, &spec, &run);
    finish(host, id, run, result)
}
