//! Platforms without a native backend sandbox. Every request is refused.
use super::process::{SandboxLaunch, SandboxedProcess};
use super::McpError;

const UNSUPPORTED: &str = "no OS filesystem and network sandbox exists for this platform";

pub(super) fn probe() -> Result<(), &'static str> {
    Err(UNSUPPORTED)
}

pub(super) fn launch(launch: &SandboxLaunch<'_>) -> Result<SandboxedProcess, McpError> {
    let SandboxLaunch {
        owner,
        command,
        args: _,
        payload_dir: _,
        readable_files: _,
        data_dir: _,
    } = launch;
    Err(McpError::Transport(format!(
        "refusing to run '{command}' for {owner}: {UNSUPPORTED}"
    )))
}
