//! Installing, enabling, updating and removing managed apps, and recovering an
//! interrupted update at startup.
//!
//! Every write runs under the managed-app transition guard. The kernel, app
//! manager and surface registry are locked only for short prepare and commit
//! steps, never while a backend starts or trusted chrome waits for the owner.
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use app_host_kernel::ids::AppId;
use app_host_kernel::kernel::{Kernel, PreparedGrant};

use crate::app_manager::{
    AppManager, AppStatusView, ManagedAppOperation, ManagedAppTransitionPlan,
    ManagedAppTransitionRequest, PreparedActivation, UpdateJournal, UpdatePhase,
};
use crate::command_error::CommandError;
use crate::config::HostConfigService;
use crate::identities::IdentityHost;
use crate::kernel_access::{with_kernel_blocking, with_kernel_now};
use crate::mcp::McpConnections;
use crate::routines::RoutineHost;
use crate::startup_grants::PermissionMemory;
use crate::surface_ui::SurfaceUiRegistry;
use crate::{agent_worker, identities};

/// What the managed-app lifecycle may touch.
pub(crate) struct LifecycleHost {
    pub(crate) kernel: Arc<Mutex<Kernel>>,
    pub(crate) kernel_invoker: agent_worker::KernelInvokerClient,
    pub(crate) config: Arc<Mutex<HostConfigService>>,
    pub(crate) app_manager: Arc<Mutex<AppManager>>,
    pub(crate) surface_ui: Arc<Mutex<SurfaceUiRegistry>>,
    pub(crate) identities: Arc<IdentityHost>,
    pub(crate) routines: Arc<RoutineHost>,
    pub(crate) mcp_connections: Arc<McpConnections>,
    pub(crate) permission_memory: Arc<PermissionMemory>,
    pub(crate) managed_app_transition: Arc<tokio::sync::Mutex<()>>,
}

pub(crate) fn status_views_now(
    host: &Arc<LifecycleHost>,
) -> Result<Vec<AppStatusView>, CommandError> {
    // Read presentation state first, then try the kernel. The reverse order can
    // hold the entire kernel unavailable while backend startup owns the manager.
    let manager = host
        .app_manager
        .lock()
        .map_err(|_| "app manager lock poisoned".to_string())?;
    let surface_ui = host
        .surface_ui
        .lock()
        .map_err(|_| "surface UI registry lock poisoned".to_string())?;
    let unisolated = host.mcp_connections.unisolated_app_ids()?;
    with_kernel_now(&host.kernel, |kernel| {
        let mut views = manager.status_views(kernel, &surface_ui);
        for view in &mut views {
            view.unsandboxed |= unisolated.iter().any(|app| app.as_str() == view.id);
        }
        Ok(views)
    })
}

pub(crate) async fn require_secret_owner(
    host: &Arc<LifecycleHost>,
    owner: &AppId,
) -> Result<(), String> {
    let owner_for_kernel = owner.clone();
    let installed = with_kernel_blocking(host.kernel.clone(), move |kernel| {
        Ok(kernel.installed_app(&owner_for_kernel).is_ok())
    })
    .await?;
    if installed {
        return Ok(());
    }
    let managed = host
        .app_manager
        .lock()
        .map_err(|_| "app manager lock poisoned".to_string())?
        .records()
        .any(|record| record.id == owner.as_str() && !record.uninstalling);
    if managed {
        Ok(())
    } else {
        Err(format!("unknown app: {owner}"))
    }
}

pub(crate) async fn activate_managed_app(
    host: Arc<LifecycleHost>,
    app_id: String,
    prepared: PreparedActivation,
    at_startup: bool,
) -> Result<(), String> {
    let result =
        activate_managed_app_checked(host.clone(), app_id.clone(), prepared, at_startup).await;
    if let Err(reason) = result {
        host.app_manager
            .lock()
            .map_err(|_| "app manager lock poisoned".to_string())?
            .record_failure(&app_id, reason);
    }
    Ok(())
}

async fn activate_managed_app_checked(
    host: Arc<LifecycleHost>,
    app_id: String,
    prepared: PreparedActivation,
    at_startup: bool,
) -> Result<(), String> {
    let prepared_client = prepared.client();
    let manager = host.app_manager.clone();
    let prepare_app_id = app_id.clone();
    let memory = host.permission_memory.clone();
    let activation = with_kernel_blocking(host.kernel.clone(), move |kernel| {
        let manager = manager
            .lock()
            .map_err(|_| "app manager lock poisoned".to_string())?;
        let mut activation = manager
            .prepare_kernel_activation(kernel, &prepare_app_id, prepared)
            .map_err(|error| error.reason)?;
        if at_startup {
            memory.defer_restored_prompts(kernel, &mut activation.install)?;
            let requests = std::mem::take(&mut activation.continuation.consumer_grant_requests);
            memory.defer_requests(
                kernel,
                requests
                    .into_iter()
                    .map(|consumer| (consumer.holder, consumer.request)),
            )?;
        }
        Ok(activation)
    })
    .await;
    let activation = match activation {
        Ok(activation) => activation,
        Err(error) => {
            if let Some(client) = prepared_client {
                client.shutdown();
            }
            return Err(error);
        }
    };

    let approval =
        tauri::async_runtime::spawn_blocking(move || activation.install.await_approval())
            .await
            .map_err(|error| format!("app approval task failed: {error}"))?;
    let continuation = {
        let manager = host.app_manager.clone();
        let activation = activation.continuation;
        let config = host.config.clone();
        let app_id = app_id.clone();
        with_kernel_blocking(host.kernel.clone(), move |kernel| {
            // The manager lock ends here: other paths take config before it.
            let continuation = manager
                .lock()
                .map_err(|_| "app manager lock poisoned".to_string())?
                .commit_kernel_activation(kernel, &app_id, approval, activation)
                .map_err(|error| error.reason)?;
            if let Err(error) = restore_app_secrets(kernel, &config, &continuation.app_id) {
                let error = format!("stored secrets could not be read: {error}");
                return Err(match kernel.uninstall(&continuation.app_id) {
                    Ok(()) => error,
                    Err(rollback) => format!("{error}; activation rollback failed: {rollback}"),
                });
            }
            Ok(continuation)
        })
        .await
    };
    let continuation = match continuation {
        Ok(continuation) => continuation,
        Err(error) => {
            if let Some(client) = prepared_client.clone() {
                client.shutdown();
            }
            return Err(error);
        }
    };

    let activation_client = continuation.client.clone();
    let prepared_grants = {
        let manager = host.app_manager.clone();
        // One checklist per app that would be allowed to use this one.
        let mut by_holder = BTreeMap::<AppId, Vec<_>>::new();
        for consumer in continuation.consumer_grant_requests.clone() {
            by_holder
                .entry(consumer.holder.clone())
                .or_default()
                .push(consumer);
        }
        with_kernel_blocking(host.kernel.clone(), move |kernel| {
            let manager = manager
                .lock()
                .map_err(|_| "app manager lock poisoned".to_string())?;
            by_holder
                .into_values()
                .map(|requests| manager.prepare_consumer_grants(kernel, requests))
                .collect::<Result<Vec<_>, _>>()
        })
        .await
    };
    let grant_plans = match prepared_grants {
        Ok(grant_plans) => grant_plans,
        Err(error) => {
            let rollback = with_kernel_blocking(host.kernel.clone(), {
                let app_id = continuation.app_id.clone();
                move |kernel| {
                    if kernel.installed_app(&app_id).is_ok() {
                        kernel
                            .uninstall(&app_id)
                            .map_err(|value| value.to_string())?;
                    }
                    Ok(())
                }
            })
            .await;
            if let Some(client) = activation_client {
                client.shutdown();
            }
            let reason = match rollback {
                Ok(()) => error,
                Err(rollback) => format!("{error}; activation rollback failed: {rollback}"),
            };
            return Err(reason);
        }
    };
    let grant_approvals = tauri::async_runtime::spawn_blocking(move || {
        let mut approvals = Vec::new();
        for group in grant_plans {
            approvals.extend(
                PreparedGrant::await_grouped_approvals(group).map_err(|error| error.to_string())?,
            );
        }
        Ok::<_, String>(approvals)
    })
    .await
    .map_err(|error| format!("consumer grant approval task failed: {error}"))??;

    let surface_ui = host.surface_ui.clone();
    let manager = host.app_manager.clone();
    let finish_app_id = app_id.clone();
    let result = with_kernel_blocking(host.kernel.clone(), move |kernel| {
        let mut manager = manager
            .lock()
            .map_err(|_| "app manager lock poisoned".to_string())?;
        let mut surface_ui = surface_ui
            .lock()
            .map_err(|_| "surface UI registry lock poisoned".to_string())?;
        manager
            .finish_kernel_activation(
                kernel,
                &mut surface_ui,
                &finish_app_id,
                continuation,
                grant_approvals,
            )
            .map_err(|error| error.reason)
    })
    .await;
    if let Err(error) = result {
        if let Some(client) = activation_client {
            client.shutdown();
        }
        return Err(error);
    }
    Ok(())
}

fn restore_app_secrets(
    kernel: &mut Kernel,
    config: &Mutex<HostConfigService>,
    app_id: &AppId,
) -> Result<(), String> {
    let names = kernel
        .installed_app(app_id)
        .map_err(|error| error.to_string())?
        .manifest
        .declared_secret_names();
    config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?
        .restore_app_secrets(kernel, app_id, names)
}

async fn prepare_journaled_activation(
    host: &Arc<LifecycleHost>,
    journal: &UpdateJournal,
    revision_id: &str,
) -> Result<PreparedActivation, String> {
    let preparation = host
        .app_manager
        .lock()
        .map_err(|_| "app manager lock poisoned".to_string())?
        .transition_activation_preparation(journal, revision_id, host.kernel_invoker.clone())?;
    tauri::async_runtime::spawn_blocking(move || preparation.prepare())
        .await
        .map_err(|error| format!("app activation preparation failed: {error}"))?
}

async fn rollback_journaled_transition(
    host: &Arc<LifecycleHost>,
    journal: &mut UpdateJournal,
    activation_error: String,
) -> Result<(), String> {
    let previous_revision_id = if journal.phase == UpdatePhase::DataRollbackCommitted {
        journal
            .current_revision_id
            .clone()
            .ok_or_else(|| "rollback journal is missing the previous revision".to_string())?
    } else {
        host.app_manager
            .lock()
            .map_err(|_| "app manager lock poisoned".to_string())?
            .begin_journaled_rollback(journal)?
    };
    if !journal.enabled {
        host.app_manager
            .lock()
            .map_err(|_| "app manager lock poisoned".to_string())?
            .finish_journaled_rollback(journal, &previous_revision_id)?;
        return Err(format!(
            "update preparation failed and was rolled back to the previous revision: {activation_error}"
        ));
    }
    let rollback_result =
        match prepare_journaled_activation(host, journal, &previous_revision_id).await {
            Ok(prepared) => {
                activate_managed_app_checked(host.clone(), journal.app_id.clone(), prepared, false)
                    .await
            }
            Err(error) => Err(error),
        };
    match rollback_result {
        Ok(()) => {
            host.app_manager
                .lock()
                .map_err(|_| "app manager lock poisoned".to_string())?
                .finish_journaled_rollback(journal, &previous_revision_id)?;
            Err(format!(
                "update activation failed and was rolled back to the previous revision: {activation_error}"
            ))
        }
        Err(rollback_error) => Err(format!(
            "update activation failed ({activation_error}); rollback also failed ({rollback_error})"
        )),
    }
}

async fn continue_journaled_transition(
    host: &Arc<LifecycleHost>,
    mut journal: UpdateJournal,
    deactivate: bool,
) -> Result<(), String> {
    if deactivate && journal.phase == UpdatePhase::Prepared {
        let manager = host.app_manager.clone();
        let surface_ui = host.surface_ui.clone();
        let (client, next_journal) = with_kernel_blocking(host.kernel.clone(), move |kernel| {
            let mut manager = manager
                .lock()
                .map_err(|_| "app manager lock poisoned".to_string())?;
            let mut surface_ui = surface_ui
                .lock()
                .map_err(|_| "surface UI registry lock poisoned".to_string())?;
            let client =
                manager.deactivate_journaled_transition(kernel, &mut surface_ui, &mut journal)?;
            Ok((client, journal))
        })
        .await?;
        journal = next_journal;
        if let Some(client) = client {
            client.shutdown();
        }
    }

    if journal.phase == UpdatePhase::Deactivated && journal.data_transition.is_some() {
        let preparation = host
            .app_manager
            .lock()
            .map_err(|_| "app manager lock poisoned".to_string())?
            .data_migration_preparation(&journal)?
            .ok_or_else(|| "app-data migration preparation is missing".to_string())?;
        let migration = tauri::async_runtime::spawn_blocking(move || preparation.execute())
            .await
            .map_err(|error| format!("app-data migration task failed: {error}"))?;
        let (source_digest, candidate_digest) = match migration {
            Ok(digests) => digests,
            Err(error) => return rollback_journaled_transition(host, &mut journal, error).await,
        };
        host.app_manager
            .lock()
            .map_err(|_| "app manager lock poisoned".to_string())?
            .mark_data_candidate_validated(&mut journal, source_digest, candidate_digest)?;
    }
    if journal.phase == UpdatePhase::DataCandidateValidated {
        host.app_manager
            .lock()
            .map_err(|_| "app manager lock poisoned".to_string())?
            .commit_data_candidate(&mut journal)?;
    }

    let backup_retention = host
        .config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?
        .get_host_config()
        .host
        .app_data_backup_retention;
    if !journal.enabled {
        return host
            .app_manager
            .lock()
            .map_err(|_| "app manager lock poisoned".to_string())?
            .commit_journaled_transition(&mut journal, backup_retention);
    }

    let target_revision_id = journal.target_revision.revision_id.clone();
    let target_result =
        match prepare_journaled_activation(host, &journal, &target_revision_id).await {
            Ok(prepared) => {
                activate_managed_app_checked(host.clone(), journal.app_id.clone(), prepared, false)
                    .await
            }
            Err(error) => Err(error),
        };
    match target_result {
        Ok(()) => host
            .app_manager
            .lock()
            .map_err(|_| "app manager lock poisoned".to_string())?
            .commit_journaled_transition(&mut journal, backup_retention),
        Err(error) => rollback_journaled_transition(host, &mut journal, error).await,
    }
}

pub(crate) async fn recover_transition(host: &Arc<LifecycleHost>) -> Result<(), String> {
    let Some(mut journal) = host
        .app_manager
        .lock()
        .map_err(|_| "app manager lock poisoned".to_string())?
        .pending_update_journal()
    else {
        return Ok(());
    };
    match journal.phase {
        UpdatePhase::Prepared => continue_journaled_transition(host, journal, true).await,
        UpdatePhase::Deactivated => continue_journaled_transition(host, journal, false).await,
        UpdatePhase::DataCandidateValidated | UpdatePhase::DataCommitted => {
            continue_journaled_transition(host, journal, false).await
        }
        UpdatePhase::Activated => {
            let backup_retention = host
                .config
                .lock()
                .map_err(|_| "config lock poisoned".to_string())?
                .get_host_config()
                .host
                .app_data_backup_retention;
            host.app_manager
                .lock()
                .map_err(|_| "app manager lock poisoned".to_string())?
                .commit_journaled_transition(&mut journal, backup_retention)
        }
        UpdatePhase::RollingBack | UpdatePhase::DataRollbackCommitted => {
            rollback_journaled_transition(
                host,
                &mut journal,
                "interrupted target activation".into(),
            )
            .await
        }
        UpdatePhase::RolledBack | UpdatePhase::Committed => host
            .app_manager
            .lock()
            .map_err(|_| "app manager lock poisoned".to_string())?
            .clear_completed_journal(&journal),
    }
}

/// Wall-clock timestamp for install records. The kernel's own clock is
/// internal; host-side records use system time.
fn now_rfc3339() -> String {
    chrono::Utc::now().to_rfc3339()
}

pub(crate) async fn install_app(
    host: &Arc<LifecycleHost>,
    staged_id: String,
    package_digest: String,
) -> Result<Vec<AppStatusView>, String> {
    let _transition_guard = host.managed_app_transition.lock().await;
    let manager = host.app_manager.clone();
    let installed_at = now_rfc3339();
    let record = tauri::async_runtime::spawn_blocking({
        let manager = manager.clone();
        move || {
            let mut manager = manager
                .lock()
                .map_err(|_| "app manager lock poisoned".to_string())?;
            manager.install_record(&staged_id, &package_digest, &installed_at)
        }
    })
    .await
    .map_err(|error| format!("app install task failed: {error}"))??;

    let preparation = manager
        .lock()
        .map_err(|_| "app manager lock poisoned".to_string())?
        .activation_preparation_with_invoker(&record.id, host.kernel_invoker.clone())?;
    let prepared = tauri::async_runtime::spawn_blocking(move || preparation.prepare())
        .await
        .map_err(|error| format!("app activation preparation failed: {error}"))?;

    let prepared = match prepared {
        Ok(prepared) => prepared,
        Err(reason) => {
            manager
                .lock()
                .map_err(|_| "app manager lock poisoned".to_string())?
                .record_failure(&record.id, reason);
            return status_views_now(host).map_err(|error| error.message);
        }
    };

    let record_id = record.id.clone();
    activate_managed_app(host.clone(), record_id, prepared, false).await?;
    status_views_now(host).map_err(|error| error.message)
}

pub(crate) async fn set_app_enabled(
    host: &Arc<LifecycleHost>,
    app_id: String,
    enabled: bool,
) -> Result<Vec<AppStatusView>, String> {
    let _transition_guard = host.managed_app_transition.lock().await;
    let manager = host.app_manager.clone();
    let surface_ui = host.surface_ui.clone();
    if enabled {
        manager
            .lock()
            .map_err(|_| "app manager lock poisoned".to_string())?
            .set_enabled_state(&app_id, true)?;
        let installed_app_id = AppId::new(&app_id);
        // A registered app whose backend did not start is not live; enabling
        // it again is the retry, and keeps the permissions already granted.
        if with_kernel_blocking(host.kernel.clone(), move |kernel| {
            Ok(kernel.is_app_live(&installed_app_id))
        })
        .await?
        {
            return status_views_now(host).map_err(|error| error.message);
        }
        let preparation = manager
            .lock()
            .map_err(|_| "app manager lock poisoned".to_string())?
            .activation_preparation_with_invoker(&app_id, host.kernel_invoker.clone())?;
        let prepared = tauri::async_runtime::spawn_blocking(move || preparation.prepare())
            .await
            .map_err(|error| format!("app activation preparation failed: {error}"))?;
        match prepared {
            Err(reason) => {
                manager
                    .lock()
                    .map_err(|_| "app manager lock poisoned".to_string())?
                    .record_failure(&app_id, reason);
            }
            Ok(prepared) => {
                activate_managed_app(host.clone(), app_id.clone(), prepared, false).await?;
                identities::restore_for_engine(&host.identities, &app_id).await?;
            }
        }
    } else {
        let removal_manager = manager.clone();
        let removal_surface_ui = surface_ui.clone();
        let removal_app_id = app_id.clone();
        let client = with_kernel_blocking(host.kernel.clone(), move |kernel| {
            let mut manager = removal_manager
                .lock()
                .map_err(|_| "app manager lock poisoned".to_string())?;
            let mut surface_ui = removal_surface_ui
                .lock()
                .map_err(|_| "surface UI registry lock poisoned".to_string())?;
            manager.remove_runtime(kernel, &mut surface_ui, &removal_app_id)
        })
        .await?;
        if let Some(client) = client {
            client.shutdown();
        }
        manager
            .lock()
            .map_err(|_| "app manager lock poisoned".to_string())?
            .set_enabled_state(&app_id, false)?;
    }

    status_views_now(host).map_err(|error| error.message)
}

/// Remove every named identity that runs on the app being uninstalled.
pub(crate) async fn remove_agent_identities(
    host: &Arc<LifecycleHost>,
    app_id: &str,
) -> Result<(), String> {
    for identity in identities::list(&host.identities.store)? {
        if identity.spec.agent_app_id == app_id {
            identities::delete(host.identities.clone(), host.routines.clone(), identity.id).await?;
        }
    }
    Ok(())
}

/// Uninstall a managed app, purging secrets / app data per the user's choice.
pub(crate) async fn uninstall_app(
    host: &Arc<LifecycleHost>,
    app_id: String,
    purge_secrets: bool,
    purge_data: bool,
) -> Result<Vec<AppStatusView>, String> {
    let _transition_guard = host.managed_app_transition.lock().await;
    let manager = host.app_manager.clone();
    let surface_ui = host.surface_ui.clone();
    let config = host.config.clone();
    manager
        .lock()
        .map_err(|_| "app manager lock poisoned".to_string())?
        .begin_uninstall(&app_id, purge_secrets, purge_data)?;
    remove_agent_identities(host, &app_id).await?;
    let runtime_app_id = app_id.clone();
    let runtime_manager = manager.clone();
    let runtime_surface_ui = surface_ui.clone();
    let client = with_kernel_blocking(host.kernel.clone(), move |kernel| {
        let mut manager = runtime_manager
            .lock()
            .map_err(|_| "app manager lock poisoned".to_string())?;
        let mut surface_ui = runtime_surface_ui
            .lock()
            .map_err(|_| "surface UI registry lock poisoned".to_string())?;
        manager.remove_runtime(kernel, &mut surface_ui, &runtime_app_id)
    })
    .await?;
    if let Some(client) = client {
        client.shutdown();
    }
    let mut config = config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?;
    manager
        .lock()
        .map_err(|_| "app manager lock poisoned".to_string())?
        .finish_uninstall(&mut config, &app_id)?;
    status_views_now(host).map_err(|error| error.message)
}

pub(crate) fn plan_transition(
    host: &LifecycleHost,
    request: ManagedAppTransitionRequest,
) -> Result<ManagedAppTransitionPlan, CommandError> {
    let mut manager = host
        .app_manager
        .lock()
        .map_err(|_| "app manager lock poisoned".to_string())?;
    with_kernel_now(&host.kernel, |kernel| {
        let manifests = kernel
            .installed_apps()
            .map(|app| app.manifest.clone())
            .collect::<Vec<_>>();
        manager.plan_managed_app_transition_with_manifests(request, &manifests)
    })
}

pub(crate) async fn apply_transition(
    host: &Arc<LifecycleHost>,
    transition_id: String,
) -> Result<Vec<AppStatusView>, String> {
    let plan = {
        let _transition_guard = host.managed_app_transition.lock().await;
        host.app_manager
            .lock()
            .map_err(|_| "app manager lock poisoned".to_string())?
            .take_managed_app_transition_plan(&transition_id)?
    };
    if matches!(plan.operation, ManagedAppOperation::Install) {
        let staged_id = plan
            .staged_id
            .ok_or_else(|| "install plan is missing staged_id".to_string())?;
        let package_digest = plan
            .package_digest
            .ok_or_else(|| "install plan is missing package_digest".to_string())?;
        return install_app(host, staged_id, package_digest).await;
    }
    let _transition_guard = host.managed_app_transition.lock().await;
    let journal = host
        .app_manager
        .lock()
        .map_err(|_| "app manager lock poisoned".to_string())?
        .begin_journaled_transition(plan)?;
    let Some(journal) = journal else {
        return status_views_now(host).map_err(|error| error.message);
    };
    continue_journaled_transition(host, journal, true).await?;
    status_views_now(host).map_err(|error| error.message)
}

#[cfg(test)]
mod tests;
