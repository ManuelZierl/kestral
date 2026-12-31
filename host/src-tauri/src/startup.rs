//! Startup: one shared bootstrap attempt, and the order in which bundled apps,
//! exports, managed apps, identities and background work come up.
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use app_host_kernel::ids::{AppId, SecretName, SecretRef};
use app_host_kernel::primitives::grant::GrantOrigin;

use crate::config::HostConfigService;
use crate::file_resources::{
    file_broker_handlers, file_broker_manifest, FileResourceRegistryService, FileResourceWatcher,
};
use crate::kernel_access::{install_kernel_app_phased, with_kernel_blocking};
use crate::{
    app_lifecycle, artifacts_app, chat_app, identities, llm_provider, mcp_export, permissions_app,
    routines, startup_grants, Host,
};

type StartupAttempt = tokio::sync::watch::Receiver<Option<Result<(), String>>>;

#[derive(Default)]
pub(super) struct Startup(Mutex<Option<StartupAttempt>>);

impl Startup {
    // Each caller holds its own receiver: an immediate retry cannot overwrite
    // a failed attempt before all of its waiters have seen the error.
    pub(super) fn join(
        &self,
        initialize: impl std::future::Future<Output = Result<(), String>> + Send + 'static,
    ) -> Result<StartupAttempt, String> {
        let mut current = self
            .0
            .lock()
            .map_err(|_| "bootstrap lock poisoned".to_string())?;
        if let Some(attempt) = current.as_ref() {
            let reusable = match &*attempt.borrow() {
                Some(result) => result.is_ok(),
                None => attempt.has_changed().is_ok(),
            };
            if reusable {
                return Ok(attempt.clone());
            }
        }
        let (sender, receiver) = tokio::sync::watch::channel(None);
        *current = Some(receiver.clone());
        // A disconnected client must not cancel partially completed startup.
        tauri::async_runtime::spawn(async move {
            sender.send_replace(Some(initialize.await));
        });
        Ok(receiver)
    }

    pub(super) async fn result(mut attempt: StartupAttempt) -> Result<(), String> {
        let result = attempt
            .wait_for(Option::is_some)
            .await
            .map_err(|_| "startup task terminated before reporting readiness".to_string())?;
        result
            .as_ref()
            .expect("waited for a startup result")
            .clone()
    }
}

/// Recover, install and activate everything a running host needs. This is
/// composition: it is the one operation that wires every service together.
pub(super) async fn initialize(host: Arc<Host>) -> Result<(), String> {
    let _transition_guard = host.managed_app_transition.lock().await;
    if let Err(error) = app_lifecycle::recover_transition(&host.lifecycle).await {
        return Err(format!("managed app transition recovery failed: {error}"));
    }
    let config_state = host.config.clone();
    let manager_state = host.app_manager.clone();
    let surface_ui_state = host.surface_ui.clone();
    let activation_preparations = manager_state
        .lock()
        .map_err(|_| "app manager lock poisoned".to_string())?
        .enabled_activation_preparations_with_invoker(&host.lifecycle.kernel_invoker);
    let prepared_activations = match tauri::async_runtime::spawn_blocking(move || {
        activation_preparations
            .into_iter()
            .map(|(id, preparation)| (id, preparation.and_then(|value| value.prepare())))
            .collect::<Vec<_>>()
    })
    .await
    {
        Ok(activations) => activations,
        Err(error) => {
            return Err(format!("managed app preparation failed: {error}"));
        }
    };
    let install_result = install_bundled_apps_phased(
        host.clone(),
        config_state.clone(),
        host.file_resources.clone(),
    )
    .await;
    let host_state = host.clone();
    let bootstrap_host = host_state.clone();
    let result = async move {
        // Hydrate secrets first, then surface any bundled-install error.
        with_kernel_blocking(bootstrap_host.kernel.clone(), {
            let config_state = config_state.clone();
            move |kernel| {
                config_state
                    .lock()
                    .map_err(|_| "config lock poisoned".to_string())?
                    .bootstrap_secrets(kernel)
            }
        })
        .await?;
        install_result?;

        let (export_profiles, export_transitions) = {
            let config = config_state
                .lock()
                .map_err(|_| "config lock poisoned".to_string())?;
            let host_config = config.get_host_config();
            (host_config.mcp_exports, host_config.mcp_export_transitions)
        };
        let pending_export_profiles = export_profiles.clone();
        let pending_export_transitions = export_transitions.clone();
        let pending_exports = with_kernel_blocking(bootstrap_host.kernel.clone(), move |kernel| {
            for profile_id in mcp_export::stale_principal_ids(
                kernel,
                &pending_export_profiles,
                &pending_export_transitions,
            ) {
                mcp_export::uninstall_principal(kernel, &profile_id)?;
            }
            Ok::<_, String>(mcp_export::pending_principal_installs(
                kernel,
                &pending_export_profiles,
                &pending_export_transitions,
            ))
        })
        .await?;
        for (profile_id, profile) in pending_exports {
            let (manifest, handlers) = mcp_export::principal_install_parts(&profile_id, &profile);
            install_kernel_app_phased(
                bootstrap_host.kernel.clone(),
                bootstrap_host.permission_memory.clone(),
                manifest,
                handlers,
                GrantOrigin::McpExport,
            )
            .await?;
        }
        let completed_transitions: Vec<String> = export_transitions.keys().cloned().collect();
        if !completed_transitions.is_empty() {
            let mut config = config_state
                .lock()
                .map_err(|_| "config lock poisoned".to_string())?;
            for profile_id in completed_transitions {
                config.complete_mcp_export_transition(&profile_id)?;
            }
        }

        let cleanup_clients = {
            let manager = manager_state.clone();
            let surface_ui = surface_ui_state.clone();
            with_kernel_blocking(bootstrap_host.kernel.clone(), move |kernel| {
                let mut manager = manager
                    .lock()
                    .map_err(|_| "app manager lock poisoned".to_string())?;
                let mut surface_ui = surface_ui
                    .lock()
                    .map_err(|_| "surface UI registry lock poisoned".to_string())?;
                manager.reconcile_disabled(kernel, &mut surface_ui)
            })
            .await?
        };
        for client in cleanup_clients {
            client.shutdown();
        }
        let pending_uninstalls = manager_state
            .lock()
            .map_err(|_| "app manager lock poisoned".to_string())?
            .pending_uninstall_ids();
        for id in pending_uninstalls {
            app_lifecycle::remove_agent_identities(&bootstrap_host.lifecycle, &id).await?;
            let secret_names = manager_state
                .lock()
                .map_err(|_| "app manager lock poisoned".to_string())?
                .pending_uninstall_secret_names(&id);
            if !secret_names.is_empty() {
                let owner = AppId::new(&id);
                with_kernel_blocking(bootstrap_host.kernel.clone(), move |kernel| {
                    for name in secret_names {
                        kernel.clear_secret(&SecretRef {
                            owner: owner.clone(),
                            name: SecretName::new(name),
                        });
                    }
                    Ok(())
                })
                .await?;
            }
            let mut config = config_state
                .lock()
                .map_err(|_| "config lock poisoned".to_string())?;
            manager_state
                .lock()
                .map_err(|_| "app manager lock poisoned".to_string())?
                .finish_uninstall(&mut config, &id)?;
        }
        for (id, prepared) in prepared_activations {
            match prepared {
                Ok(prepared) => {
                    app_lifecycle::activate_managed_app(
                        bootstrap_host.lifecycle.clone(),
                        id.clone(),
                        prepared,
                        true,
                    )
                    .await?;
                }
                Err(reason) => {
                    manager_state
                        .lock()
                        .map_err(|_| "app manager lock poisoned".to_string())?
                        .record_failure(&id, reason);
                }
            }
        }
        Ok::<(), String>(())
    }
    .await;
    if result.is_ok()
        && host_state
            .config
            .lock()
            .map(|config| config.mcp_gateway_settings().enabled)
            .unwrap_or(false)
    {
        if let Err(error) = crate::start_gateway_for_host(&host_state) {
            eprintln!("MCP gateway failed to start at bootstrap: {error}");
        }
    }
    if result.is_ok() {
        identities::rebind(host_state.identities.clone()).await?;
        start_file_resource_watcher(&host_state)?;
        routines::start(&host_state.routines)?;
        startup_grants::ask_later(
            host_state.kernel.clone(),
            host_state.permission_memory.take_deferred()?,
        );
    }
    result
}

pub(crate) async fn install_bundled_apps_phased(
    host: Arc<Host>,
    config: Arc<Mutex<HostConfigService>>,
    file_resources: Arc<Mutex<FileResourceRegistryService>>,
) -> Result<(), String> {
    let llm_manifest = app_host_kernel::manifest::seal(llm_provider::llm_provider_manifest());
    install_kernel_app_phased(
        host.kernel.clone(),
        host.permission_memory.clone(),
        llm_manifest,
        llm_provider::llm_provider_handlers(config, host.usage.clone()),
        GrantOrigin::SystemBundled,
    )
    .await?;

    let artifacts_manifest = app_host_kernel::manifest::seal(artifacts_app::artifacts_manifest());
    install_kernel_app_phased(
        host.kernel.clone(),
        host.permission_memory.clone(),
        artifacts_manifest,
        artifacts_app::artifacts_handlers(),
        GrantOrigin::SystemBundled,
    )
    .await?;

    let file_broker = file_broker_manifest();
    let file_broker_sealed = app_host_kernel::manifest::seal(file_broker);

    let permissions_manifest =
        app_host_kernel::manifest::seal(permissions_app::permissions_manifest());
    install_kernel_app_phased(
        host.kernel.clone(),
        host.permission_memory.clone(),
        permissions_manifest,
        permissions_app::permissions_handlers(),
        GrantOrigin::SystemBundled,
    )
    .await?;

    install_kernel_app_phased(
        host.kernel.clone(),
        host.permission_memory.clone(),
        file_broker_sealed,
        file_broker_handlers(file_resources.clone()),
        GrantOrigin::SystemBundled,
    )
    .await?;

    install_kernel_app_phased(
        host.kernel.clone(),
        host.permission_memory.clone(),
        app_host_kernel::manifest::seal(routines::manifest(None)),
        BTreeMap::new(),
        GrantOrigin::SystemBundled,
    )
    .await?;
    install_kernel_app_phased(
        host.kernel.clone(),
        host.permission_memory.clone(),
        app_host_kernel::manifest::seal(routines::notices::manifest()),
        BTreeMap::new(),
        GrantOrigin::SystemBundled,
    )
    .await?;
    let chat_manifest = with_kernel_blocking(host.kernel.clone(), |kernel| {
        Ok(chat_app::chat_manifest_for_kernel(kernel))
    })
    .await?;
    let chat_handlers = chat_app::chat_handlers(host.chat_store.clone());
    install_kernel_app_phased(
        host.kernel.clone(),
        host.permission_memory.clone(),
        chat_manifest,
        chat_handlers,
        GrantOrigin::SystemBundled,
    )
    .await
}

fn start_file_resource_watcher(host: &Host) -> Result<(), String> {
    let mut watcher_slot = host
        .file_resource_watcher
        .lock()
        .map_err(|_| "file resource watcher lock poisoned".to_string())?;
    if watcher_slot.is_none() {
        let watcher = FileResourceWatcher::start(host.kernel.clone(), host.file_resources.clone());
        *watcher_slot = Some(watcher);
    }
    Ok(())
}
