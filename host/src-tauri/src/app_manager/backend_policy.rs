//! Decide whether a declared backend may launch, without starting it.
use crate::package;
use mcp_adapter::stdio::native_backend_sandbox_support;

pub(super) fn backend_policy_error(
    allow_unsafe_native_backends: bool,
    backend: &package::Backend,
) -> Option<String> {
    use package::{Backend, BackendAuthorityMode};

    let native = match backend {
        Backend::McpStdio { authority_mode, .. }
        | Backend::Executable { authority_mode, .. }
        | Backend::AgentWorker { authority_mode, .. } => authority_mode,
        Backend::None | Backend::McpStreamableHttp { .. } => return None,
    };

    match native {
        BackendAuthorityMode::Sandboxed if matches!(backend, Backend::AgentWorker { .. }) => {
            Some("OS sandboxing is not supported for agent-worker backends".into())
        }
        BackendAuthorityMode::Sandboxed => {
            let support = native_backend_sandbox_support();
            if support.supports_sandboxed_execution() {
                None
            } else {
                Some(format!(
                    "sandboxed native backend launch is unsupported on this platform: filesystem={}, network={}",
                    support.filesystem.reason().unwrap_or("unsupported"),
                    support.network.reason().unwrap_or("unsupported"),
                ))
            }
        }
        BackendAuthorityMode::Unsandboxed if allow_unsafe_native_backends => None,
        BackendAuthorityMode::Unsandboxed => Some(
            "unsandboxed native backends require --allow-unsafe-native-backends, the user-level KESTRAL_ALLOW_UNSAFE_NATIVE_BACKENDS=true environment variable, or a debug build"
                .into(),
        ),
    }
}
