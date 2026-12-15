use std::path::PathBuf;
use std::sync::Arc;

use app_host_kernel::ids::AppId;
use app_host_kernel::manifest::{seal, AppManifest};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::atomic_json::{
    load_json_document, persist_json_document, standard_writer, AtomicFileWriter,
};
use crate::{install_kernel_app_phased, with_kernel_blocking, Host};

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

pub(crate) fn identity_app_id(id: &str) -> AppId {
    AppId::new(id)
}

fn manifest(identity: &Identity) -> app_host_kernel::manifest::SealedManifest {
    seal(AppManifest {
        app_id: identity_app_id(&identity.id),
        version: "0.1.0".into(),
        display_name: identity.spec.display_name.clone(),
        description: "A named, isolated agent identity.".into(),
        capabilities: vec![],
        surfaces: vec![],
        agents: vec![],
        skills: vec![],
        assistant_profiles: vec![],
        automations: vec![],
        connectors: vec![],
        config_declarations: vec![],
        artifact_types: vec![],
        extension_points: vec![],
        extension_contributions: vec![],
        grant_requests: vec![],
        event_subscriptions: vec![],
    })
}

pub(crate) async fn create(host: Arc<Host>, spec: IdentitySpec) -> Result<Identity, String> {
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
            .unwrap_or_else(|_| "local".into())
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
    with_kernel_blocking(host.clone(), move |kernel| {
        kernel
            .installed_app(&agent_app_id)
            .map(|_| ())
            .map_err(|error| format!("identity agent app is unavailable: {error}"))
    })
    .await?;
    install_kernel_app_phased(
        host.clone(),
        manifest(&identity),
        std::collections::BTreeMap::new(),
        app_host_kernel::primitives::grant::GrantOrigin::UserAdded,
    )
    .await?;
    host.identities
        .lock()
        .map_err(|_| "identity store lock poisoned".to_string())?
        .insert(identity.clone())?;
    Ok(identity)
}

pub(crate) async fn delete(host: Arc<Host>, id: String) -> Result<(), String> {
    if !id.starts_with("identity.") {
        return Err("invalid identity id".into());
    }
    with_kernel_blocking(host.clone(), {
        let app_id = identity_app_id(&id);
        move |kernel| kernel.uninstall(&app_id).map_err(|error| error.to_string())
    })
    .await?;
    host.identities
        .lock()
        .map_err(|_| "identity store lock poisoned".to_string())?
        .remove(&id)?;
    Ok(())
}

pub(crate) fn list(host: &Arc<Host>) -> Result<Vec<Identity>, String> {
    host.identities
        .lock()
        .map_err(|_| "identity store lock poisoned".to_string())
        .map(|store| store.list())
}

pub(crate) fn get(host: &Arc<Host>, id: &str) -> Result<Identity, String> {
    host.identities
        .lock()
        .map_err(|_| "identity store lock poisoned".to_string())?
        .get(id)
        .ok_or_else(|| format!("unknown identity: {id}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_store_round_trips_public_shape() {
        let path = std::env::temp_dir().join(format!("kestral-identities-{}.json", Uuid::new_v4()));
        let mut store = Store::open(path.clone()).unwrap();
        let identity = Identity {
            id: "identity.test".into(),
            spec: IdentitySpec {
                display_name: "Finance Local".into(),
                agent_app_id: "com.example.agent".into(),
                profile_id: "ollama/local".into(),
                instructions: "Be concise".into(),
                skills: vec!["ledger".into()],
            },
            zone: "local".into(),
        };
        store.insert(identity.clone()).unwrap();
        assert_eq!(store.list(), vec![identity.clone()]);
        let wire = serde_json::to_value(store.list().pop().unwrap()).unwrap();
        assert_eq!(wire["id"], "identity.test");
        assert_eq!(wire["display_name"], "Finance Local");
        assert_eq!(wire["zone"], "local");
        assert_eq!(store.remove("identity.test").unwrap(), identity);
        let _ = std::fs::remove_file(path);
    }
}
