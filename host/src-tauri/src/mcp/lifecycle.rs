//! Connecting and disconnecting one configured MCP server. Dialing, discovery
//! and the approval prompt run without any host lock.
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use app_host_kernel::kernel::Kernel;
use app_host_kernel::primitives::grant::GrantOrigin;

use crate::config::HostConfigService;
use crate::kernel_access::with_kernel_blocking;
use crate::mcp::{self, McpConnections};
use crate::surface_ui::SurfaceUiRegistry;

pub(crate) async fn connect(
    kernel: Arc<Mutex<Kernel>>,
    config: Arc<Mutex<HostConfigService>>,
    connections: Arc<McpConnections>,
    profile_root: PathBuf,
    server_id: String,
    allow_unsafe_stdio: bool,
) -> Result<(), String> {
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

    // Dial + handshake + tool discovery with no host lock held.
    let dialed = {
        let server_config = server_config.clone();
        let stdio_data_dir = mcp::stdio_data_dir(&profile_root, &server_id);
        tauri::async_runtime::spawn_blocking(move || {
            mcp::dial_server(
                &stdio_data_dir,
                &server_config,
                http_auth_header,
                allow_unsafe_stdio,
            )
        })
        .await
        .map_err(|error| format!("MCP dial task failed: {error}"))
    };
    let (client, tools) = match dialed {
        Ok(Ok(dialed)) => dialed,
        Ok(Err(error)) | Err(error) => {
            if error.contains("HTTP 401") {
                return Err(format!(
                    "MCP HTTP authentication failed (401 Unauthorized). Add or update this server's authentication credential, then retry. Technical detail: {error}"
                ));
            }
            return Err(error);
        }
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
    with_kernel_blocking(kernel.clone(), move |kernel| {
        reservation.install(kernel, approval, client)
    })
    .await
}

pub(crate) async fn disconnect(
    kernel: Arc<Mutex<Kernel>>,
    connections: Arc<McpConnections>,
    surface_ui: Arc<Mutex<SurfaceUiRegistry>>,
    server_id: String,
) -> Result<(), String> {
    let removed_app = mcp::app_id_for_server(&server_id);
    tauri::async_runtime::spawn_blocking(move || {
        let transition = mcp::begin_server_disconnect(&connections, &server_id)?;
        let result = kernel
            .lock()
            .map_err(|_| "kernel lock poisoned".to_string())
            .and_then(|mut kernel| mcp::uninstall_server(&mut kernel, &server_id));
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
