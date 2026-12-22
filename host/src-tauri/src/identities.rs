use std::path::PathBuf;
use std::sync::Arc;

use app_host_kernel::ids::{AppId, CapabilityName};
use app_host_kernel::manifest::GrantRequest;
use app_host_kernel::primitives::capability::CapabilityRef;
use app_host_kernel::primitives::grant::{DataScope, GrantCondition, GrantScope};
use app_host_kernel::Kernel;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::atomic_json::{
    load_json_document, persist_json_document, standard_writer, AtomicFileWriter,
};
use crate::config::LlmEgressZone;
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

/// Where a principal's model requests can go. Read from live grants with the
/// same rule that gates local-only artifacts, never from a stored label.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum ModelAccess {
    LocalOnly,
    CloudEnabled,
    None,
}

#[derive(Debug, Serialize)]
pub struct IdentityView {
    #[serde(flatten)]
    pub identity: Identity,
    pub model_access: ModelAccess,
}

/// The principal the next message in a Chat thread runs as.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct ThreadIdentityView {
    pub identity_id: Option<String>,
    /// `None` when the bound identity was deleted.
    pub display_name: Option<String>,
    pub model_access: ModelAccess,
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

pub(crate) fn valid_id(id: &str) -> bool {
    id.strip_prefix("identity.")
        .is_some_and(|suffix| Uuid::parse_str(suffix).is_ok())
}

pub(crate) fn identity_app_id(id: &str) -> AppId {
    crate::identity::identity_app_id(id.strip_prefix("identity.").unwrap_or(id))
}

pub(crate) async fn create(host: Arc<Host>, spec: IdentitySpec) -> Result<Identity, String> {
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
    with_kernel_blocking(host.clone(), move |kernel| {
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
        host.clone(),
        manifest,
        handlers,
        app_host_kernel::primitives::grant::GrantOrigin::UserAdded,
    )
    .await?;
    let persisted = host
        .identities
        .lock()
        .map_err(|_| "identity store lock poisoned".to_string())
        .and_then(|mut store| store.insert(identity.clone()));
    if let Err(error) = persisted {
        let principal = identity_app_id(&identity.id);
        with_kernel_blocking(host.clone(), move |kernel| {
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
pub(crate) async fn rebind(host: Arc<Host>) -> Result<(), String> {
    let identities = host
        .identities
        .lock()
        .map_err(|_| "identity store lock poisoned".to_string())?
        .list();
    for identity in identities {
        let engine = AppId::new(identity.spec.agent_app_id.clone());
        let principal = identity_app_id(&identity.id);
        let available = with_kernel_blocking(host.clone(), move |kernel| {
            Ok(kernel.installed_app(&principal).is_ok() && kernel.installed_app(&engine).is_ok())
        })
        .await?;
        if !available {
            continue;
        }
        let (manifest, handlers) = crate::identity::install_parts(&host, &identity);
        install_kernel_app_phased(
            host.clone(),
            manifest,
            handlers,
            app_host_kernel::primitives::grant::GrantOrigin::UserAdded,
        )
        .await?;
    }
    Ok(())
}

pub(crate) async fn delete(host: Arc<Host>, id: String) -> Result<(), String> {
    if !id.starts_with("identity.") {
        return Err("invalid identity id".into());
    }
    let identity = host
        .identities
        .lock()
        .map_err(|_| "identity store lock poisoned".to_string())?
        .remove(&id)?;
    let app_id = identity_app_id(&id);
    if let Err(error) = with_kernel_blocking(host.clone(), move |kernel| {
        kernel.uninstall(&app_id).map_err(|error| error.to_string())
    })
    .await
    {
        host.identities
            .lock()
            .map_err(|_| "identity store lock poisoned".to_string())?
            .insert(identity)
            .map_err(|restore| format!("{error}; failed to restore identity record: {restore}"))?;
        return Err(error);
    }
    Ok(())
}

pub(crate) fn model_access(kernel: &Kernel, holder: &AppId) -> ModelAccess {
    if kernel.has_external_access(holder) {
        return ModelAccess::CloudEnabled;
    }
    let generate = CapabilityRef {
        provider: crate::llm_provider::llm_provider_app_id(),
        capability: CapabilityName::new("llm.generate"),
    };
    let granted = kernel
        .grants_for(holder)
        .iter()
        .any(|grant| grant.scope.covers(&generate) && grant.data_scope != DataScope::None);
    if granted {
        ModelAccess::LocalOnly
    } else {
        ModelAccess::None
    }
}

pub(crate) async fn list_views(host: &Arc<Host>) -> Result<Vec<IdentityView>, String> {
    let identities = list(host)?;
    with_kernel_blocking(host.clone(), move |kernel| {
        Ok(identities
            .into_iter()
            .map(|identity| IdentityView {
                model_access: model_access(kernel, &identity_app_id(&identity.id)),
                identity,
            })
            .collect())
    })
    .await
}

pub(crate) async fn thread_view(
    host: &Arc<Host>,
    thread_id: &str,
) -> Result<ThreadIdentityView, String> {
    let thread = host
        .chat_store
        .lock()
        .map_err(|_| "chat store lock poisoned".to_string())?
        .get_thread(thread_id)?;
    if let Some(id) = thread.identity_id {
        let display_name = host
            .identities
            .lock()
            .map_err(|_| "identity store lock poisoned".to_string())?
            .get(&id)
            .map(|identity| identity.spec.display_name);
        let holder = identity_app_id(&id);
        let model_access = with_kernel_blocking(host.clone(), move |kernel| {
            Ok(model_access(kernel, &holder))
        })
        .await?;
        return Ok(ThreadIdentityView {
            identity_id: Some(id),
            display_name,
            model_access,
        });
    }
    // Chat asks for a missing profile permission while sending, so its zone
    // also covers the model this thread would use next.
    let (profile, _, _) = crate::thread_model_selection(host, thread.model_profile_receipt).await?;
    let next = profile.map(|profile| profile.egress_zone);
    let (display_name, granted) = with_kernel_blocking(host.clone(), |kernel| {
        let chat = crate::chat_app::chat_app_id();
        let name = kernel
            .installed_app(&chat)
            .map(|app| app.manifest.display_name.clone())
            .unwrap_or_else(|_| "Chat".into());
        Ok((name, model_access(kernel, &chat)))
    })
    .await?;
    Ok(ThreadIdentityView {
        identity_id: None,
        display_name: Some(display_name),
        model_access: match (granted, next) {
            (ModelAccess::CloudEnabled, _) | (_, Some(LlmEgressZone::Cloud)) => {
                ModelAccess::CloudEnabled
            }
            (_, Some(LlmEgressZone::Local)) => ModelAccess::LocalOnly,
            // Without a usable profile a leftover grant reaches no model.
            (_, None) => ModelAccess::None,
        },
    })
}

/// Named identities may only hold their pinned model profile, and may only be
/// asked for a summary with approval on each use.
pub(crate) fn validate_grant(
    host: &Arc<Host>,
    holder: &AppId,
    request: &GrantRequest,
) -> Result<(), String> {
    if valid_id(holder.as_str())
        && request.scope.provider() == &crate::llm_provider::llm_provider_app_id()
    {
        let identity = get(host, holder.as_str())?;
        let pinned = DataScope::Resources {
            resource_ids: vec![crate::llm_provider::llm_profile_resource_id(
                &identity.spec.profile_id,
            )],
        };
        if request.data_scope != pinned {
            return Err("Named identities can only use their pinned model profile".into());
        }
    }
    if valid_id(request.scope.provider().as_str())
        && (!matches!(request.scope, GrantScope::ExactCapability { .. })
            || request.condition != GrantCondition::RequiresApproval)
    {
        return Err(
            "Identity handoffs require an exact capability and approval on each use".into(),
        );
    }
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
mod tests;
