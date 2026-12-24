//! The host's ways into the kernel mutex. A caller either never waits, or waits
//! on a blocking thread; neither holds the lock while trusted chrome is open.
use std::sync::{Arc, Mutex};

use app_host_kernel::invocation::CapabilityHandler;
use app_host_kernel::kernel::{Kernel, PreparedInstall};
use app_host_kernel::primitives::grant::GrantOrigin;

use crate::command_error::CommandError;
use crate::startup_grants::PermissionMemory;

/// Kernel access for synchronous commands, which Tauri dispatches on the
/// webview's main thread. Must never wait: the kernel mutex is held for the
/// whole duration of a trusted-chrome prompt, and `resolve_approval` — the
/// only way the user's answer reaches the kernel — runs on this same thread.
/// A waiting lock here freezes the window and deadlocks the approval until
/// its timeout. Failing fast lets the frontend simply poll again.
pub(crate) fn with_kernel_now<T>(
    kernel: &Mutex<Kernel>,
    operation: impl FnOnce(&mut Kernel) -> Result<T, String>,
) -> Result<T, CommandError> {
    // This must stay a non-blocking acquire: some handler paths run under the
    // kernel lock and may reach back into host config, so waiting here while a
    // config lock is held would turn lock inversion into a deadlock.
    let mut kernel = kernel.try_lock().map_err(CommandError::lock)?;
    operation(&mut kernel).map_err(Into::into)
}

/// Kernel access for short state transitions. Operations that wait for trusted
/// chrome must use the prepare/approve/commit APIs and call this helper only
/// before and after the wait.
pub(crate) async fn with_kernel_blocking<T: Send + 'static>(
    kernel: Arc<Mutex<Kernel>>,
    operation: impl FnOnce(&mut Kernel) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut kernel = kernel.lock().map_err(|_| "kernel lock poisoned")?;
        operation(&mut kernel)
    })
    .await
    .map_err(|error| format!("kernel task failed: {error}"))?
}

/// Install through the phased kernel API: the kernel lock is never held while
/// trusted chrome waits for the owner.
pub(crate) async fn install_kernel_app_phased(
    kernel: Arc<Mutex<Kernel>>,
    memory: Arc<PermissionMemory>,
    manifest: app_host_kernel::manifest::SealedManifest,
    handlers: std::collections::BTreeMap<app_host_kernel::ids::CapabilityName, CapabilityHandler>,
    origin: GrantOrigin,
) -> Result<(), String> {
    let prepared = with_kernel_blocking(kernel.clone(), move |kernel| {
        let expected_manifest = manifest.clone();
        // Only a live app is upgraded directly. A dormant registration restored
        // from durable state goes through prepare_install, where the kernel
        // picks rebind, compatible in-place upgrade, or replacement and
        // re-requests any manifest grant that went missing while dormant.
        let app_id = &expected_manifest.manifest.app_id;
        if let Ok(installed) = kernel.installed_app(app_id) {
            if kernel.is_app_live(app_id)
                && (installed.manifest != expected_manifest.manifest
                    || installed.content_hash != expected_manifest.content_hash)
                && installed
                    .manifest
                    .has_same_upgrade_contract(&expected_manifest.manifest)
            {
                kernel
                    .upgrade_app(expected_manifest, handlers)
                    .map_err(|error| error.to_string())?;
                return Ok(None);
            }
        }
        match kernel.prepare_install_with_grant_origin(manifest, handlers, origin) {
            Ok(mut prepared) => {
                memory.defer_restored_prompts(kernel, &mut prepared)?;
                Ok(Some(prepared))
            }
            Err(app_host_kernel::KernelError::AppAlreadyInstalled(app_id)) => {
                let installed = kernel
                    .installed_app(&app_id)
                    .map_err(|error| error.to_string())?;
                if installed.manifest == expected_manifest.manifest
                    && installed.content_hash == expected_manifest.content_hash
                {
                    Ok(None)
                } else {
                    Err(format!(
                        "app '{app_id}' is already installed with different content"
                    ))
                }
            }
            Err(error) => Err(error.to_string()),
        }
    })
    .await?;
    let Some(prepared): Option<PreparedInstall> = prepared else {
        return Ok(());
    };
    let approval = tauri::async_runtime::spawn_blocking(move || prepared.await_approval())
        .await
        .map_err(|error| format!("install approval task failed: {error}"))?;
    with_kernel_blocking(kernel, move |kernel| {
        kernel
            .commit_install(approval)
            .map(|_| ())
            .map_err(|error| error.to_string())
    })
    .await
}
