//! Verify a planned revision and establish its backend outside manager locks.
use super::{
    app_container_moniker, backend_policy_error, package, ActivationPreparation, AppId, Arc,
    BTreeMap, Backend, CapabilityHandler, CapabilityName, HostConfigService, McpClient, Mutex,
    Path, PathBuf, PreparedActivation, Weak,
};
use crate::agent_worker::{self, AgentEngine, PackageWorkerAgentEngine};
use app_host_kernel::ids::ArtifactTypeName;
use app_host_kernel::invocation::{CapabilityOutcome, HandlerFailure};
use app_host_kernel::primitives::artifact::ArtifactDraft;
use app_host_kernel::JsonObject;
use mcp_adapter::{
    McpToolCall, McpTransport, StdioTransport, StreamableHttpTransport, ToolCallMeta,
};
use serde_json::Value;

impl ActivationPreparation {
    pub(crate) fn prepare(self) -> Result<PreparedActivation, String> {
        let payload_dir = PathBuf::from(&self.revision.payload_dir);
        let actual_digest = package::package_digest(&payload_dir)?;
        if actual_digest != self.revision.package_digest {
            return Err(format!(
                "installed package digest mismatch: expected {}, got {actual_digest}",
                self.revision.package_digest
            ));
        }
        let document = package::read_document(&payload_dir)?;
        let translated = package::translate(&payload_dir, &document)?;
        if let Some(error) =
            backend_policy_error(self.allow_unsafe_native_backends, &translated.backend)
        {
            return Err(error);
        }
        let (handlers, client) = match &translated.backend {
            Backend::None => {
                let mut handlers = crate::managed_data::handlers_for_exports(
                    &self.apps_root,
                    &translated.app_id,
                    &translated.data,
                )?;
                handlers.extend(crate::managed_data::handlers_for_proposals(
                    &self.apps_root,
                    &payload_dir,
                    &translated.app_id,
                    &translated.data,
                    &self.revision.package_digest,
                )?);
                (handlers, None)
            }
            Backend::AgentWorker {
                entry,
                protocol_version,
                ..
            } => {
                let kernel_invoker = self.kernel_invoker.ok_or_else(|| {
                    "agent-worker activation requires the host invocation dispatcher".to_string()
                })?;
                let engine: Arc<dyn AgentEngine> = Arc::new(PackageWorkerAgentEngine::new(
                    payload_dir.join(entry),
                    *protocol_version,
                )?);
                let capabilities = &document.manifest.capabilities;
                let mut handlers = crate::agent_account::handlers(
                    capabilities.iter().map(|capability| &capability.name),
                    &engine,
                );
                handlers.extend(agent_worker::agent_worker_handlers(
                    translated.app_id.clone(),
                    kernel_invoker,
                    engine,
                ));
                (handlers, None)
            }
            backend => {
                let data_dir = match self.data_dir_override {
                    Some(path) => path,
                    None => crate::app_data::active_dir(
                        &self.apps_root,
                        &self.id,
                        &self.revision.revision_id,
                        &document.data,
                        &self.revision.installed_at,
                    )?,
                };
                let client = dial_backend(
                    &payload_dir,
                    &data_dir,
                    &translated.app_id,
                    &document.display_name,
                    backend,
                )?;
                let artifact_type = document
                    .manifest
                    .artifact_types
                    .first()
                    .map(|declaration| declaration.name.clone());
                let call = match (&self.app_config, &document.manifest.config_declarations[..]) {
                    (Some(source), [declaration]) => {
                        client.as_tool_call_with_meta(app_config_meta(
                            source.clone(),
                            self.id.clone(),
                            declaration.default.clone(),
                        ))
                    }
                    _ => client.as_tool_call(),
                };
                let handlers =
                    handlers_for_capabilities(&document.manifest.capabilities, artifact_type, call);
                (handlers, Some(client))
            }
        };
        Ok(PreparedActivation {
            revision_id: self.revision.revision_id,
            translated,
            consumer_grant_requests: document.consumer_grant_requests,
            handlers,
            client,
            lifecycle_generation: self.lifecycle_generation,
            package_digest: self.revision.package_digest,
        })
    }
}

/// Dial an MCP backend and complete the readiness handshake (`tools/list`).
/// This is the only place the manager runs package code, and only after the
/// user has confirmed the install.
fn dial_backend(
    payload_dir: &Path,
    data_dir: &Path,
    app_id: &AppId,
    display_name: &str,
    backend: &Backend,
) -> Result<Arc<McpClient>, String> {
    std::fs::create_dir_all(data_dir)
        .map_err(|error| format!("create app data directory failed: {error}"))?;
    let payload = payload_dir
        .to_str()
        .ok_or_else(|| "package payload path is not UTF-8".to_string())?;
    let data = data_dir
        .to_str()
        .ok_or_else(|| "app data path is not UTF-8".to_string())?;
    let environment = [
        ("APP_HOST_PAYLOAD_DIR", payload),
        ("APP_HOST_DATA_DIR", data),
    ];
    let app_container_name = app_container_moniker(app_id.as_str());
    let transport: Box<dyn McpTransport> = match backend {
        Backend::None => return Err("no backend to dial".into()),
        Backend::McpStdio {
            authority_mode,
            command,
            args,
        } => {
            let resolved = resolve_payload_args(payload_dir, args);
            let args: Vec<&str> = resolved.iter().map(String::as_str).collect();
            match authority_mode {
                package::BackendAuthorityMode::Sandboxed => {
                    let resolved_command = resolve_sandboxed_command(command, payload_dir)?;
                    Box::new(
                        StdioTransport::spawn_sandboxed(
                            &app_container_name,
                            &resolved_command,
                            &args,
                            payload_dir,
                            data_dir,
                            &environment,
                        )
                        .map_err(|error| error.to_string())?,
                    )
                }
                package::BackendAuthorityMode::Unsandboxed => Box::new(
                    StdioTransport::spawn_in_isolated(command, &args, data_dir, &environment)
                        .map_err(|error| error.to_string())?,
                ),
            }
        }
        Backend::McpStreamableHttp { url } => {
            Box::new(StreamableHttpTransport::new(url).map_err(|error| error.to_string())?)
        }
        Backend::Executable {
            authority_mode,
            args,
            platforms,
            ..
        } => {
            let triple = super::current_platform_triple();
            let binary = platforms.get(triple).ok_or_else(|| {
                format!("package ships no executable for this platform ({triple})")
            })?;
            let binary_path = payload_dir.join(binary);
            let path = binary_path.to_string_lossy().to_string();
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            match authority_mode {
                package::BackendAuthorityMode::Sandboxed => Box::new(
                    StdioTransport::spawn_sandboxed(
                        &app_container_name,
                        &path,
                        &args,
                        payload_dir,
                        data_dir,
                        &environment,
                    )
                    .map_err(|error| error.to_string())?,
                ),
                package::BackendAuthorityMode::Unsandboxed => Box::new(
                    StdioTransport::spawn_in_isolated(&path, &args, data_dir, &environment)
                        .map_err(|error| error.to_string())?,
                ),
            }
        }
        Backend::AgentWorker { authority_mode, .. } => {
            let _ = display_name;
            if matches!(authority_mode, package::BackendAuthorityMode::Unsandboxed)
                && !cfg!(debug_assertions)
            {
                return Err("unsandboxed agent-worker backends require --allow-unsafe-native-backends, the user-level KESTRAL_ALLOW_UNSAFE_NATIVE_BACKENDS=true environment variable, or a debug build".into());
            }
            return Err("agent-worker backends use the agent adapter".into());
        }
    };
    let client = Arc::new(McpClient::connect(transport).map_err(|error| error.to_string())?);
    // Readiness probe. Failure here is a failed startup, not a crash.
    client.list_tools().map_err(|error| error.to_string())?;
    Ok(client)
}

fn resolve_payload_args(payload_dir: &Path, args: &[String]) -> Vec<String> {
    args.iter()
        .map(|argument| {
            let candidate = payload_dir.join(argument);
            if !argument.contains("..") && !Path::new(argument).is_absolute() && candidate.is_file()
            {
                candidate.to_string_lossy().to_string()
            } else {
                argument.clone()
            }
        })
        .collect()
}

fn resolve_sandboxed_command(command: &str, payload_dir: &Path) -> Result<String, String> {
    let candidate = Path::new(command);
    if candidate.is_absolute() {
        if candidate.is_file() {
            return Ok(candidate.to_string_lossy().to_string());
        }
        return Err(format!("sandboxed command not found: {command}"));
    }

    let probe_names = vec![command.to_string()];
    #[cfg(windows)]
    let probe_names = {
        let mut probe_names = probe_names;
        if Path::new(command).extension().is_none() {
            probe_names.extend(
                [".exe", ".cmd", ".bat", ".com"]
                    .into_iter()
                    .map(|ext| format!("{command}{ext}")),
            );
        }
        probe_names
    };

    for name in &probe_names {
        let payload_candidate = payload_dir.join(name);
        if payload_candidate.is_file() {
            return Ok(payload_candidate.to_string_lossy().to_string());
        }
    }

    for dir in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()) {
        for name in &probe_names {
            let resolved = dir.join(name);
            if resolved.is_file() {
                return Ok(resolved.to_string_lossy().to_string());
            }
        }
    }

    Err(format!(
        "sandboxed command not found on PATH or under payload: {command}"
    ))
}

/// The `tools/call` `_meta` key carrying the provider's own host-stored config.
const APP_CONFIG_META_KEY: &str = "kestral/app-config";

/// Read the owner's current config for every call, so a saved change applies
/// to the next call without restarting the backend. Until the owner saves a
/// value, the backend receives the declaration's default.
fn app_config_meta(
    source: Weak<Mutex<HostConfigService>>,
    app_id: String,
    default: Option<Value>,
) -> ToolCallMeta {
    Arc::new(move || {
        let config = source
            .upgrade()
            .ok_or_else(|| "host app config is unavailable".to_string())?;
        let stored = config
            .lock()
            .map_err(|_| "config lock poisoned".to_string())?
            .get_app_config(&app_id);
        let effective = match (&default, stored.is_empty()) {
            (Some(Value::Object(default)), true) => default.clone(),
            _ => stored,
        };
        Ok(Some(JsonObject::from_iter([(
            APP_CONFIG_META_KEY.to_string(),
            Value::Object(effective),
        )])))
    })
}

/// Bind each declared capability to a handler that forwards to the backend by
/// capability name. Authored packages declare their capabilities statically,
/// so this needs no live discovery.
fn handlers_for_capabilities(
    declarations: &[app_host_kernel::primitives::capability::CapabilityDeclaration],
    artifact_type: Option<ArtifactTypeName>,
    call: McpToolCall,
) -> BTreeMap<CapabilityName, CapabilityHandler> {
    declarations
        .iter()
        .map(|declaration| {
            let name = &declaration.name;
            let memory = crate::memory_contract::enabled(&declaration.input_schema);
            let tool = name.to_string();
            let call = call.clone();
            let artifact_type = artifact_type.clone();
            let handler: CapabilityHandler = Box::new(move |input, context| {
                if context.cancellation.is_cancelled() {
                    return Err(HandlerFailure("backend call cancelled".into()));
                }
                let bound;
                let arguments = if memory {
                    bound = crate::memory_contract::bind(&tool, input, context)?;
                    &bound
                } else {
                    input
                };
                let result = call(&tool, arguments, context).map_err(HandlerFailure)?;
                let artifacts = match &artifact_type {
                    Some(kind) => vec![ArtifactDraft {
                        artifact_type: kind.clone(),
                        title: format!("{tool} result"),
                        content: result.clone(),
                    }],
                    None => Vec::new(),
                };
                Ok(CapabilityOutcome { result, artifacts })
            });
            (name.clone(), handler)
        })
        .collect()
}
