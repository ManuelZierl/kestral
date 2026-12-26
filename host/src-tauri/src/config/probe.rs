//! Direct connector HTTP probes for Settings. A probe is captured under the
//! config lock and sent without it, and it never follows redirects.
use reqwest::blocking::Client;
use serde::Serialize;

use app_host_kernel::ids::{AppId, SecretName, SecretRef};

use super::{validate_base_url, ConnectorKind, HostConfigService, ModelVariant, TextVerbosity};

#[derive(Debug, Clone, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectionTestResult {
    pub ok: bool,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ModelInfo {
    pub id: String,
    pub display_name: Option<String>,
    pub variants: Vec<ModelVariant>,
    pub text_verbosity: Vec<TextVerbosity>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ModelListResult {
    pub models: Vec<ModelInfo>,
    pub message: String,
}

/// Everything a connector HTTP probe needs, captured under the config lock.
/// The probe itself runs without the lock so a slow provider can never block
/// commands that need config access (see the lock-ordering note in lib.rs).
#[derive(Debug, Clone)]
pub struct ConnectorProbe {
    pub kind: ConnectorKind,
    pub url: Option<String>,
    pub api_key: Option<String>,
}

impl HostConfigService {
    pub fn test_connector_config(
        &self,
        connector_id: &str,
    ) -> Result<ConnectionTestResult, String> {
        run_connector_test(&self.connector_probe(connector_id)?)
    }

    pub fn connector_probe(&self, connector_id: &str) -> Result<ConnectorProbe, String> {
        let connector = self
            .document
            .connectors
            .get(connector_id)
            .ok_or_else(|| format!("unknown connector profile: {connector_id}"))?;
        Ok(self.draft_probe(
            connector.kind,
            &connector.base_url,
            connector.secret_refs.get("api_key").map(String::as_str),
        ))
    }

    /// Build a probe from unsaved draft fields, so model discovery can run
    /// before the profile is complete enough to save (a default model is
    /// required to save, but discovery is how you find one).
    pub fn draft_probe(
        &self,
        kind: ConnectorKind,
        base_url: &str,
        api_key_secret_name: Option<&str>,
    ) -> ConnectorProbe {
        let owner = AppId::new("llm-provider");
        let api_key = api_key_secret_name.and_then(|name| {
            let ref_ = SecretRef {
                owner,
                name: SecretName::new(name),
            };
            self.secrets.read(&ref_).ok().flatten()
        });
        match kind {
            ConnectorKind::Ollama => ConnectorProbe {
                kind: ConnectorKind::Ollama,
                url: Some(format!("{}/api/tags", base_url.trim_end_matches('/'))),
                api_key: None,
            },
            ConnectorKind::OpenAiCompatible
            | ConnectorKind::Openai
            | ConnectorKind::Openrouter
            | ConnectorKind::Mistral => ConnectorProbe {
                kind,
                url: Some(format!("{}/models", base_url.trim_end_matches('/'))),
                api_key,
            },
            ConnectorKind::Anthropic
            | ConnectorKind::AnthropicOauth
            | ConnectorKind::OpenaiCodex
            | ConnectorKind::GithubCopilot
            | ConnectorKind::Google
            | ConnectorKind::AmazonBedrock => ConnectorProbe {
                kind,
                url: None,
                api_key,
            },
        }
    }
}

pub fn run_connector_test(probe: &ConnectorProbe) -> Result<ConnectionTestResult, String> {
    let response = send_probe(probe, "connection failed")?;
    if response.status().is_success() {
        Ok(ConnectionTestResult {
            ok: true,
            message: "Connection succeeded".into(),
        })
    } else {
        Err(format!("provider returned {}", response.status()))
    }
}

fn send_probe(
    probe: &ConnectorProbe,
    failure_label: &str,
) -> Result<reqwest::blocking::Response, String> {
    let url = probe
        .url
        .as_ref()
        .ok_or_else(|| unsupported_direct_probe(probe.kind))?;
    validate_base_url(url)?;
    let client = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|error| format!("http client setup failed: {error}"))?;
    let mut request = client.get(url);
    if let Some(key) = &probe.api_key {
        request = request.bearer_auth(key);
    }
    request
        .send()
        .map_err(|error| format!("{failure_label}: {error}"))
}

fn unsupported_direct_probe(kind: ConnectorKind) -> String {
    let kind = match kind {
        ConnectorKind::Ollama => "ollama",
        ConnectorKind::OpenAiCompatible => "open-ai-compatible",
        ConnectorKind::Openai => "openai",
        ConnectorKind::Anthropic => "anthropic",
        ConnectorKind::AnthropicOauth => "anthropic-oauth",
        ConnectorKind::OpenaiCodex => "openai-codex",
        ConnectorKind::GithubCopilot => "github-copilot",
        ConnectorKind::Openrouter => "openrouter",
        ConnectorKind::Google => "google",
        ConnectorKind::Mistral => "mistral",
        ConnectorKind::AmazonBedrock => "amazon-bedrock",
    };
    format!(
        "direct HTTP connection testing is unsupported for '{}' profiles; use worker model capabilities instead",
        kind
    )
}
