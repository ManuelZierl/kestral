//! Verify a planned revision and establish its backend outside manager locks.
use super::{
    backend_policy_error, package, ActivationPreparation, AppId, Arc, BTreeMap, Backend,
    CapabilityHandler, CapabilityName, HostConfigService, McpClient, Mutex, Path, PathBuf,
    PreparedActivation, Weak,
};
use crate::agent_worker::{self, AgentEngine, PackageWorkerAgentEngine, WorkerIsolation};
use crate::surface_files::SurfaceFiles;
use app_host_kernel::errors::KernelError;
use app_host_kernel::ids::{ArtifactTypeName, SecretName};
use app_host_kernel::invocation::{CapabilityOutcome, HandlerFailure, InvocationContext};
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
                authority_mode,
                ..
            } => {
                let kernel_invoker = self.kernel_invoker.ok_or_else(|| {
                    "agent-worker activation requires the host invocation dispatcher".to_string()
                })?;
                let isolation = match authority_mode {
                    package::BackendAuthorityMode::Sandboxed => WorkerIsolation::Sandboxed {
                        app_id: translated.app_id.clone(),
                        payload_dir: payload_dir.clone(),
                    },
                    package::BackendAuthorityMode::Unsandboxed => WorkerIsolation::Unsandboxed,
                };
                let engine: Arc<dyn AgentEngine> = Arc::new(PackageWorkerAgentEngine::new(
                    payload_dir.join(entry),
                    *protocol_version,
                    isolation,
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
                let client = dial_backend(&payload_dir, &data_dir, &translated.app_id, backend)?;
                let artifact_type = document
                    .manifest
                    .artifact_types
                    .first()
                    .map(|declaration| declaration.name.clone());
                let config = match (self.app_config, &document.manifest.config_declarations[..]) {
                    (Some(source), [declaration]) => Some(AppConfigSource {
                        source,
                        app_id: self.id.clone(),
                        default: declaration.default.clone(),
                    }),
                    _ => None,
                };
                let secrets = deliverable_secrets(backend, &document.manifest.connectors);
                let call = provider_tool_call(&client, config, secrets);
                let handlers = handlers_for_capabilities(
                    &AppId::new(self.id.as_str()),
                    &document.manifest.capabilities,
                    artifact_type,
                    call,
                    &self.surface_files,
                );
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
                            app_id.as_str(),
                            &resolved_command,
                            &args,
                            payload_dir,
                            data_dir,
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
                        app_id.as_str(),
                        &path,
                        &args,
                        payload_dir,
                        data_dir,
                    )
                    .map_err(|error| error.to_string())?,
                ),
                package::BackendAuthorityMode::Unsandboxed => Box::new(
                    StdioTransport::spawn_in_isolated(&path, &args, data_dir, &environment)
                        .map_err(|error| error.to_string())?,
                ),
            }
        }
        Backend::AgentWorker { .. } => {
            return Err("agent-worker backends use the agent adapter".into())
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

    // Kestral ships Node, so a sandboxed app needs no installation of its own.
    if command == "node" {
        let node = crate::agent_worker_protocol::package_node()?;
        if node.is_file() {
            return Ok(node.to_string_lossy().to_string());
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

/// The `tools/call` `_meta` key carrying the provider's own broker secrets.
const APP_SECRETS_META_KEY: &str = "kestral/app-secrets";

/// Shorter values are not credentials worth hiding, and replacing them would
/// corrupt ordinary output.
const MIN_REDACTED_SECRET_BYTES: usize = 4;

struct AppConfigSource {
    source: Weak<Mutex<HostConfigService>>,
    app_id: String,
    default: Option<Value>,
}

impl AppConfigSource {
    /// Read the owner's current config for every call, so a saved change
    /// applies to the next call without restarting the backend. Until the
    /// owner saves a value, the backend receives the declaration's default.
    fn current(&self) -> Result<JsonObject, String> {
        let config = self
            .source
            .upgrade()
            .ok_or_else(|| "host app config is unavailable".to_string())?;
        let stored = config
            .lock()
            .map_err(|_| "config lock poisoned".to_string())?
            .get_app_config(&self.app_id);
        Ok(match (&self.default, stored.is_empty()) {
            (Some(Value::Object(default)), true) => default.clone(),
            _ => stored,
        })
    }
}

/// The secret names a backend may receive: the exact names its own manifest
/// declares, and only over the stdio pipe of a process this host started. A
/// packaged HTTP endpoint is another party and never receives them.
fn deliverable_secrets(
    backend: &Backend,
    connectors: &[app_host_kernel::manifest::ConnectorDeclaration],
) -> Vec<SecretName> {
    match backend {
        Backend::McpStdio { .. } | Backend::Executable { .. } => connectors
            .iter()
            .flat_map(|connector| connector.secret_names.iter().cloned())
            .collect(),
        Backend::None | Backend::McpStreamableHttp { .. } | Backend::AgentWorker { .. } => {
            Vec::new()
        }
    }
}

/// The values the owner has stored for `names`, from the snapshot the broker
/// scoped to this invocation. A name without a value is left out, so the
/// backend can report which one it needs.
fn stored_secrets<'a>(
    names: &'a [SecretName],
    context: &'a InvocationContext,
) -> Result<Vec<(&'a SecretName, &'a str)>, String> {
    let mut stored = Vec::new();
    for name in names {
        match context.secrets.resolve(name) {
            Ok(value) => stored.push((name, value)),
            Err(KernelError::UnknownSecret(_)) => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(stored)
}

/// The call seam for a packaged backend: the provider's own config and
/// secrets travel in `_meta`, beside the arguments, and secret values that
/// come back verbatim are removed before the result leaves the handler.
fn provider_tool_call(
    client: &Arc<McpClient>,
    config: Option<AppConfigSource>,
    secrets: Vec<SecretName>,
) -> McpToolCall {
    if config.is_none() && secrets.is_empty() {
        return client.as_tool_call();
    }
    let names = secrets.clone();
    let meta: ToolCallMeta = Arc::new(move |context| {
        let mut meta = JsonObject::new();
        if let Some(config) = &config {
            meta.insert(APP_CONFIG_META_KEY.into(), Value::Object(config.current()?));
        }
        if !names.is_empty() {
            let values = stored_secrets(&names, context)?
                .into_iter()
                .map(|(name, value)| (name.to_string(), Value::from(value)))
                .collect();
            meta.insert(APP_SECRETS_META_KEY.into(), Value::Object(values));
        }
        Ok(Some(meta))
    });
    let call = client.as_tool_call_with_meta(meta);
    if secrets.is_empty() {
        return call;
    }
    Arc::new(move |tool, arguments, context| {
        let result = call(tool, arguments, context);
        let mut values: Vec<&str> = stored_secrets(&secrets, context)?
            .into_iter()
            .map(|(_, value)| value.trim())
            .filter(|value| value.len() >= MIN_REDACTED_SECRET_BYTES)
            .collect();
        // Longest first, so a value contained in another leaves no remainder.
        values.sort_unstable_by_key(|value| std::cmp::Reverse(value.len()));
        match result {
            Ok(result) => Ok(redact_value(result, &values)),
            Err(error) => Err(redact_text(error, &values)),
        }
    })
}

/// Remove verbatim copies of delivered secrets. This stops accidental echoes,
/// such as an error quoting a request; it cannot stop a backend that encodes
/// or splits the value first.
fn redact_text(text: String, secrets: &[&str]) -> String {
    secrets.iter().fold(text, |text, secret| {
        if text.contains(secret) {
            text.replace(secret, "[redacted]")
        } else {
            text
        }
    })
}

fn redact_value(value: Value, secrets: &[&str]) -> Value {
    match value {
        Value::String(text) => Value::String(redact_text(text, secrets)),
        Value::Array(items) => items
            .into_iter()
            .map(|item| redact_value(item, secrets))
            .collect(),
        Value::Object(fields) => Value::Object(
            fields
                .into_iter()
                .map(|(key, value)| (redact_text(key, secrets), redact_value(value, secrets)))
                .collect(),
        ),
        other => other,
    }
}

/// Bind each declared capability to a handler that forwards to the backend by
/// capability name. Authored packages declare their capabilities statically,
/// so this needs no live discovery.
fn handlers_for_capabilities(
    app_id: &AppId,
    declarations: &[app_host_kernel::primitives::capability::CapabilityDeclaration],
    artifact_type: Option<ArtifactTypeName>,
    call: McpToolCall,
    files: &Arc<SurfaceFiles>,
) -> BTreeMap<CapabilityName, CapabilityHandler> {
    declarations
        .iter()
        .map(|declaration| {
            let name = &declaration.name;
            let memory = crate::memory_contract::enabled(&declaration.input_schema);
            let takes_file = crate::surface_files::enabled(&declaration.input_schema);
            let takes_attached = crate::app_files::takes_attached(&declaration.input_schema);
            let creates_files = crate::app_files::creates_files(&declaration.input_schema);
            let files = files.clone();
            let tool = name.to_string();
            let call = call.clone();
            let artifact_type = artifact_type.clone();
            let app_id = app_id.clone();
            let handler: CapabilityHandler = Box::new(move |input, context| {
                if context.cancellation.is_cancelled() {
                    return Err(HandlerFailure("backend call cancelled".into()));
                }
                let bound;
                let arguments = if memory {
                    let mut with_receipt = crate::memory_contract::bind(&tool, input, context)?;
                    if tool == crate::memory_contract::DOCUMENT_ADD {
                        files
                            .documents
                            .bind(&app_id, input, context, &mut with_receipt)?;
                    }
                    bound = with_receipt;
                    &bound
                } else if takes_file {
                    bound = files.bind(&app_id, input, context)?;
                    &bound
                } else if takes_attached {
                    bound = files.app_files.bind(input, context)?;
                    &bound
                } else {
                    input
                };
                let result = call(&tool, arguments, context).map_err(HandlerFailure)?;
                let (result, title, content) = if creates_files {
                    let created = files.app_files.keep(result, context)?;
                    (created.result, created.title, created.content)
                } else {
                    (result.clone(), None, result)
                };
                let artifacts = match &artifact_type {
                    Some(kind) => vec![ArtifactDraft {
                        artifact_type: kind.clone(),
                        title: title.unwrap_or_else(|| format!("{tool} result")),
                        content,
                    }],
                    None => Vec::new(),
                };
                Ok(CapabilityOutcome { result, artifacts })
            });
            (name.clone(), handler)
        })
        .collect()
}

#[cfg(test)]
mod tests;
