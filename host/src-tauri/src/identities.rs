use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use app_host_kernel::ids::AppId;
use app_host_kernel::kernel::Kernel;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::atomic_json::{
    load_json_document, persist_json_document, standard_writer, AtomicFileWriter,
};
use crate::config::HostConfigService;
use crate::kernel_access::{install_kernel_app_phased, with_kernel_blocking};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct IdentitySpec {
    pub display_name: String,
    pub agent_app_id: String,
    pub profile_id: String,
    pub instructions: String,
    pub skills: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    pub id: String,
    #[serde(flatten)]
    pub spec: IdentitySpec,
    pub zone: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u32,
    identities: Vec<Identity>,
}

pub(crate) struct Store {
    path: PathBuf,
    document: Document,
    writer: Arc<dyn AtomicFileWriter>,
}

impl Store {
    pub(crate) fn open(path: PathBuf) -> Result<Self, String> {
        let document = load_json_document(&path, "identity storage")?.unwrap_or(Document {
            version: 1,
            identities: Vec::new(),
        });
        if document.version != 1 {
            return Err(format!(
                "unsupported identity storage version: {}",
                document.version
            ));
        }
        let mut ids = std::collections::BTreeSet::new();
        for identity in &document.identities {
            if !valid_id(&identity.id)
                || !ids.insert(&identity.id)
                || !matches!(identity.zone.as_str(), "local" | "cloud")
                || identity.spec.display_name.trim().is_empty()
                || identity.spec.profile_id.trim().is_empty()
                || identity.spec.agent_app_id.trim().is_empty()
            {
                return Err("invalid persisted identity".into());
            }
        }
        Ok(Self {
            path,
            document,
            writer: standard_writer(),
        })
    }

    fn persist(&self, document: &Document) -> Result<(), String> {
        persist_json_document(
            &self.path,
            document,
            "identity storage",
            self.writer.as_ref(),
        )
        .map_err(|error| error.into_message())
    }

    pub(crate) fn list(&self) -> Vec<Identity> {
        self.document.identities.clone()
    }

    pub(crate) fn get(&self, id: &str) -> Option<Identity> {
        self.document
            .identities
            .iter()
            .find(|identity| identity.id == id)
            .cloned()
    }

    pub(crate) fn insert(&mut self, identity: Identity) -> Result<(), String> {
        let mut next = self.document.clone();
        next.identities.push(identity);
        self.persist(&next)?;
        self.document = next;
        Ok(())
    }

    pub(crate) fn remove(&mut self, id: &str) -> Result<Identity, String> {
        let mut next = self.document.clone();
        let index = next
            .identities
            .iter()
            .position(|identity| identity.id == id)
            .ok_or_else(|| format!("unknown identity: {id}"))?;
        let identity = next.identities.remove(index);
        self.persist(&next)?;
        self.document = next;
        Ok(identity)
    }
}

/// What creating, rebinding and running named identities may touch. An
/// identity's kernel handlers hold it weakly, so it never keeps the kernel alive.
pub(crate) struct IdentityHost {
    pub(crate) kernel: Arc<Mutex<Kernel>>,
    pub(crate) config: Arc<Mutex<HostConfigService>>,
    pub(crate) store: Arc<Mutex<Store>>,
    pub(crate) managed_app_transition: Arc<tokio::sync::Mutex<()>>,
}

pub(crate) fn valid_id(id: &str) -> bool {
    id.strip_prefix("identity.")
        .is_some_and(|suffix| Uuid::parse_str(suffix).is_ok())
}

pub(crate) fn identity_app_id(id: &str) -> AppId {
    crate::identity::identity_app_id(id.strip_prefix("identity.").unwrap_or(id))
}

pub(crate) async fn create(
    host: Arc<IdentityHost>,
    spec: IdentitySpec,
) -> Result<Identity, String> {
    let _guard = host.managed_app_transition.lock().await;
    let display_name = spec.display_name.trim();
    if display_name.is_empty()
        || spec.agent_app_id.trim().is_empty()
        || spec.profile_id.trim().is_empty()
    {
        return Err("identity display name, agent app id, and profile id are required".into());
    }
    let zone = {
        let config = host
            .config
            .lock()
            .map_err(|_| "config lock poisoned".to_string())?;
        config
            .selectable_chat_llm_profile(&spec.profile_id)
            .map(|profile| profile.egress_zone.as_str().to_string())
            .map_err(|error| format!("identity model profile is unavailable: {error}"))?
    };
    let identity = Identity {
        id: format!("identity.{}", Uuid::new_v4()),
        spec: IdentitySpec {
            display_name: display_name.into(),
            ..spec
        },
        zone,
    };
    let agent_app_id = AppId::new(identity.spec.agent_app_id.clone());
    with_kernel_blocking(host.kernel.clone(), move |kernel| {
        kernel
            .installed_app(&agent_app_id)
            .map(|app| {
                app.manifest
                    .capabilities
                    .iter()
                    .any(crate::agent_worker::chat_agent_engine_contract_matches)
            })
            .map_err(|error| format!("identity agent app is unavailable: {error}"))?
            .then_some(())
            .ok_or_else(|| "identity requires a compatible agent.run engine".to_string())
    })
    .await?;
    let (manifest, handlers) = crate::identity::install_parts(&host, &identity);
    install_kernel_app_phased(
        host.kernel.clone(),
        manifest,
        handlers,
        app_host_kernel::primitives::grant::GrantOrigin::UserAdded,
    )
    .await?;
    let persisted = host
        .store
        .lock()
        .map_err(|_| "identity store lock poisoned".to_string())
        .and_then(|mut store| store.insert(identity.clone()));
    if let Err(error) = persisted {
        let principal = identity_app_id(&identity.id);
        with_kernel_blocking(host.kernel.clone(), move |kernel| {
            kernel.uninstall(&principal).map_err(|e| e.to_string())
        })
        .await
        .map_err(|cleanup| format!("{error}; failed to revoke incomplete identity: {cleanup}"))?;
        return Err(error);
    }
    Ok(identity)
}

/// Reinstall persisted identities after the kernel has been opened. Installation
/// remains phased so every identity's declared grants go through trusted chrome.
pub(crate) async fn rebind(host: Arc<IdentityHost>) -> Result<(), String> {
    let identities = host
        .store
        .lock()
        .map_err(|_| "identity store lock poisoned".to_string())?
        .list();
    for identity in identities {
        let engine = AppId::new(identity.spec.agent_app_id.clone());
        let principal = identity_app_id(&identity.id);
        let available = with_kernel_blocking(host.kernel.clone(), move |kernel| {
            Ok(kernel.installed_app(&principal).is_ok() && kernel.installed_app(&engine).is_ok())
        })
        .await?;
        if !available {
            continue;
        }
        let (manifest, handlers) = crate::identity::install_parts(&host, &identity);
        install_kernel_app_phased(
            host.kernel.clone(),
            manifest,
            handlers,
            app_host_kernel::primitives::grant::GrantOrigin::UserAdded,
        )
        .await?;
    }
    Ok(())
}

pub(crate) async fn delete(host: Arc<IdentityHost>, id: String) -> Result<(), String> {
    if !id.starts_with("identity.") {
        return Err("invalid identity id".into());
    }
    let identity = host
        .store
        .lock()
        .map_err(|_| "identity store lock poisoned".to_string())?
        .remove(&id)?;
    let app_id = identity_app_id(&id);
    if let Err(error) = with_kernel_blocking(host.kernel.clone(), move |kernel| {
        kernel.uninstall(&app_id).map_err(|error| error.to_string())
    })
    .await
    {
        host.store
            .lock()
            .map_err(|_| "identity store lock poisoned".to_string())?
            .insert(identity)
            .map_err(|restore| format!("{error}; failed to restore identity record: {restore}"))?;
        return Err(error);
    }
    Ok(())
}

pub(crate) fn list(store: &Mutex<Store>) -> Result<Vec<Identity>, String> {
    store
        .lock()
        .map_err(|_| "identity store lock poisoned".to_string())
        .map(|store| store.list())
}

pub(crate) fn get(store: &Mutex<Store>, id: &str) -> Result<Identity, String> {
    store
        .lock()
        .map_err(|_| "identity store lock poisoned".to_string())?
        .get(id)
        .ok_or_else(|| format!("unknown identity: {id}"))
}

#[cfg(test)]
mod tests;
