//! Provider credential ownership, rotation and broker projection.
use super::{
    active_llm_api_key_secret, llm_profile_api_key_secret, llm_profile_oauth_secret, AppId, Arc,
    HostConfigService, Kernel, LlmProfileRuntime, SecretName, SecretRef,
};

impl HostConfigService {
    /// Obtain the coordinator under the config lock, then release that lock
    /// before waiting. Different profiles never queue behind one another.
    pub(crate) fn oauth_lock(&mut self, id: &str) -> Arc<std::sync::Mutex<()>> {
        self.oauth_locks.retain(|_, entry| entry.strong_count() > 0);
        if let Some(lock) = self.oauth_locks.get(id).and_then(|entry| entry.upgrade()) {
            return lock;
        }
        let lock = Arc::new(std::sync::Mutex::new(()));
        self.oauth_locks
            .insert(id.to_owned(), Arc::downgrade(&lock));
        lock
    }

    pub(crate) fn require_current_credential(
        &self,
        profile: &LlmProfileRuntime,
        expected: Option<&str>,
    ) -> Result<(), String> {
        if self.llm_profile(&profile.connector_id)? != *profile {
            return Err("provider profile changed during operation".into());
        }
        let name = profile
            .api_key_secret_ref
            .as_ref()
            .or(profile.oauth_secret_ref.as_ref());
        if let Some(name) = name {
            let actual = self.secrets.read(&SecretRef {
                owner: AppId::new("llm-provider"),
                name: SecretName::new(name),
            })?;
            if actual.as_deref() != expected {
                return Err("provider credential changed during operation".into());
            }
        }
        Ok(())
    }

    /// Read an OAuth credential for a configured LLM profile. Backend-only:
    /// callers receive the serialized credential only inside trusted Rust.
    pub fn read_llm_profile_oauth_credential(
        &self,
        connector_id: &str,
    ) -> Result<Option<String>, String> {
        let profile = self.llm_profile(connector_id)?;
        let local_name = profile
            .oauth_secret_ref
            .ok_or_else(|| format!("LLM profile '{connector_id}' has no OAuth secret reference"))?;
        self.secrets.read(&SecretRef {
            owner: AppId::new("llm-provider"),
            name: SecretName::new(local_name),
        })
    }

    /// Persist a profile OAuth credential without exposing it to a frontend.
    /// Kernel alias synchronization is deliberately separate for handler-side
    /// rotations, which execute without access to the kernel mutex.
    pub fn write_llm_profile_oauth_credential_persisted(
        &mut self,
        connector_id: &str,
        credential: String,
    ) -> Result<(), String> {
        let credential =
            crate::llm_client::OAuthCredential::parse_serialized(&credential)?.serialize()?;
        let profile = self.llm_profile(connector_id)?;
        let local_name = profile
            .oauth_secret_ref
            .ok_or_else(|| format!("LLM profile '{connector_id}' has no OAuth secret reference"))?;
        self.secrets.write(
            &SecretRef {
                owner: AppId::new("llm-provider"),
                name: SecretName::new(local_name),
            },
            credential,
        )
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
        let Some(profile) = self.current_llm_profile()? else {
            kernel.clear_secret(&SecretRef {
                owner: AppId::new("llm-provider"),
                name: active_llm_api_key_secret(),
            });
            return Ok(());
        };
        let Some(local_name) = profile.api_key_secret_ref.or(profile.oauth_secret_ref) else {
            return Ok(());
        };
        let owner = AppId::new("llm-provider");
        let ref_ = SecretRef {
            owner: owner.clone(),
            name: SecretName::new(&local_name),
        };
        let Some(secret_value) = self.secrets.read(&ref_)? else {
            return Err(format!(
                "active LLM profile '{}' requires stored secret '{}'",
                profile.connector_id, local_name
            ));
        };
        let active_ref = SecretRef {
            owner: AppId::new("llm-provider"),
            name: active_llm_api_key_secret(),
        };
        kernel.put_secret(active_ref, secret_value);
        Ok(())
    }

    /// Sync every configured LLM profile's credentials into the kernel broker
    /// under its canonical per-profile secret name (`llm_profile:<id>:api_key`
    /// and `llm_profile:<id>:oauth`). Failed reads must not retain an old key.
    pub fn refresh_llm_profile_secrets(&self, kernel: &mut Kernel) {
        let owner = AppId::new("llm-provider");
        for (connector_id, connector) in &self.document.connectors {
            let pairs = [
                (
                    connector.secret_refs.get("api_key").map(String::as_str),
                    llm_profile_api_key_secret(connector_id),
                ),
                (
                    connector.secret_refs.get("oauth").map(String::as_str),
                    llm_profile_oauth_secret(connector_id),
                ),
            ];
            for (local_ref, broker_name) in pairs {
                let broker_ref = SecretRef {
                    owner: owner.clone(),
                    name: broker_name,
                };
                let Some(local_name) = local_ref else {
                    kernel.clear_secret(&broker_ref);
                    continue;
                };
                let stored_ref = SecretRef {
                    owner: owner.clone(),
                    name: SecretName::new(local_name),
                };
                match self.secrets.read(&stored_ref) {
                    Ok(Some(secret_value)) => kernel.put_secret(broker_ref, secret_value),
                    Ok(None) | Err(_) => kernel.clear_secret(&broker_ref),
                }
            }
        }
    }

    /// Clear per-profile broker credentials for a removed LLM connector profile.
    pub fn clear_llm_profile_secrets(kernel: &mut Kernel, connector_id: &str) {
        let owner = AppId::new("llm-provider");
        kernel.clear_secret(&SecretRef {
            owner: owner.clone(),
            name: llm_profile_api_key_secret(connector_id),
        });
        kernel.clear_secret(&SecretRef {
            owner,
            name: llm_profile_oauth_secret(connector_id),
        });
    }

    /// Keep the broker's per-profile LLM credentials and active LLM alias
    /// current. A profile may validly have no API key until the user enters
    /// one; handlers requiring it fail when invoked, while callers that
    /// require it up front use `sync_active_llm_secret`.
    pub fn refresh_active_llm_secret(&self, kernel: &mut Kernel) {
        self.refresh_llm_profile_secrets(kernel);
        let active_ref = SecretRef {
            owner: AppId::new("llm-provider"),
            name: active_llm_api_key_secret(),
        };
        let local_name = match self.current_llm_profile() {
            Ok(Some(profile)) => profile.api_key_secret_ref.or(profile.oauth_secret_ref),
            Ok(None) => {
                kernel.clear_secret(&active_ref);
                return;
            }
            // No usable active profile: the alias must not linger.
            Err(_) => {
                kernel.clear_secret(&active_ref);
                return;
            }
        };
        let Some(local_name) = local_name else {
            // The active profile intentionally has no key (e.g. a local model).
            kernel.clear_secret(&active_ref);
            return;
        };
        let ref_ = SecretRef {
            owner: AppId::new("llm-provider"),
            name: SecretName::new(&local_name),
        };
        match self.secrets.read(&ref_) {
            // Key present: publish it under the active alias.
            Ok(Some(secret_value)) => kernel.put_secret(active_ref, secret_value),
            Ok(None) | Err(_) => kernel.clear_secret(&active_ref),
        }
    }
}
