//! Provider credential ownership, rotation and broker projection.
//!
//! The component sees only what each operation needs: resolved profiles or
//! connector secret references, and the host secret backend. Profile
//! resolution, persistence and policy stay with `HostConfigService`.
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, Weak};

use app_host_kernel::ids::{AppId, SecretName, SecretRef};
use app_host_kernel::kernel::Kernel;

use super::{
    active_llm_api_key_secret, llm_profile_api_key_secret, llm_profile_oauth_secret,
    ConnectorConfig, LlmProfileRuntime, SecretStorage,
};
use crate::llm_client::OAuthCredential;

/// Provider credentials are stored and brokered under this owner.
fn provider_owner() -> AppId {
    AppId::new("llm-provider")
}

fn stored_ref(local_name: &str) -> SecretRef {
    SecretRef {
        owner: provider_owner(),
        name: SecretName::new(local_name),
    }
}

/// The local secret name holding a profile's request credential.
fn credential_name(profile: &LlmProfileRuntime) -> Option<&str> {
    profile
        .api_key_secret_ref
        .as_deref()
        .or(profile.oauth_secret_ref.as_deref())
}

fn oauth_name(profile: &LlmProfileRuntime) -> Result<&str, String> {
    profile.oauth_secret_ref.as_deref().ok_or_else(|| {
        format!(
            "LLM profile '{}' has no OAuth secret reference",
            profile.connector_id
        )
    })
}

/// One coordinator per profile. Obtain it under the config lock, then release
/// that lock before waiting, so different profiles never queue behind one
/// another and an unused coordinator is dropped.
#[derive(Default)]
pub(super) struct OAuthRotationLocks(BTreeMap<String, Weak<Mutex<()>>>);

impl OAuthRotationLocks {
    pub(super) fn lock(&mut self, connector_id: &str) -> Arc<Mutex<()>> {
        self.0.retain(|_, entry| entry.strong_count() > 0);
        if let Some(lock) = self.0.get(connector_id).and_then(Weak::upgrade) {
            return lock;
        }
        let lock = Arc::new(Mutex::new(()));
        self.0
            .insert(connector_id.to_owned(), Arc::downgrade(&lock));
        lock
    }
}

/// Fail closed unless `current` (the profile as configured now) still equals
/// the `captured` profile and its stored credential is still `expected`.
pub(super) fn require_current(
    secrets: &dyn SecretStorage,
    current: &LlmProfileRuntime,
    captured: &LlmProfileRuntime,
    expected: Option<&str>,
) -> Result<(), String> {
    if current != captured {
        return Err("provider profile changed during operation".into());
    }
    if let Some(name) = credential_name(captured) {
        if secrets.read(&stored_ref(name))?.as_deref() != expected {
            return Err("provider credential changed during operation".into());
        }
    }
    Ok(())
}

/// Read a profile's OAuth credential. Backend-only: callers receive the
/// serialized credential only inside trusted Rust.
pub(super) fn read_oauth(
    secrets: &dyn SecretStorage,
    profile: &LlmProfileRuntime,
) -> Result<Option<String>, String> {
    secrets.read(&stored_ref(oauth_name(profile)?))
}

/// Store a validated, canonically serialized OAuth credential for a profile.
pub(super) fn write_oauth(
    secrets: &mut dyn SecretStorage,
    profile: &LlmProfileRuntime,
    credential: &str,
) -> Result<(), String> {
    let credential = OAuthCredential::parse_serialized(credential)?.serialize()?;
    secrets.write(&stored_ref(oauth_name(profile)?), credential)
}

/// An OAuth profile is selectable only once a valid credential is stored.
pub(super) fn require_oauth_login(
    secrets: &dyn SecretStorage,
    connector_id: &str,
    connector: &ConnectorConfig,
) -> Result<(), String> {
    if !connector.kind.defaults().oauth_credential_required {
        return Ok(());
    }
    let local_name = connector
        .secret_refs
        .get("oauth")
        .ok_or_else(|| format!("{connector_id} OAuth secret reference is required"))?;
    let credential = secrets.read(&stored_ref(local_name))?.ok_or_else(|| {
        format!("OAuth LLM profile '{connector_id}' cannot be selected until login completes")
    })?;
    OAuthCredential::parse_serialized(&credential)
        .map(|_| ())
        .map_err(|error| {
            format!("OAuth LLM profile '{connector_id}' has an invalid credential: {error}")
        })
}

/// Publish every configured profile's credentials to the kernel broker under
/// its canonical per-profile names (`llm_profile:<id>:api_key` and
/// `llm_profile:<id>:oauth`). A missing or unreadable credential clears the
/// broker copy, so an old key is never retained.
pub(super) fn project_profiles(
    secrets: &dyn SecretStorage,
    kernel: &mut Kernel,
    connectors: &BTreeMap<String, ConnectorConfig>,
) {
    for (connector_id, connector) in connectors {
        let pairs = [
            (
                connector.secret_refs.get("api_key"),
                llm_profile_api_key_secret(connector_id),
            ),
            (
                connector.secret_refs.get("oauth"),
                llm_profile_oauth_secret(connector_id),
            ),
        ];
        for (local_name, broker_name) in pairs {
            let broker_ref = SecretRef {
                owner: provider_owner(),
                name: broker_name,
            };
            match local_name.map(|name| secrets.read(&stored_ref(name))) {
                Some(Ok(Some(value))) => kernel.put_secret(broker_ref, value),
                _ => kernel.clear_secret(&broker_ref),
            }
        }
    }
}

/// Clear per-profile broker credentials for a removed connector profile.
pub(super) fn clear_profile(kernel: &mut Kernel, connector_id: &str) {
    for name in [
        llm_profile_api_key_secret(connector_id),
        llm_profile_oauth_secret(connector_id),
    ] {
        kernel.clear_secret(&SecretRef {
            owner: provider_owner(),
            name,
        });
    }
}

fn active_alias() -> SecretRef {
    SecretRef {
        owner: provider_owner(),
        name: active_llm_api_key_secret(),
    }
}

/// Keep the broker's active-profile alias current. No active profile, a
/// keyless profile (e.g. a local model) or an unreadable credential clears it.
pub(super) fn refresh_active_alias(
    secrets: &dyn SecretStorage,
    kernel: &mut Kernel,
    active: Option<&LlmProfileRuntime>,
) {
    match active
        .and_then(credential_name)
        .map(|name| secrets.read(&stored_ref(name)))
    {
        Some(Ok(Some(value))) => kernel.put_secret(active_alias(), value),
        _ => kernel.clear_secret(&active_alias()),
    }
}

/// Like [`refresh_active_alias`], but a credential-bearing active profile
/// whose credential is missing is an error rather than a cleared alias, and a
/// keyless active profile leaves the alias untouched.
pub(super) fn sync_active_alias(
    secrets: &dyn SecretStorage,
    kernel: &mut Kernel,
    active: Option<&LlmProfileRuntime>,
) -> Result<(), String> {
    let Some(profile) = active else {
        kernel.clear_secret(&active_alias());
        return Ok(());
    };
    let Some(local_name) = credential_name(profile) else {
        return Ok(());
    };
    let value = secrets.read(&stored_ref(local_name))?.ok_or_else(|| {
        format!(
            "active LLM profile '{}' requires stored secret '{local_name}'",
            profile.connector_id
        )
    })?;
    kernel.put_secret(active_alias(), value);
    Ok(())
}

#[cfg(test)]
mod tests;
