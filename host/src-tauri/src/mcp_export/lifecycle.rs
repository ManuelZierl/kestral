//! Editing, enabling and deleting an MCP export profile together with its
//! installed principal. One transition guard covers each change, including the
//! approval prompt, so a profile never disagrees with its principal's grants.
use std::sync::{Arc, Mutex};

use app_host_kernel::kernel::Kernel;
use app_host_kernel::primitives::grant::GrantOrigin;

use crate::config::{HostConfigService, McpExportProfileView};
use crate::kernel_access::{install_kernel_app_phased, with_kernel_blocking};
use crate::mcp_export;
use crate::startup_grants::PermissionMemory;

pub(crate) async fn upsert_profile(
    kernel: &Arc<Mutex<Kernel>>,
    config: &Mutex<HostConfigService>,
    transition: &tokio::sync::Mutex<()>,
    profile: McpExportProfileView,
) -> Result<McpExportProfileView, String> {
    // Serialize against enable/disable/delete. Those hold this guard across a
    // trusted-chrome approval — up to five minutes — while acting on a profile
    // snapshot taken before the wait. An edit slipping in during that window
    // let the pending install commit the stale snapshot, leaving the installed
    // principal's grants permanently disagreeing with the saved profile.
    let _transition_guard = transition.lock().await;
    let saved = config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?
        .mcp_export_profile(&profile.id);
    // Saving what is already saved changes nothing, whether or not it is live.
    if saved.as_ref() == Some(&profile.profile) {
        return Ok(profile);
    }
    let profile_id = profile.id.clone();
    let next = profile.profile.clone();
    let installed = with_kernel_blocking(kernel.clone(), move |kernel| {
        let installed = mcp_export::is_principal_installed(kernel, &profile_id);
        if !installed {
            mcp_export::check_profile_change(kernel, saved.as_ref(), &next)?;
        }
        Ok(installed)
    })
    .await?;
    if installed {
        return Err("Disable this sharing profile before changing it.".into());
    }
    config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?
        .upsert_mcp_export_profile(profile)
}

pub(crate) async fn set_enabled(
    kernel: &Arc<Mutex<Kernel>>,
    config: &Mutex<HostConfigService>,
    transition: &tokio::sync::Mutex<()>,
    memory: Arc<PermissionMemory>,
    profile_id: String,
    enabled: bool,
) -> Result<(), String> {
    let _transition_guard = transition.lock().await;
    let profile = config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?
        .mcp_export_profile(&profile_id)
        .ok_or_else(|| format!("unknown MCP export profile: {profile_id}"))?;
    config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?
        .begin_mcp_export_transition(&profile_id, enabled)?;

    let transition_result = if enabled {
        let installed_profile_id = profile_id.clone();
        let already_installed = with_kernel_blocking(kernel.clone(), move |kernel| {
            Ok(mcp_export::is_principal_installed(
                kernel,
                &installed_profile_id,
            ))
        })
        .await?;
        if already_installed {
            Ok(())
        } else {
            let (manifest, handlers) = mcp_export::principal_install_parts(&profile_id, &profile);
            install_kernel_app_phased(
                kernel.clone(),
                memory,
                manifest,
                handlers,
                GrantOrigin::McpExport,
            )
            .await
        }
    } else {
        let uninstall_id = profile_id.clone();
        with_kernel_blocking(kernel.clone(), move |kernel| {
            if mcp_export::is_principal_installed(kernel, &uninstall_id) {
                mcp_export::uninstall_principal(kernel, &uninstall_id)?;
            }
            Ok(())
        })
        .await
    };
    transition_result?;
    config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?
        .complete_mcp_export_transition(&profile_id)
}

pub(crate) async fn delete_profile(
    kernel: &Arc<Mutex<Kernel>>,
    config: &Mutex<HostConfigService>,
    transition: &tokio::sync::Mutex<()>,
    profile_id: String,
) -> Result<(), String> {
    let _transition_guard = transition.lock().await;
    config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?
        .begin_mcp_export_transition(&profile_id, false)?;
    let uninstall_id = profile_id.clone();
    with_kernel_blocking(kernel.clone(), move |kernel| {
        if mcp_export::is_principal_installed(kernel, &uninstall_id) {
            mcp_export::uninstall_principal(kernel, &uninstall_id)?;
        }
        Ok(())
    })
    .await?;
    config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?
        .delete_mcp_export_profile(&profile_id)
}
