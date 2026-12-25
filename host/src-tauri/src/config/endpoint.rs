//! Provider endpoint normalization, classification and activation policy.
use super::{ConnectorConfig, ConnectorConfigView, ConnectorKind, HostConfig};
use reqwest::Url;

pub(super) fn active_llm_connector_id(config: &HostConfig) -> Option<String> {
    config
        .host
        .default_llm_profile
        .as_ref()
        .map(|profile| format!("{}/{}", config.host.default_llm_provider, profile))
}

pub(super) fn connector_is_cloud(connector: &ConnectorConfig) -> bool {
    match connector.kind {
        ConnectorKind::Ollama | ConnectorKind::OpenAiCompatible => {
            !is_local_base_url(&runtime_base_url(connector.kind, &connector.base_url))
        }
        ConnectorKind::Openai
        | ConnectorKind::Anthropic
        | ConnectorKind::AnthropicOauth
        | ConnectorKind::OpenaiCodex
        | ConnectorKind::GithubCopilot
        | ConnectorKind::Openrouter
        | ConnectorKind::Google
        | ConnectorKind::Mistral
        | ConnectorKind::AmazonBedrock => true,
    }
}

fn is_local_base_url(base_url: &str) -> bool {
    // Keep local-endpoint detection aligned with
    // host/src/lib/settings/connectorProfiles.ts.
    let Ok(url) = Url::parse(base_url) else {
        return false;
    };
    let Some(host) = url.host_str() else {
        return false;
    };
    let unbracketed = host
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .unwrap_or(host);
    if let Ok(ip) = unbracketed.parse::<std::net::IpAddr>() {
        return match ip {
            std::net::IpAddr::V4(v4) => {
                v4.is_loopback() || v4.is_private() || v4.is_unspecified() || v4.is_link_local()
            }
            std::net::IpAddr::V6(v6) => {
                let first = v6.segments()[0];
                let is_unique_local = (first & 0xfe00) == 0xfc00;
                let is_link_local = (first & 0xffc0) == 0xfe80;
                v6.is_loopback() || v6.is_unspecified() || is_unique_local || is_link_local
            }
        };
    }
    let domain = unbracketed.trim_end_matches('.');
    domain.eq_ignore_ascii_case("localhost") || domain.to_ascii_lowercase().ends_with(".local")
}

pub(super) fn cloud_profile_acknowledged(config: &HostConfig, connector_id: &str) -> bool {
    config
        .host
        .cloud_llm_egress_accepted_profiles
        .iter()
        .any(|accepted| accepted == connector_id)
}

pub(super) fn validate_cloud_llm_activation_change(
    current: &HostConfig,
    next: &HostConfig,
) -> Result<(), String> {
    let Some(next_connector_id) = active_llm_connector_id(next) else {
        return Ok(());
    };
    let Some(next_connector) = next.connectors.get(&next_connector_id) else {
        return Err(format!("missing default LLM profile: {next_connector_id}"));
    };
    if !connector_is_cloud(next_connector) || cloud_profile_acknowledged(next, &next_connector_id) {
        return Ok(());
    }

    let current_connector_id = active_llm_connector_id(current);
    let current_is_same_unacknowledged_cloud = current_connector_id.as_deref()
        == Some(next_connector_id.as_str())
        && current_connector_id
            .as_ref()
            .and_then(|id| current.connectors.get(id))
            .map(|old| {
                old.kind == next_connector.kind
                    && runtime_base_url(old.kind, &old.base_url)
                        == runtime_base_url(next_connector.kind, &next_connector.base_url)
            })
            .unwrap_or(false)
        && current_connector_id
            .as_ref()
            .is_some_and(|id| !cloud_profile_acknowledged(current, id));
    if current_is_same_unacknowledged_cloud {
        return Ok(());
    }

    Err(format!(
        "cloud LLM profile '{next_connector_id}' may send chat context, tool inputs/results, and selected artifacts to an external provider. Chat's llm.generate grant is app-static today, so acknowledge the data-egress policy in Settings before making this the default profile"
    ))
}

/// Refuse an address no provider request could use. Applied when a profile is
/// saved, not at load, so an already stored profile never blocks startup.
pub(super) fn validate_base_url(connector: &ConnectorConfigView) -> Result<(), String> {
    let usable = Url::parse(connector.base_url.trim())
        .ok()
        .is_some_and(|url| matches!(url.scheme(), "http" | "https") && url.has_host());
    if usable {
        Ok(())
    } else {
        Err("Enter a full web address for the base URL, starting with http:// or https://.".into())
    }
}

pub(super) fn validate_connector_view(connector: &ConnectorConfigView) -> Result<(), String> {
    if !connector.kind.defaults().oauth_credential_required
        && connector.secret_refs.contains_key("oauth")
    {
        return Err(format!(
            "{} does not accept an OAuth credential",
            connector.id
        ));
    }
    let mut parts = connector.id.split('/');
    let provider = parts.next().unwrap_or_default().trim();
    let profile = parts.next().unwrap_or_default().trim();
    if provider.is_empty() || profile.is_empty() || parts.next().is_some() {
        return Err("connector id must be '<provider>/<profile>'".into());
    }
    if connector.base_url.trim().is_empty() {
        return Err(format!("{} base URL is required", connector.id));
    }
    if connector.default_model.trim().is_empty() {
        return Err(format!("{} default model is required", connector.id));
    }
    if connector.kind.defaults().api_key_required
        && connector
            .secret_refs
            .get("api_key")
            .is_none_or(|secret_ref| secret_ref.trim().is_empty())
    {
        return Err(format!(
            "{} API key secret reference is required",
            connector.id
        ));
    }
    if connector.kind.defaults().oauth_credential_required
        && connector
            .secret_refs
            .get("oauth")
            .is_none_or(|secret_ref| secret_ref.trim().is_empty())
    {
        return Err(format!(
            "{} OAuth secret reference is required",
            connector.id
        ));
    }
    if connector.kind.defaults().oauth_credential_required
        && connector
            .secret_refs
            .get("api_key")
            .is_some_and(|secret_ref| !secret_ref.trim().is_empty())
    {
        return Err(format!(
            "{} cannot configure both API key and OAuth secret references",
            connector.id
        ));
    }
    Ok(())
}

pub(crate) fn runtime_base_url(kind: ConnectorKind, base_url: &str) -> String {
    match kind {
        ConnectorKind::Ollama => {
            let trimmed = base_url.trim_end_matches('/');
            if trimmed.ends_with("/v1") {
                trimmed.to_string()
            } else {
                format!("{trimmed}/v1")
            }
        }
        ConnectorKind::OpenaiCodex => ConnectorKind::OpenaiCodex.defaults().base_url.into(),
        ConnectorKind::OpenAiCompatible
        | ConnectorKind::Openai
        | ConnectorKind::Anthropic
        | ConnectorKind::AnthropicOauth
        | ConnectorKind::GithubCopilot
        | ConnectorKind::Openrouter
        | ConnectorKind::Google
        | ConnectorKind::Mistral
        | ConnectorKind::AmazonBedrock => base_url.trim_end_matches('/').to_string(),
    }
}

#[cfg(test)]
mod tests;
