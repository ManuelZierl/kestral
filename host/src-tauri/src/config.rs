//! Host-owned configuration: the persisted host config document and
//! `HostConfigService`, which owns it together with the secret backend.
//! Cohesive parts live in child modules: `endpoint` (egress classification and
//! activation policy), `provider_credentials` (provider credential component),
//! `secret_store` (secret backends), `mcp` (MCP server, export and gateway
//! settings) and `probe` (direct Settings connector probes).
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use jsonschema::validator_for;
use serde::{de::Deserializer, Deserialize, Serialize};
use serde_json::{Map, Value};

use app_host_kernel::ids::{AppId, SecretName, SecretRef};
use app_host_kernel::kernel::Kernel;
use app_host_kernel::manifest::AppManifest;
use app_host_kernel::JsonObject;

use crate::atomic_json::{
    persist_json_document, standard_writer, AtomicFileWriter, AtomicJsonError,
};

mod endpoint;
mod mcp;
mod probe;
mod provider_credentials;
pub(crate) mod required_when;
mod secret_store;

use endpoint::{
    active_llm_connector_id, cloud_profile_acknowledged, connector_is_cloud,
    validate_cloud_llm_activation_change, validate_connector_view,
};
pub(crate) use endpoint::{runtime_base_url, validate_base_url};
use mcp::{
    mcp_http_auth_owner, validate_mcp_export_profile, validate_mcp_gateway_settings,
    validate_mcp_server_view,
};
pub use mcp::{
    McpExportInteraction, McpExportProfile, McpExportProfileView, McpExportedCapability,
    McpGatewaySettings, McpHttpAuthentication, McpServerConfig, McpServerConfigView,
    McpTransportConfig,
};
pub use probe::{
    run_connector_test, ConnectionTestResult, ConnectorProbe, ModelInfo, ModelListResult,
};
use provider_credentials::OAuthRotationLocks;
pub(crate) use secret_store::clear_all_indexed_secrets;
use secret_store::{restore_secret_values, secret_store_path};
pub use secret_store::{InMemorySecretStore, OsProtectedSecretStore, SecretStorage};

// -- Host config --------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostConfig {
    pub version: u32,
    pub host: HostDefaults,
    pub apps: BTreeMap<String, AppConfigEntry>,
    pub connectors: BTreeMap<String, ConnectorConfig>,
    pub mcp_servers: BTreeMap<String, McpServerConfig>,
    pub mcp_exports: BTreeMap<String, McpExportProfile>,
    /// Desired lifecycle changes that were durably started but not yet
    /// reconciled with the kernel. Startup resumes these idempotently.
    pub mcp_export_transitions: BTreeMap<String, bool>,
    pub mcp_gateway: McpGatewaySettings,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostDefaults {
    pub default_llm_provider: String,
    #[serde(deserialize_with = "deserialize_required_option")]
    pub default_llm_profile: Option<String>,
    pub cloud_llm_egress_accepted_profiles: Vec<String>,
    pub app_data_backup_retention: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppConfigEntry {
    pub settings: JsonObject,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum CompareAppConfigResult {
    Updated { config: JsonObject },
    Conflict { current: JsonObject },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Hash)]
#[serde(rename_all = "kebab-case")]
pub enum ConnectorKind {
    Ollama,
    OpenAiCompatible,
    Openai,
    Anthropic,
    AnthropicOauth,
    OpenaiCodex,
    GithubCopilot,
    Openrouter,
    Google,
    Mistral,
    AmazonBedrock,
}

pub struct ConnectorKindDefaults {
    pub base_url: &'static str,
    pub api_key_required: bool,
    pub oauth_credential_required: bool,
}

impl ConnectorKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ollama => "ollama",
            Self::OpenAiCompatible => "open-ai-compatible",
            Self::Openai => "openai",
            Self::Anthropic => "anthropic",
            Self::AnthropicOauth => "anthropic-oauth",
            Self::OpenaiCodex => "openai-codex",
            Self::GithubCopilot => "github-copilot",
            Self::Openrouter => "openrouter",
            Self::Google => "google",
            Self::Mistral => "mistral",
            Self::AmazonBedrock => "amazon-bedrock",
        }
    }

    pub const fn defaults(self) -> ConnectorKindDefaults {
        match self {
            Self::Ollama => ConnectorKindDefaults {
                base_url: "http://localhost:11434",
                api_key_required: false,
                oauth_credential_required: false,
            },
            Self::OpenAiCompatible => ConnectorKindDefaults {
                base_url: "https://api.openai.com/v1",
                api_key_required: false,
                oauth_credential_required: false,
            },
            Self::Openai => ConnectorKindDefaults {
                base_url: "https://api.openai.com/v1",
                api_key_required: true,
                oauth_credential_required: false,
            },
            Self::Anthropic => ConnectorKindDefaults {
                base_url: "https://api.anthropic.com",
                api_key_required: true,
                oauth_credential_required: false,
            },
            Self::AnthropicOauth => ConnectorKindDefaults {
                base_url: "https://api.anthropic.com",
                api_key_required: false,
                oauth_credential_required: true,
            },
            Self::OpenaiCodex => ConnectorKindDefaults {
                base_url: "https://chatgpt.com/backend-api",
                api_key_required: false,
                oauth_credential_required: true,
            },
            Self::GithubCopilot => ConnectorKindDefaults {
                base_url: "https://api.githubcopilot.com",
                api_key_required: false,
                oauth_credential_required: true,
            },
            Self::Openrouter => ConnectorKindDefaults {
                base_url: "https://openrouter.ai/api/v1",
                api_key_required: true,
                oauth_credential_required: false,
            },
            Self::Google => ConnectorKindDefaults {
                base_url: "https://generativelanguage.googleapis.com",
                api_key_required: true,
                oauth_credential_required: false,
            },
            Self::Mistral => ConnectorKindDefaults {
                base_url: "https://api.mistral.ai/v1",
                api_key_required: true,
                oauth_credential_required: false,
            },
            Self::AmazonBedrock => ConnectorKindDefaults {
                base_url: "https://bedrock-runtime.us-east-1.amazonaws.com",
                api_key_required: true,
                oauth_credential_required: false,
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ModelVariant {
    Minimal,
    Low,
    Medium,
    High,
    Xhigh,
    Max,
}

impl ModelVariant {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Minimal => "minimal",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Xhigh => "xhigh",
            Self::Max => "max",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TextVerbosity {
    Low,
    Medium,
    High,
}

impl TextVerbosity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectorConfig {
    pub kind: ConnectorKind,
    pub base_url: String,
    pub default_model: String,
    #[serde(deserialize_with = "deserialize_required_option")]
    pub default_variant: Option<ModelVariant>,
    #[serde(deserialize_with = "deserialize_required_option")]
    pub default_text_verbosity: Option<TextVerbosity>,
    pub secret_refs: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectorConfigView {
    pub id: String,
    pub kind: ConnectorKind,
    pub base_url: String,
    pub default_model: String,
    #[serde(default)]
    pub default_variant: Option<ModelVariant>,
    #[serde(default)]
    pub default_text_verbosity: Option<TextVerbosity>,
    #[serde(default)]
    pub secret_refs: BTreeMap<String, String>,
}

fn deserialize_required_option<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum LlmEgressZone {
    Local,
    Cloud,
}

impl LlmEgressZone {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Cloud => "cloud",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LlmProfileRuntime {
    pub connector_id: String,
    pub kind: ConnectorKind,
    pub base_url: String,
    pub egress_zone: LlmEgressZone,
    pub default_model: String,
    pub default_variant: Option<ModelVariant>,
    pub default_text_verbosity: Option<TextVerbosity>,
    pub api_key_secret_ref: Option<String>,
    pub oauth_secret_ref: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct HostConfigStoreDocument {
    version: u32,
    config: HostConfig,
}

pub struct HostConfigService {
    oauth_locks: OAuthRotationLocks,
    path: Option<PathBuf>,
    secrets_path: Option<PathBuf>,
    document: HostConfig,
    secrets: Box<dyn SecretStorage>,
    writer: Arc<dyn AtomicFileWriter>,
}

impl Default for HostConfigService {
    fn default() -> Self {
        Self {
            oauth_locks: OAuthRotationLocks::default(),
            path: None,
            secrets_path: None,
            document: default_host_config(),
            secrets: Box::new(InMemorySecretStore::new()),
            writer: standard_writer(),
        }
    }
}

impl HostConfigService {
    pub(crate) fn validate_persisted_documents(
        config_path: &Path,
        secrets_path: &Path,
    ) -> Result<(), String> {
        if config_path.exists() {
            let value: Value = serde_json::from_slice(&fs::read(config_path).map_err(|error| {
                format!(
                    "read host config '{}' failed: {error}",
                    config_path.display()
                )
            })?)
            .map_err(|error| format!("parse host config failed: {error}"))?;
            let document: HostConfigStoreDocument = serde_json::from_value(value)
                .map_err(|error| format!("parse host config failed: {error}"))?;
            if document.version != 3 {
                return Err(format!(
                    "unsupported host config storage version: {}",
                    document.version
                ));
            }
            validate_host_config(&document.config)?;
        }
        secret_store::validate_reference_document(secrets_path)?;
        Ok(())
    }

    /// Load from disk. The stored document is config-only (v2); secret values
    /// live in OS credentials behind the sidecar `host-secrets.json` index.
    pub fn new(config_path: PathBuf) -> Result<Self, String> {
        let secret_namespace = config_path.display().to_string();
        Self::with_writer_and_namespace(config_path, secret_namespace, standard_writer())
    }

    pub fn new_with_namespace(
        config_path: PathBuf,
        secret_namespace: String,
    ) -> Result<Self, String> {
        Self::with_writer_and_namespace(config_path, secret_namespace, standard_writer())
    }

    fn with_writer_and_namespace(
        config_path: PathBuf,
        secret_namespace: String,
        writer: Arc<dyn AtomicFileWriter>,
    ) -> Result<Self, String> {
        if let Some(parent) = config_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("create host config directory failed: {error}"))?;
        }

        let secrets_path = secret_store_path(&config_path);
        let fresh_document = (!config_path.exists()).then(|| HostConfigStoreDocument {
            version: 3,
            config: fresh_host_config(),
        });

        // Read the raw JSON to handle version detection without schema lock-in.
        let raw = if config_path.exists() {
            fs::read_to_string(&config_path)
                .map_err(|error| format!("read host config failed: {error}"))?
        } else {
            serde_json::to_string_pretty(
                fresh_document
                    .as_ref()
                    .expect("fresh document exists when config file is absent"),
            )
            .map_err(|error| format!("serialize fresh host config failed: {error}"))?
        };

        let parsed: Value = serde_json::from_str(&raw)
            .map_err(|error| format!("parse host config failed: {error}"))?;
        let version = parsed.get("version").and_then(Value::as_u64).unwrap_or(0) as u32;

        let (document, secrets_store) = match version {
            3 => {
                let stored: HostConfigStoreDocument = serde_json::from_value(parsed)
                    .map_err(|error| format!("parse host config failed: {error}"))?;
                let config = stored.config;
                validate_host_config(&config)?;
                let store = OsProtectedSecretStore::with_namespace(
                    secrets_path.clone(),
                    secret_namespace.clone(),
                )?;
                (config, Box::new(store) as Box<dyn SecretStorage>)
            }
            other => {
                return Err(format!("unsupported host config storage version: {other}"));
            }
        };

        if let Some(document) = &fresh_document {
            persist_json_document(&config_path, document, "fresh host config", writer.as_ref())
                .map_err(AtomicJsonError::into_message)?;
        }

        let service = Self {
            oauth_locks: OAuthRotationLocks::default(),
            path: Some(config_path),
            secrets_path: Some(secrets_path),
            document,
            secrets: secrets_store,
            writer,
        };
        service.validate_active_llm_credential(&service.document)?;
        Ok(service)
    }

    pub fn get_host_config(&self) -> HostConfig {
        self.document.clone()
    }

    pub fn secret_storage_path(&self) -> Option<&Path> {
        self.secrets_path.as_deref()
    }

    pub fn update_host_config(&mut self, patch: JsonObject) -> Result<HostConfig, String> {
        let mut current = serde_json::to_value(&self.document)
            .map_err(|error| format!("serialize host config failed: {error}"))?;
        merge_value(&mut current, Value::Object(patch));
        let next: HostConfig = serde_json::from_value(current)
            .map_err(|error| format!("invalid host config patch: {error}"))?;
        validate_host_config(&next)?;
        validate_cloud_llm_activation_change(&self.document, &next)?;
        self.validate_active_llm_credential(&next)?;
        let previous = self.document.clone();
        self.document = next;
        self.persist_current(previous)?;
        Ok(self.document.clone())
    }

    pub fn get_app_config(&self, app_id: &str) -> JsonObject {
        self.document
            .apps
            .get(app_id)
            .map(|entry| entry.settings.clone())
            .unwrap_or_default()
    }

    pub fn update_app_config(
        &mut self,
        app_id: &str,
        manifest: &AppManifest,
        config: JsonObject,
    ) -> Result<JsonObject, String> {
        validate_saved_app_config(manifest, app_id, &config)?;
        self.persist_app_config(app_id, config)
    }

    pub fn compare_and_update_app_config(
        &mut self,
        app_id: &str,
        manifest: &AppManifest,
        expected: JsonObject,
        config: JsonObject,
    ) -> Result<CompareAppConfigResult, String> {
        validate_saved_app_config(manifest, app_id, &config)?;
        let current = self.get_app_config(app_id);
        if current != expected {
            return Ok(CompareAppConfigResult::Conflict { current });
        }
        let config = self.persist_app_config(app_id, config)?;
        Ok(CompareAppConfigResult::Updated { config })
    }

    fn persist_app_config(
        &mut self,
        app_id: &str,
        config: JsonObject,
    ) -> Result<JsonObject, String> {
        let mut candidate = self.document.clone();
        let entry = candidate
            .apps
            .entry(app_id.to_string())
            .or_insert_with(|| AppConfigEntry {
                settings: Map::new(),
            });
        entry.settings = config;
        let updated = entry.settings.clone();
        self.persist_candidate(candidate)?;
        Ok(updated)
    }

    pub fn validate_candidate_app_config(
        &self,
        app_id: &str,
        manifest: &AppManifest,
        config: JsonObject,
    ) -> Result<JsonObject, String> {
        validate_app_config(manifest, app_id, &config)?;
        Ok(config)
    }

    /// Remove an app's stored config entry (its "app data"). Used by
    /// uninstall when the user chooses to purge data. Absent entry is a no-op.
    pub fn remove_app_config(&mut self, app_id: &str) -> Result<(), String> {
        if !self.document.apps.contains_key(app_id) {
            return Ok(());
        }
        let previous = self.document.clone();
        self.document.apps.remove(app_id);
        self.persist_current(previous)?;
        Ok(())
    }

    pub fn list_connector_configs(&self) -> Vec<ConnectorConfigView> {
        self.document
            .connectors
            .iter()
            .map(|(id, connector)| ConnectorConfigView {
                id: id.clone(),
                kind: connector.kind,
                base_url: connector.base_url.clone(),
                default_model: connector.default_model.clone(),
                default_variant: connector.default_variant,
                default_text_verbosity: connector.default_text_verbosity,
                secret_refs: connector.secret_refs.clone(),
            })
            .collect()
    }

    pub fn upsert_connector_config(
        &mut self,
        connector: ConnectorConfigView,
    ) -> Result<ConnectorConfigView, String> {
        self.upsert_connector_config_inner(connector, false)
    }

    pub fn upsert_connector_config_with_egress_acknowledgement(
        &mut self,
        connector: ConnectorConfigView,
    ) -> Result<ConnectorConfigView, String> {
        self.upsert_connector_config_inner(connector, true)
    }

    fn upsert_connector_config_inner(
        &mut self,
        connector: ConnectorConfigView,
        acknowledge_data_egress: bool,
    ) -> Result<ConnectorConfigView, String> {
        validate_connector_view(&connector)?;
        validate_base_url(&connector.base_url)?;
        // A secret ref is addressed by (owner, local_name); two connectors
        // sharing one would make rotating or clearing one silently change the
        // other. Reject creating that collision at upsert time. (Existing state
        // is deliberately not re-validated at load, so a previously-saved
        // config still starts.)
        for key_kind in ["api_key", "oauth"] {
            let Some(incoming_ref) = connector.secret_refs.get(key_kind) else {
                continue;
            };
            for (existing_id, existing) in &self.document.connectors {
                if existing.secret_refs.iter().any(|(kind, name)| {
                    name == incoming_ref && (existing_id != &connector.id || kind != key_kind)
                }) {
                    return Err(format!(
                        "the {key_kind} secret name '{incoming_ref}' is already used by connector '{existing_id}'; choose a different name"
                    ));
                }
            }
        }
        let mut next = self.document.clone();
        if next.connectors.get(&connector.id).is_none_or(|old| {
            old.kind != connector.kind
                || runtime_base_url(old.kind, &old.base_url)
                    != runtime_base_url(connector.kind, &connector.base_url)
        }) {
            next.host
                .cloud_llm_egress_accepted_profiles
                .retain(|id| id != &connector.id);
        }
        next.connectors.insert(
            connector.id.clone(),
            ConnectorConfig {
                kind: connector.kind,
                base_url: connector.base_url.clone(),
                default_model: connector.default_model.clone(),
                default_variant: connector.default_variant,
                default_text_verbosity: connector.default_text_verbosity,
                secret_refs: connector.secret_refs.clone(),
            },
        );
        if acknowledge_data_egress {
            let updated_connector = next
                .connectors
                .get(&connector.id)
                .expect("the connector was inserted above");
            if !connector_is_cloud(updated_connector) {
                return Err(
                    "data-egress acknowledgement is only valid for a cloud LLM profile".into(),
                );
            }
            if !cloud_profile_acknowledged(&next, &connector.id) {
                next.host
                    .cloud_llm_egress_accepted_profiles
                    .push(connector.id.clone());
            }
        }
        validate_cloud_llm_activation_change(&self.document, &next)?;
        self.validate_active_llm_credential(&next)?;
        let previous = self.document.clone();
        self.document = next;
        self.persist_current(previous)?;
        Ok(connector)
    }

    pub fn delete_connector_config(&mut self, connector_id: &str) -> Result<(), String> {
        if active_llm_connector_id(&self.document).as_deref() == Some(connector_id) {
            return Err(format!(
                "cannot delete the default LLM profile '{connector_id}'; clear it or choose a new default first"
            ));
        }
        if !self.document.connectors.contains_key(connector_id) {
            return Err(format!("unknown connector profile: {connector_id}"));
        }
        let previous = self.document.clone();
        let mut next = previous.clone();
        next.connectors.remove(connector_id);
        // A deleted profile's egress acknowledgment must not carry over to a
        // later profile re-created under the same id.
        next.host
            .cloud_llm_egress_accepted_profiles
            .retain(|accepted| accepted != connector_id);
        // Drop the stored credentials too, for the same reason the egress
        // acknowledgment above is dropped: secret names are derived
        // deterministically from the connector id, so a key left behind is
        // silently adopted by the next profile created under that id — even
        // one pointing at a different `base_url`. Deleting a profile is how a
        // user revokes a leaked key, so it has to actually remove it.
        //
        let removed_refs: Vec<String> = previous
            .connectors
            .get(connector_id)
            .map(|removed| removed.secret_refs.values().cloned().collect())
            .unwrap_or_default();
        let secrets_to_clear: Vec<(SecretRef, Option<String>)> = removed_refs
            .into_iter()
            .filter(|secret_ref| {
                !next.connectors.values().any(|connector| {
                    connector
                        .secret_refs
                        .values()
                        .any(|name| name == secret_ref)
                })
            })
            .map(|secret_ref| {
                // Connector credentials live under the `llm-provider` owner,
                // the same one bootstrap and profile reads/writes use.
                let ref_ = SecretRef {
                    owner: AppId::new("llm-provider"),
                    name: SecretName::new(secret_ref),
                };
                self.secrets.read(&ref_).map(|value| (ref_, value))
            })
            .collect::<Result<_, _>>()?;
        let mut cleared_secrets = Vec::new();
        for (ref_, previous_value) in secrets_to_clear {
            if let Err(error) = self.secrets.clear(&ref_) {
                let rollback_errors = restore_secret_values(self.secrets.as_mut(), cleared_secrets);
                let failure = format!(
                    "connector profile '{connector_id}' was not removed because clearing its \
                     stored credential failed: {error}"
                );
                return if rollback_errors.is_empty() {
                    Err(failure)
                } else {
                    Err(format!(
                        "{failure}; restoring cleared credentials failed: {}",
                        rollback_errors.join(", ")
                    ))
                };
            }
            cleared_secrets.push((ref_, previous_value));
        }

        self.document = next;
        if let Err(error) = self.persist() {
            if error.is_indeterminate() {
                return Err(error.into_message());
            }
            self.document = previous;
            let error = error.into_message();
            let rollback_errors = restore_secret_values(self.secrets.as_mut(), cleared_secrets);
            return if rollback_errors.is_empty() {
                Err(error)
            } else {
                Err(format!(
                    "{error}; restoring cleared credentials failed: {}",
                    rollback_errors.join(", ")
                ))
            };
        }
        Ok(())
    }

    pub fn put_secret(
        &mut self,
        kernel: &mut Kernel,
        owner: &AppId,
        local_name: &str,
        value: String,
    ) -> Result<(), String> {
        if owner == &mcp_http_auth_owner() {
            return Err("MCP HTTP credentials use the dedicated host credential path".into());
        }
        if local_name.trim().is_empty() {
            return Err("secret local name must not be empty".into());
        }
        let ref_ = SecretRef {
            owner: owner.clone(),
            name: SecretName::new(local_name),
        };
        self.secrets.write(&ref_, value.clone())?;
        kernel.put_secret(ref_, value);
        self.refresh_active_llm_secret(kernel);
        Ok(())
    }

    pub fn clear_secret(
        &mut self,
        kernel: &mut Kernel,
        owner: &AppId,
        local_name: &str,
    ) -> Result<(), String> {
        if owner == &mcp_http_auth_owner() {
            return Err("MCP HTTP credentials use the dedicated host credential path".into());
        }
        if local_name.trim().is_empty() {
            return Err("secret local name must not be empty".into());
        }
        let ref_ = SecretRef {
            owner: owner.clone(),
            name: SecretName::new(local_name),
        };
        self.secrets.clear(&ref_)?;
        kernel.clear_secret(&ref_);
        self.refresh_active_llm_secret(kernel);
        Ok(())
    }

    /// Remove a persisted app-owned secret after the kernel has already
    /// revoked its broker copy. Kept separate so uninstall file cleanup does
    /// not need to hold the kernel mutex.
    pub fn clear_secret_persisted(
        &mut self,
        owner: &AppId,
        local_name: &str,
    ) -> Result<(), String> {
        if local_name.trim().is_empty() {
            return Err("secret local name must not be empty".into());
        }
        let ref_ = SecretRef {
            owner: owner.clone(),
            name: SecretName::new(local_name),
        };
        self.secrets.clear(&ref_)
    }

    /// Fail with a plain explanation when credentials cannot be stored on this
    /// computer at all. The platform error goes to the log only.
    pub(crate) fn require_credential_store(&self) -> Result<(), String> {
        self.secrets.probe().map_err(|error| {
            eprintln!("credential store unavailable: {error}");
            "This computer has no usable credential store, so Kestral cannot keep a key or a \
             sign-in. On Linux, install and unlock a Secret Service provider such as GNOME \
             Keyring or KWallet, then restart Kestral."
                .to_string()
        })
    }

    pub fn has_secret(&self, owner: &AppId, local_name: &str) -> Result<bool, String> {
        if owner == &mcp_http_auth_owner() {
            return Err("MCP HTTP credentials use the dedicated host credential path".into());
        }
        let ref_ = SecretRef {
            owner: owner.clone(),
            name: SecretName::new(local_name),
        };
        self.secrets.check(&ref_)
    }

    pub fn current_llm_profile(&self) -> Result<Option<LlmProfileRuntime>, String> {
        let Some(connector_id) = active_llm_connector_id(&self.document) else {
            return Ok(None);
        };
        self.llm_profile(&connector_id)
            .map(Some)
            .map_err(|_| format!("missing default LLM profile: {connector_id}"))
    }

    /// Resolve a specific connector profile by its full connector id
    /// (e.g. `llm-provider/local-ollama`). Chat pins the active profile per
    /// message and passes it through `llm.generate`, so one message never
    /// silently splits across providers when the default changes mid-run.
    pub fn llm_profile(&self, connector_id: &str) -> Result<LlmProfileRuntime, String> {
        let connector = self
            .document
            .connectors
            .get(connector_id)
            .ok_or_else(|| format!("unknown LLM profile: {connector_id}"))?;
        for name in connector.secret_refs.values() {
            if self.document.connectors.iter().any(|(id, other)| {
                id != connector_id
                    && other
                        .secret_refs
                        .values()
                        .any(|candidate| candidate == name)
            }) {
                return Err(format!(
                    "LLM profile '{connector_id}' shares a credential with another profile"
                ));
            }
        }
        let egress_zone = if connector_is_cloud(connector) {
            LlmEgressZone::Cloud
        } else {
            LlmEgressZone::Local
        };
        Ok(LlmProfileRuntime {
            connector_id: connector_id.to_string(),
            kind: connector.kind,
            base_url: runtime_base_url(connector.kind, &connector.base_url),
            egress_zone,
            default_model: connector.default_model.clone(),
            default_variant: connector.default_variant,
            default_text_verbosity: connector.default_text_verbosity,
            api_key_secret_ref: connector.secret_refs.get("api_key").cloned(),
            oauth_secret_ref: connector.secret_refs.get("oauth").cloned(),
        })
    }

    /// Resolve a profile that Chat may pin. Every configured profile now has
    /// its own broker-scoped credential (`llm_profile:<connector_id>:*`), so
    /// credential-bearing profiles no longer need to be the global default.
    /// Cloud profiles still require explicit data-egress acknowledgement unless
    /// they are already the active default.
    pub fn selectable_chat_llm_profile(
        &self,
        connector_id: &str,
    ) -> Result<LlmProfileRuntime, String> {
        let profile = self.llm_profile(connector_id)?;
        if !self.llm_profile_cloud_egress_allowed(connector_id)? {
            return Err(format!(
                "cloud LLM profile '{connector_id}' requires data-egress acknowledgement in Settings before it can be selected"
            ));
        }
        Ok(profile)
    }

    /// Return whether a configured LLM profile is allowed to be invoked without
    /// bypassing cloud data-egress acknowledgement. Local profiles and
    /// acknowledged cloud profiles are allowed; an already-active default
    /// profile remains allowed for compatibility.
    pub fn llm_profile_cloud_egress_allowed(&self, connector_id: &str) -> Result<bool, String> {
        let connector = self
            .document
            .connectors
            .get(connector_id)
            .ok_or_else(|| format!("unknown LLM profile: {connector_id}"))?;
        if !connector_is_cloud(connector)
            || cloud_profile_acknowledged(&self.document, connector_id)
        {
            return Ok(true);
        }
        Ok(active_llm_connector_id(&self.document).as_deref() == Some(connector_id))
    }

    /// Put an app's stored secrets back into the kernel broker. The kernel
    /// forgets them whenever the app leaves it, which includes disabling and
    /// updating, so every activation restores the names the app declares.
    pub fn restore_app_secrets(
        &self,
        kernel: &mut Kernel,
        owner: &AppId,
        names: Vec<SecretName>,
    ) -> Result<(), String> {
        for name in names {
            let ref_ = SecretRef {
                owner: owner.clone(),
                name,
            };
            if let Some(value) = self.secrets.read(&ref_)? {
                kernel.put_secret(ref_, value);
            }
        }
        Ok(())
    }

    /// Rehydrate all persisted secrets into the kernel broker and sync the
    /// active LLM key. Called at startup so the broker starts from the same
    /// state as the on-disk store, not just the synthetic active key.
    pub fn bootstrap_secrets(&self, kernel: &mut Kernel) -> Result<(), String> {
        for (ref_, value) in self.secrets.all()? {
            if ref_.owner == mcp_http_auth_owner() {
                continue;
            }
            kernel.put_secret(ref_, value);
        }
        // Diagnostic (quiet when healthy): the active-LLM alias `active_api_key`
        // is broker-only and re-derived here on every launch. If chat later
        // reports "secret 'active_api_key' has not been stored", a warning here
        // names the failing branch — and the *absence* of any warning means
        // this rehydration was skipped entirely (i.e. phased startup returned
        // early before `bootstrap_secrets` ran).
        match self.current_llm_profile() {
            Ok(Some(profile)) => {
                if let Some(local_name) = profile.api_key_secret_ref.or(profile.oauth_secret_ref) {
                    let ref_ = SecretRef {
                        owner: AppId::new("llm-provider"),
                        name: SecretName::new(&local_name),
                    };
                    match self.secrets.read(&ref_) {
                        Ok(Some(_)) => {}
                        Ok(None) => eprintln!(
                            "[secret-bootstrap] active profile '{}' key '{}' MISSING from secret store; active_api_key will be empty",
                            profile.connector_id, local_name
                        ),
                        Err(error) => eprintln!(
                            "[secret-bootstrap] active profile '{}' key '{}' read FAILED: {error}",
                            profile.connector_id, local_name
                        ),
                    }
                }
            }
            Ok(None) => {}
            Err(error) => eprintln!("[secret-bootstrap] no resolvable active LLM profile: {error}"),
        }
        self.refresh_active_llm_secret(kernel);
        Ok(())
    }

    // -- Provider credentials (see `provider_credentials`) -------------------

    /// Obtain a profile's OAuth rotation coordinator under the config lock,
    /// then release the config lock before waiting on it.
    pub(crate) fn oauth_lock(&mut self, id: &str) -> Arc<std::sync::Mutex<()>> {
        self.oauth_locks.lock(id)
    }

    pub(crate) fn require_current_credential(
        &self,
        profile: &LlmProfileRuntime,
        expected: Option<&str>,
    ) -> Result<(), String> {
        let current = self.llm_profile(&profile.connector_id)?;
        provider_credentials::require_current(self.secrets.as_ref(), &current, profile, expected)
    }

    /// Read an OAuth credential for a configured LLM profile. Backend-only:
    /// callers receive the serialized credential only inside trusted Rust.
    pub fn read_llm_profile_oauth_credential(
        &self,
        connector_id: &str,
    ) -> Result<Option<String>, String> {
        let profile = self.llm_profile(connector_id)?;
        provider_credentials::read_oauth(self.secrets.as_ref(), &profile)
    }

    /// Persist a profile OAuth credential without exposing it to a frontend.
    /// Kernel alias synchronization is deliberately separate for handler-side
    /// rotations, which execute without access to the kernel mutex.
    pub fn write_llm_profile_oauth_credential_persisted(
        &mut self,
        connector_id: &str,
        credential: String,
    ) -> Result<(), String> {
        let profile = self.llm_profile(connector_id)?;
        provider_credentials::write_oauth(self.secrets.as_mut(), &profile, &credential)
    }

    pub fn write_llm_profile_oauth_credential(
        &mut self,
        kernel: &mut Kernel,
        connector_id: &str,
        credential: String,
    ) -> Result<(), String> {
        self.write_llm_profile_oauth_credential_persisted(connector_id, credential)?;
        self.refresh_active_llm_secret(kernel);
        Ok(())
    }

    pub fn sync_active_llm_secret(&self, kernel: &mut Kernel) -> Result<(), String> {
        let active = self.current_llm_profile()?;
        provider_credentials::sync_active_alias(self.secrets.as_ref(), kernel, active.as_ref())
    }

    /// Sync every configured LLM profile's credentials into the kernel broker
    /// under its canonical per-profile secret name.
    pub fn refresh_llm_profile_secrets(&self, kernel: &mut Kernel) {
        provider_credentials::project_profiles(
            self.secrets.as_ref(),
            kernel,
            &self.document.connectors,
        );
    }

    /// Clear per-profile broker credentials for a removed LLM connector profile.
    pub fn clear_llm_profile_secrets(kernel: &mut Kernel, connector_id: &str) {
        provider_credentials::clear_profile(kernel, connector_id);
    }

    /// Keep the broker's per-profile LLM credentials and active LLM alias
    /// current. A profile may validly have no API key until the user enters
    /// one; handlers requiring it fail when invoked, while callers that
    /// require it up front use `sync_active_llm_secret`.
    pub fn refresh_active_llm_secret(&self, kernel: &mut Kernel) {
        self.refresh_llm_profile_secrets(kernel);
        // No usable active profile: the alias must not linger.
        let active = self.current_llm_profile().ok().flatten();
        provider_credentials::refresh_active_alias(self.secrets.as_ref(), kernel, active.as_ref());
    }

    fn validate_active_llm_credential(&self, config: &HostConfig) -> Result<(), String> {
        let Some(connector_id) = active_llm_connector_id(config) else {
            return Ok(());
        };
        let connector = config
            .connectors
            .get(&connector_id)
            .ok_or_else(|| format!("missing default LLM profile: {connector_id}"))?;
        provider_credentials::require_oauth_login(self.secrets.as_ref(), &connector_id, connector)
    }

    fn persist(&self) -> Result<(), AtomicJsonError> {
        self.persist_document(&self.document)
    }

    fn persist_current(&mut self, previous: HostConfig) -> Result<(), String> {
        match self.persist() {
            Ok(()) => Ok(()),
            Err(error) if error.is_indeterminate() => Err(error.into_message()),
            Err(error) => {
                self.document = previous;
                Err(error.into_message())
            }
        }
    }

    fn persist_candidate(&mut self, candidate: HostConfig) -> Result<(), String> {
        match self.persist_document(&candidate) {
            Ok(()) => {
                self.document = candidate;
                Ok(())
            }
            Err(error) if error.is_indeterminate() => {
                self.document = candidate;
                Err(error.into_message())
            }
            Err(error) => Err(error.into_message()),
        }
    }

    fn persist_document(&self, document: &HostConfig) -> Result<(), AtomicJsonError> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        persist_json_document(
            path,
            &HostConfigStoreDocument {
                version: 3,
                config: document.clone(),
            },
            "host config",
            self.writer.as_ref(),
        )
    }
}

fn default_host_config() -> HostConfig {
    let mut apps = BTreeMap::new();
    apps.insert(
        "chat".into(),
        AppConfigEntry {
            settings: Map::from_iter([
                (String::from("max_iterations"), Value::from(10)),
                (String::from("show_metadata"), Value::from(false)),
                (String::from("show_thinking"), Value::from(false)),
                (String::from("record_injected_context"), Value::from(false)),
            ]),
        },
    );
    apps.insert(
        "llm-provider".into(),
        AppConfigEntry {
            settings: Map::new(),
        },
    );

    HostConfig {
        version: 2,
        host: HostDefaults {
            default_llm_provider: "llm-provider".into(),
            default_llm_profile: None,
            cloud_llm_egress_accepted_profiles: vec![],
            app_data_backup_retention: 1,
        },
        apps,
        connectors: BTreeMap::new(),
        mcp_servers: BTreeMap::new(),
        mcp_exports: BTreeMap::new(),
        mcp_export_transitions: BTreeMap::new(),
        mcp_gateway: McpGatewaySettings::default(),
    }
}

pub(crate) const KESTRAL_GITMCP_SERVER_ID: &str = "kestral-docs";

fn fresh_host_config() -> HostConfig {
    let mut config = default_host_config();
    // This is a discoverable shortcut, not startup work. Saved MCP servers
    // remain inert until the owner explicitly chooses Connect.
    config.mcp_servers.insert(
        KESTRAL_GITMCP_SERVER_ID.into(),
        McpServerConfig {
            display_name: "Kestral documentation".into(),
            transport: McpTransportConfig::StreamableHttp {
                url: "https://gitmcp.io/ManuelZierl/kestral".into(),
                authentication: McpHttpAuthentication::None,
            },
        },
    );
    config
}

fn validate_host_config(config: &HostConfig) -> Result<(), String> {
    if config.version != 2 {
        return Err(format!("unsupported config version: {}", config.version));
    }
    if config.host.default_llm_provider.trim().is_empty() {
        return Err("default_llm_provider must not be empty".into());
    }
    if config
        .host
        .default_llm_profile
        .as_ref()
        .is_some_and(|profile| profile.trim().is_empty())
    {
        return Err("default_llm_profile must be null or non-empty".into());
    }
    if config.host.app_data_backup_retention == 0 {
        return Err("app_data_backup_retention must be at least 1".into());
    }
    for connector_id in &config.host.cloud_llm_egress_accepted_profiles {
        if connector_id.trim().is_empty() {
            return Err("cloud_llm_egress_accepted_profiles must not contain empty ids".into());
        }
    }
    if let Some(active_connector_id) = active_llm_connector_id(config) {
        if !config.connectors.contains_key(&active_connector_id) {
            return Err(format!(
                "missing default LLM profile: {active_connector_id}"
            ));
        }
    }
    for (id, connector) in &config.connectors {
        validate_connector_view(&ConnectorConfigView {
            id: id.clone(),
            kind: connector.kind,
            base_url: connector.base_url.clone(),
            default_model: connector.default_model.clone(),
            default_variant: connector.default_variant,
            default_text_verbosity: connector.default_text_verbosity,
            secret_refs: connector.secret_refs.clone(),
        })?;
    }
    for (id, server) in &config.mcp_servers {
        validate_mcp_server_view(&McpServerConfigView {
            id: id.clone(),
            display_name: server.display_name.clone(),
            transport: server.transport.clone(),
        })?;
    }
    for (id, profile) in &config.mcp_exports {
        validate_mcp_export_profile(id, profile)?;
    }
    validate_mcp_gateway_settings(&config.mcp_gateway)?;
    Ok(())
}

/// What an owner or app may save. Stored settings are held only to the schema.
fn validate_saved_app_config(
    manifest: &AppManifest,
    app_id: &str,
    config: &JsonObject,
) -> Result<(), String> {
    validate_app_config(manifest, app_id, config)?;
    let missing = manifest
        .config_declarations
        .iter()
        .find_map(|declaration| required_when::missing_setting(&declaration.json_schema, config));
    missing.map_or(Ok(()), Err)
}

fn validate_app_config(
    manifest: &AppManifest,
    app_id: &str,
    config: &JsonObject,
) -> Result<(), String> {
    match manifest.config_declarations.as_slice() {
        [] => Err(format!("app '{app_id}' declares no configurable settings")),
        [declaration] => validate_json_against_schema(
            &Value::Object(config.clone()),
            &declaration.json_schema,
            &format!("config declaration '{}' for app '{app_id}'", declaration.name),
        ),
        _ => Err(format!(
            "app '{app_id}' declares multiple config sections; host storage currently supports exactly one"
        )),
    }
}

fn validate_json_against_schema(
    instance: &Value,
    schema: &JsonObject,
    described_as: &str,
) -> Result<(), String> {
    let validator = validator_for(&Value::Object(schema.clone()))
        .map_err(|error| format!("invalid schema for {described_as}: {error}"))?;
    let mut messages: Vec<String> = validator
        .iter_errors(instance)
        .map(|error| format!("{}: {}", error.instance_path, error))
        .collect();
    if messages.is_empty() {
        return Ok(());
    }
    messages.sort();
    Err(format!("invalid {described_as}: {}", messages.join("; ")))
}

fn merge_value(target: &mut Value, patch: Value) {
    match (target, patch) {
        (Value::Object(target_object), Value::Object(patch_object)) => {
            for (key, patch_value) in patch_object {
                match target_object.get_mut(&key) {
                    Some(target_value) => merge_value(target_value, patch_value),
                    None => {
                        target_object.insert(key, patch_value);
                    }
                }
            }
        }
        (target_slot, patch_value) => *target_slot = patch_value,
    }
}

pub const LLM_PROFILE_SECRET_PREFIX: &str = "llm_profile:";

pub fn active_llm_api_key_secret() -> SecretName {
    SecretName::new("active_api_key")
}

pub fn llm_profile_api_key_secret(connector_id: &str) -> SecretName {
    SecretName::new(format!("{LLM_PROFILE_SECRET_PREFIX}{connector_id}:api_key"))
}

pub fn llm_profile_oauth_secret(connector_id: &str) -> SecretName {
    SecretName::new(format!("{LLM_PROFILE_SECRET_PREFIX}{connector_id}:oauth"))
}

#[cfg(test)]
mod tests;
