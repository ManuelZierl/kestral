//! Connecting and disconnecting one configured MCP server. Dialing, discovery
//! and the approval prompt run without any host lock.
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use app_host_kernel::kernel::Kernel;
use app_host_kernel::primitives::grant::GrantOrigin;

use crate::command_error::CommandError;
use crate::config::{HostConfigService, McpTransportConfig};
use crate::kernel_access::with_kernel_blocking;
use crate::mcp::sign_in::McpSignIns;
use crate::mcp::{self, HttpCredential, McpConnections};
use crate::surface_ui::SurfaceUiRegistry;

pub(crate) async fn connect(
    kernel: Arc<Mutex<Kernel>>,
    config: Arc<Mutex<HostConfigService>>,
    connections: Arc<McpConnections>,
    sign_ins: Arc<McpSignIns>,
    profile_root: PathBuf,
    server_id: String,
    allow_unsafe_stdio: bool,
) -> Result<(), CommandError> {
    let reservation = connections.reserve(&server_id)?;
    let (server_config, http_auth_header) = {
        let config = config
            .lock()
            .map_err(|_| "config lock poisoned".to_string())?;
        match config.mcp_server(&server_id) {
            Some(server) => config
                .mcp_http_auth_header(&server_id)
                .map(|header| (server, header)),
            None => Err(format!("unknown MCP server: {server_id}")),
        }
    }?;

    let credential = match http_auth_header {
        Some((name, value)) => HttpCredential::Header(name, value),
        None => sign_ins
            .access_tokens(&server_id, &server_config.transport)?
            .map_or(HttpCredential::None, HttpCredential::SignIn),
    };

    // Dial + handshake + tool discovery with no host lock held.
    let (client, tools) = {
        let server_config = server_config.clone();
        let stdio_data_dir = mcp::stdio_data_dir(&profile_root, &server_id);
        let cancel = reservation.cancel_probe();
        tauri::async_runtime::spawn_blocking(move || {
            mcp::dial_server(
                &stdio_data_dir,
                &server_config,
                credential,
                allow_unsafe_stdio,
                cancel,
            )
        })
        .await
        .map_err(|error| format!("MCP dial task failed: {error}"))??
    };

    // Prepare, prompt, and commit in separate phases so the kernel mutex is
    // not held while trusted chrome waits for the user.
    let (manifest, handlers) =
        mcp::dialed_server_install_parts(&server_id, &server_config, &client, &tools);
    let prepared = with_kernel_blocking(kernel.clone(), move |kernel| {
        kernel
            .prepare_install_with_grant_origin(manifest, handlers, GrantOrigin::ManifestRequested)
            .map_err(|error| error.to_string())
    })
    .await?;
    let approval = tauri::async_runtime::spawn_blocking(move || prepared.await_approval())
        .await
        .map_err(|error| format!("MCP approval task failed: {error}"))?;
    // Once dispatched the blocking job owns both the install and publication;
    // dropping the caller can no longer strand a handler without its client.
    let unisolated =
        allow_unsafe_stdio && matches!(server_config.transport, McpTransportConfig::Stdio { .. });
    with_kernel_blocking(kernel.clone(), move |kernel| {
        reservation.install(kernel, approval, client, unisolated)
    })
    .await?;
    // The server is connected either way; a failed offer is not a failed
    // connection.
    if let Err(error) = mcp::remembered_access::offer(kernel, &profile_root, server_id).await {
        eprintln!("could not offer earlier tool server access again: {error}");
    }
    Ok(())
}

pub(crate) async fn disconnect(
    kernel: Arc<Mutex<Kernel>>,
    connections: Arc<McpConnections>,
    surface_ui: Arc<Mutex<SurfaceUiRegistry>>,
    profile_root: PathBuf,
    server_id: String,
) -> Result<(), String> {
    let removed_app = mcp::app_id_for_server(&server_id);
    tauri::async_runtime::spawn_blocking(move || {
        let transition = mcp::begin_server_disconnect(&connections, &server_id)?;
        let result = kernel
            .lock()
            .map_err(|_| "kernel lock poisoned".to_string())
            .and_then(|mut kernel| {
                if let Err(error) =
                    mcp::remembered_access::remember(&profile_root, &kernel, &server_id)
                {
                    eprintln!("could not remember tool server access: {error}");
                }
                mcp::uninstall_server(&mut kernel, &server_id)
            });
        // Uninstalling an app drops any custom surface UI it registered, so a
        // removed app leaves no bundle behind for a later app to inherit.
        if let Err(error) = result {
            connections
                .rollback_disconnect(&transition)
                .map_err(|state_error| {
                    format!("{error}; disconnect rollback failed: {state_error}")
                })?;
            return Err(error);
        }

        let client = connections.complete_disconnect(&transition)?;
        client.shutdown();
        {
            let mut registry = surface_ui
                .lock()
                .map_err(|_| "surface UI registry lock poisoned".to_string())?;
            registry.remove_app(&removed_app);
        }
        Ok(())
    })
    .await
    .map_err(|error| format!("MCP disconnect task failed: {error}"))?
}

#[cfg(test)]
mod tests;
