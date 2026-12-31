//! MCP client servers, outbound export profiles and gateway listener settings
//! stored in host config, plus their host-owned credentials.
use serde::{Deserialize, Serialize};

use app_host_kernel::ids::{AppId, SecretName, SecretRef};

use super::{deserialize_required_option, HostConfigService};

/// How to reach a configured MCP server. Mirrors the adapter's transports;
/// stored in host-owned config, never inside the kernel. Configuring a
/// server records it — nothing connects or installs until the user says so.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum McpTransportConfig {
    Stdio {
        command: String,
        args: Vec<String>,
    },
    StreamableHttp {
        url: String,
        authentication: McpHttpAuthentication,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum McpHttpAuthentication {
    None,
    StaticHeader {
        header_name: String,
        value_prefix: String,
    },
    /// The owner signs in at the provider the server names (`mcp::sign_in`).
    #[serde(rename = "oauth")]
    OAuth {
        /// For providers that do not register Kestral by themselves.
        #[serde(deserialize_with = "deserialize_required_option")]
        client_id: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpServerConfig {
    pub display_name: String,
    pub transport: McpTransportConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpServerConfigView {
    pub id: String,
    pub display_name: String,
    pub transport: McpTransportConfig,
}

// -- MCP export profiles (outbound gateway) -----------------------------------

/// One capability a profile exports, named exactly. Remote clients never
/// submit these; they are resolved host-side from the profile.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpExportedCapability {
    pub provider: String,
    pub capability: String,
}

/// How much local interaction each remote call requires. This becomes the
/// grant condition on the virtual principal's grants, so local trusted
/// chrome stays authoritative — especially for `RequiresApproval`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum McpExportInteraction {
    #[default]
    RequiresApproval,
    Notify,
    Silent,
}

/// One outbound export: which capabilities a remote MCP client may reach,
/// under which policy. Nothing is exported by default — profiles start
/// disabled, hold no token, and export an explicit capability list only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpExportProfile {
    pub display_name: String,
    pub enabled: bool,
    pub capabilities: Vec<McpExportedCapability>,
    pub interaction: McpExportInteraction,
    /// Grant lifetime in seconds; absent = non-expiring (each use may still
    /// require local approval per `interaction`).
    #[serde(deserialize_with = "deserialize_required_option")]
    pub expires_after_seconds: Option<std::num::NonZeroU32>,
    /// Ceiling on remote `tools/call` requests per minute for this profile.
    pub rate_limit_per_minute: u32,
    /// Return capability result payloads to the remote client. When false,
    /// remote clients only learn that the call completed.
    pub expose_results: bool,
    /// Return produced artifact summaries (id, type, title) to the remote
    /// client. Artifact content never leaves the host either way.
    pub expose_artifacts: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpExportProfileView {
    pub id: String,
    #[serde(flatten)]
    pub profile: McpExportProfile,
}

/// Listener settings for the outbound MCP gateway. Loopback-only by design:
/// public exposure goes through a local tunnel (e.g. Cloudflare Tunnel),
/// which forwards to this listener but is NOT authentication — bearer
/// tokens are checked on every request regardless.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpGatewaySettings {
    pub enabled: bool,
    pub bind_address: String,
    /// Origin header values accepted in addition to localhost origins.
    pub allowed_origins: Vec<String>,
    /// OAuth 2.1 protected-resource metadata + audience validation is staged
    /// but NOT implemented; validation rejects `true` until it is correct.
    pub oauth_enabled: bool,
}

impl Default for McpGatewaySettings {
    fn default() -> Self {
        Self {
            enabled: false,
            bind_address: default_gateway_bind(),
            allowed_origins: Vec::new(),
            oauth_enabled: false,
        }
    }
}

fn default_gateway_bind() -> String {
    "127.0.0.1:8137".to_string()
}

impl HostConfigService {
    pub fn list_mcp_servers(&self) -> Vec<McpServerConfigView> {
        self.document
            .mcp_servers
            .iter()
            .map(|(id, server)| McpServerConfigView {
                id: id.clone(),
                display_name: server.display_name.clone(),
                transport: server.transport.clone(),
            })
            .collect()
    }

    pub fn mcp_server(&self, server_id: &str) -> Option<McpServerConfig> {
        self.document.mcp_servers.get(server_id).cloned()
    }

    pub fn mcp_http_auth_header(
        &self,
        server_id: &str,
    ) -> Result<Option<(String, String)>, String> {
        let server = self
            .document
            .mcp_servers
            .get(server_id)
            .ok_or_else(|| format!("unknown MCP server: {server_id}"))?;
        let McpTransportConfig::StreamableHttp { authentication, .. } = &server.transport else {
            return Ok(None);
        };
        let McpHttpAuthentication::StaticHeader {
            header_name,
            value_prefix,
        } = authentication
        else {
            return Ok(None);
        };
        let secret = self
            .secrets
            .read(&mcp_http_auth_ref(server_id))?
            .ok_or_else(|| {
                format!(
                    "MCP server '{server_id}' needs an HTTP authentication credential; add it in Tool server settings"
                )
            })?;
        Ok(Some((
            header_name.clone(),
            format!("{value_prefix}{secret}"),
        )))
    }

    pub fn put_mcp_http_auth_secret(
        &mut self,
        server_id: &str,
        value: String,
    ) -> Result<(), String> {
        if value.trim().is_empty() {
            return Err("MCP HTTP authentication credential must not be empty".into());
        }
        if value.len() > 64 * 1024 {
            return Err("MCP HTTP authentication credential is too large".into());
        }
        let server = self
            .document
            .mcp_servers
            .get(server_id)
            .ok_or_else(|| format!("unknown MCP server: {server_id}"))?;
        if !matches!(
            server.transport,
            McpTransportConfig::StreamableHttp {
                authentication: McpHttpAuthentication::StaticHeader { .. }
                    | McpHttpAuthentication::OAuth { client_id: Some(_) },
                ..
            }
        ) {
            return Err(format!(
                "MCP server '{server_id}' is not configured for HTTP authentication"
            ));
        }
        self.secrets.write(&mcp_http_auth_ref(server_id), value)
    }

    pub fn clear_mcp_http_auth_secret(&mut self, server_id: &str) -> Result<(), String> {
        if !self.document.mcp_servers.contains_key(server_id) {
            return Err(format!("unknown MCP server: {server_id}"));
        }
        self.secrets.clear(&mcp_http_auth_ref(server_id))
    }

    pub fn has_mcp_http_auth_secret(&self, server_id: &str) -> Result<bool, String> {
        if !self.document.mcp_servers.contains_key(server_id) {
            return Err(format!("unknown MCP server: {server_id}"));
        }
        self.secrets.check(&mcp_http_auth_ref(server_id))
    }

    /// The secret that belongs to an entered client ID, if there is one.
    pub(crate) fn mcp_client_secret(&self, server_id: &str) -> Result<Option<String>, String> {
        self.secrets.read(&mcp_http_auth_ref(server_id))
    }

    pub(crate) fn mcp_sign_in(&self, server_id: &str) -> Result<Option<String>, String> {
        self.secrets.read(&mcp_sign_in_ref(server_id))
    }

    /// Keep or, with None, delete the sign-in, unless the server was changed
    /// since it was made for `transport`.
    pub(crate) fn store_mcp_sign_in(
        &mut self,
        server_id: &str,
        transport: &McpTransportConfig,
        sign_in: Option<String>,
    ) -> Result<(), String> {
        let unchanged = self
            .document
            .mcp_servers
            .get(server_id)
            .is_some_and(|server| &server.transport == transport);
        if !unchanged {
            return Err("the tool server was changed or deleted meanwhile".into());
        }
        match sign_in {
            Some(value) => self.secrets.write(&mcp_sign_in_ref(server_id), value),
            None => self.secrets.clear(&mcp_sign_in_ref(server_id)),
        }
    }

    /// Remove what belongs to a server's present address and authentication.
    fn take_mcp_credentials(
        &mut self,
        server_id: &str,
    ) -> Result<Vec<(SecretRef, String)>, String> {
        let mut taken = Vec::new();
        for ref_ in [mcp_http_auth_ref(server_id), mcp_sign_in_ref(server_id)] {
            if let Some(value) = self.secrets.read(&ref_)? {
                self.secrets.clear(&ref_)?;
                taken.push((ref_, value));
            }
        }
        Ok(taken)
    }

    fn restore_mcp_credentials(
        &mut self,
        error: String,
        taken: Vec<(SecretRef, String)>,
    ) -> String {
        for (ref_, value) in taken {
            if let Err(restore_error) = self.secrets.write(&ref_, value) {
                return format!("{error}; restoring MCP HTTP credential failed: {restore_error}");
            }
        }
        error
    }

    pub fn upsert_mcp_server(
        &mut self,
        server: McpServerConfigView,
    ) -> Result<McpServerConfigView, String> {
        validate_mcp_server_view(&server)?;
        let previous = self.document.clone();
        let previous_credentials = if self
            .document
            .mcp_servers
            .get(&server.id)
            .is_some_and(|existing| existing.transport != server.transport)
        {
            self.take_mcp_credentials(&server.id)?
        } else {
            Vec::new()
        };
        self.document.mcp_servers.insert(
            server.id.clone(),
            McpServerConfig {
                display_name: server.display_name.clone(),
                transport: server.transport.clone(),
            },
        );
        if let Err(error) = self.persist() {
            if error.is_indeterminate() {
                return Err(error.into_message());
            }
            self.document = previous;
            return Err(self.restore_mcp_credentials(error.into_message(), previous_credentials));
        }
        Ok(server)
    }

    pub fn delete_mcp_server(&mut self, server_id: &str) -> Result<(), String> {
        if !self.document.mcp_servers.contains_key(server_id) {
            return Err(format!("unknown MCP server: {server_id}"));
        }
        let previous = self.document.clone();
        let previous_credentials = self.take_mcp_credentials(server_id)?;
        self.document.mcp_servers.remove(server_id);
        if let Err(error) = self.persist() {
            if error.is_indeterminate() {
                return Err(error.into_message());
            }
            self.document = previous;
            return Err(self.restore_mcp_credentials(error.into_message(), previous_credentials));
        }
        Ok(())
    }

    pub fn list_mcp_export_profiles(&self) -> Vec<McpExportProfileView> {
        self.document
            .mcp_exports
            .iter()
            .map(|(id, profile)| McpExportProfileView {
                id: id.clone(),
                profile: profile.clone(),
            })
            .collect()
    }

    pub fn mcp_export_profile(&self, profile_id: &str) -> Option<McpExportProfile> {
        self.document.mcp_exports.get(profile_id).cloned()
    }

    pub fn upsert_mcp_export_profile(
        &mut self,
        view: McpExportProfileView,
    ) -> Result<McpExportProfileView, String> {
        validate_mcp_export_profile(&view.id, &view.profile)?;
        let previous = self.document.clone();
        self.document
            .mcp_exports
            .insert(view.id.clone(), view.profile.clone());
        self.persist_current(previous)?;
        Ok(view)
    }

    pub fn set_mcp_export_enabled(
        &mut self,
        profile_id: &str,
        enabled: bool,
    ) -> Result<(), String> {
        let previous = self.document.clone();
        let profile = self
            .document
            .mcp_exports
            .get_mut(profile_id)
            .ok_or_else(|| format!("unknown MCP export profile: {profile_id}"))?;
        profile.enabled = enabled;
        self.persist_current(previous)?;
        Ok(())
    }

    pub fn begin_mcp_export_transition(
        &mut self,
        profile_id: &str,
        enabled: bool,
    ) -> Result<(), String> {
        if !self.document.mcp_exports.contains_key(profile_id) {
            return Err(format!("unknown MCP export profile: {profile_id}"));
        }
        let previous = self.document.clone();
        self.document
            .mcp_export_transitions
            .insert(profile_id.to_string(), enabled);
        self.persist_current(previous)?;
        Ok(())
    }

    pub fn complete_mcp_export_transition(&mut self, profile_id: &str) -> Result<(), String> {
        let Some(enabled) = self
            .document
            .mcp_export_transitions
            .get(profile_id)
            .copied()
        else {
            return Ok(());
        };
        let previous = self.document.clone();
        let Some(profile) = self.document.mcp_exports.get_mut(profile_id) else {
            self.document = previous;
            return Err(format!("unknown MCP export profile: {profile_id}"));
        };
        profile.enabled = enabled;
        self.document.mcp_export_transitions.remove(profile_id);
        self.persist_current(previous)?;
        Ok(())
    }

    pub fn mcp_export_transition(&self, profile_id: &str) -> Option<bool> {
        self.document
            .mcp_export_transitions
            .get(profile_id)
            .copied()
    }

    pub fn delete_mcp_export_profile(&mut self, profile_id: &str) -> Result<(), String> {
        if !self.document.mcp_exports.contains_key(profile_id) {
            return Err(format!("unknown MCP export profile: {profile_id}"));
        }
        let previous = self.document.clone();
        self.document.mcp_exports.remove(profile_id);
        self.document.mcp_export_transitions.remove(profile_id);
        self.persist_current(previous)?;
        // Only now revoke the bearer token. Clearing it first meant a failed
        // `persist()` restored the profile with its credential already
        // destroyed: `has_mcp_export_token` would report false and every
        // remote client using that token would stop authenticating against a
        // profile the user still has.
        self.secrets
            .clear(&mcp_export_token_ref(profile_id))
            .map_err(|error| {
                format!(
                    "MCP export profile '{profile_id}' was removed, but revoking its bearer \
                     token failed: {error}"
                )
            })?;
        Ok(())
    }

    pub fn mcp_gateway_settings(&self) -> McpGatewaySettings {
        self.document.mcp_gateway.clone()
    }

    /// Mint (or replace) the bearer token remote clients must present for
    /// this profile. The value is returned exactly once — afterwards only
    /// the gateway reads it, never the frontend.
    pub fn rotate_mcp_export_token(&mut self, profile_id: &str) -> Result<String, String> {
        if !self.document.mcp_exports.contains_key(profile_id) {
            return Err(format!("unknown MCP export profile: {profile_id}"));
        }
        let token = format!("mcp_{}", uuid::Uuid::new_v4().simple());
        self.secrets
            .write(&mcp_export_token_ref(profile_id), token.clone())?;
        Ok(token)
    }

    pub fn has_mcp_export_token(&self, profile_id: &str) -> bool {
        self.secrets
            .check(&mcp_export_token_ref(profile_id))
            .unwrap_or(false)
    }

    pub fn revoke_mcp_export_token(&mut self, profile_id: &str) -> Result<(), String> {
        if !self.document.mcp_exports.contains_key(profile_id) {
            return Err(format!("unknown MCP export profile: {profile_id}"));
        }
        self.secrets.clear(&mcp_export_token_ref(profile_id))
    }

    /// Gateway-side token lookup. Backend-only: no Tauri command exposes it.
    pub fn mcp_export_token(&self, profile_id: &str) -> Option<String> {
        self.secrets
            .read(&mcp_export_token_ref(profile_id))
            .ok()
            .flatten()
    }
}

/// Token secrets live under a synthetic owner so they are cleared with the
/// profile and can never collide with a real app's secrets.
fn mcp_export_token_ref(profile_id: &str) -> SecretRef {
    SecretRef {
        owner: AppId::new("mcp-export"),
        name: SecretName::new(format!("token-{profile_id}")),
    }
}

pub(super) fn validate_mcp_export_profile(
    id: &str,
    profile: &McpExportProfile,
) -> Result<(), String> {
    if id.trim().is_empty() || id.contains(char::is_whitespace) {
        return Err("MCP export profile id must be non-empty and contain no whitespace".into());
    }
    if profile.display_name.trim().is_empty() {
        return Err(format!("MCP export profile '{id}' needs a display name"));
    }
    let mut seen = std::collections::BTreeSet::new();
    for capability in &profile.capabilities {
        if capability.provider.trim().is_empty() || capability.capability.trim().is_empty() {
            return Err(format!(
                "MCP export profile '{id}' lists a capability with an empty provider or name"
            ));
        }
        if !seen.insert((capability.provider.as_str(), capability.capability.as_str())) {
            return Err(format!(
                "MCP export profile '{id}' lists '{}/{}' twice",
                capability.provider, capability.capability
            ));
        }
    }
    if profile.rate_limit_per_minute == 0 {
        return Err(format!(
            "MCP export profile '{id}' needs a rate limit of at least 1 per minute"
        ));
    }
    Ok(())
}

pub(super) fn validate_mcp_gateway_settings(settings: &McpGatewaySettings) -> Result<(), String> {
    let address: std::net::SocketAddr = settings.bind_address.parse().map_err(|_| {
        format!(
            "invalid MCP gateway bind address: {}",
            settings.bind_address
        )
    })?;
    if !address.ip().is_loopback() {
        return Err(format!(
            "MCP gateway must bind a loopback address (got {}); expose it publicly through a \
             local tunnel, which is transport only — not authentication",
            settings.bind_address
        ));
    }
    if settings.oauth_enabled {
        return Err(
            "MCP gateway OAuth 2.1 protected-resource support is staged but not yet \
             implemented; keep oauth_enabled=false and use bearer-token auth"
                .into(),
        );
    }
    Ok(())
}

pub(super) fn validate_mcp_server_view(server: &McpServerConfigView) -> Result<(), String> {
    if server.id.trim().is_empty() || server.id.contains(char::is_whitespace) {
        return Err("MCP server id must be non-empty and contain no whitespace".into());
    }
    if server.display_name.trim().is_empty() {
        return Err(format!("MCP server '{}' needs a display name", server.id));
    }
    match &server.transport {
        McpTransportConfig::Stdio { command, .. } => {
            if command.trim().is_empty() {
                return Err(format!(
                    "MCP server '{}' has an empty stdio command",
                    server.id
                ));
            }
        }
        McpTransportConfig::StreamableHttp {
            url,
            authentication,
        } => {
            let headers = match authentication {
                McpHttpAuthentication::None => Vec::new(),
                McpHttpAuthentication::StaticHeader {
                    header_name,
                    value_prefix,
                } => vec![(header_name.clone(), format!("{value_prefix}credential"))],
                McpHttpAuthentication::OAuth { client_id } => {
                    if client_id.as_ref().is_some_and(|id| id.trim().is_empty()) {
                        return Err(format!("MCP server '{}' has an empty client ID", server.id));
                    }
                    vec![("Authorization".into(), "Bearer credential".into())]
                }
            };
            mcp_adapter::StreamableHttpTransport::validate_settings(url, &headers).map_err(
                |error| {
                    format!(
                        "MCP server '{}' has invalid HTTP settings: {error}",
                        server.id
                    )
                },
            )?;
        }
    }
    Ok(())
}

fn mcp_http_auth_ref(server_id: &str) -> SecretRef {
    SecretRef {
        owner: mcp_http_auth_owner(),
        name: SecretName::new(format!("{server_id}/http-auth")),
    }
}

fn mcp_sign_in_ref(server_id: &str) -> SecretRef {
    SecretRef {
        owner: mcp_http_auth_owner(),
        name: SecretName::new(format!("{server_id}/oauth")),
    }
}

pub(super) fn mcp_http_auth_owner() -> AppId {
    AppId::new("com.ma-zierl.host.mcp-client")
}
