use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use app_host_kernel::ids::{AppId, CapabilityName};
use app_host_kernel::kernel::Kernel;
use app_host_kernel::manifest::GrantRequest;
use app_host_kernel::primitives::capability::CapabilityRef;
use app_host_kernel::primitives::grant::{DataScope, GrantCondition, GrantScope};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::agent_worker::KernelInvokerClient;
use crate::atomic_json::{
    load_json_document, persist_json_document, standard_writer, AtomicFileWriter,
};
use crate::chat_runtime::ChatHost;
use crate::config::{HostConfigService, LlmEgressZone};
use crate::grants;
use crate::kernel_access::{install_kernel_app_phased, with_kernel_blocking};
use crate::routines::RoutineHost;
use crate::startup_grants::PermissionMemory;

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

/// Names are what people pick identities by, in lists and trusted dialogs.
const MAX_NAME_CHARS: usize = 40;

/// Check a new or changed name against the other identities. Stored names that
/// predate these limits stay as they are until they are edited.
pub(crate) fn validate_name(name: &str, others: &[Identity]) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Enter a name for the identity".into());
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(format!(
            "An identity name can have at most {MAX_NAME_CHARS} characters"
        ));
    }
    let folded = name.to_lowercase();
    if others
        .iter()
        .any(|other| other.spec.display_name.trim().to_lowercase() == folded)
    {
        return Err(format!("Another identity is already called {name}"));
    }
    Ok(name.into())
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

    pub(crate) fn replace(&mut self, identity: Identity) -> Result<(), String> {
        let mut next = self.document.clone();
        let stored = next
            .identities
            .iter_mut()
            .find(|stored| stored.id == identity.id)
            .ok_or_else(|| format!("unknown identity: {}", identity.id))?;
        *stored = identity;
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
    pub(crate) kernel_invoker: KernelInvokerClient,
    pub(crate) config: Arc<Mutex<HostConfigService>>,
    pub(crate) store: Arc<Mutex<Store>>,
    pub(crate) permission_memory: Arc<PermissionMemory>,
    pub(crate) managed_app_transition: Arc<tokio::sync::Mutex<()>>,
}

pub(crate) fn valid_id(id: &str) -> bool {
    id.strip_prefix("identity.")
        .is_some_and(|suffix| Uuid::parse_str(suffix).is_ok())
}

pub(crate) fn identity_app_id(id: &str) -> AppId {
    crate::identity::identity_app_id(id.strip_prefix("identity.").unwrap_or(id))
}

/// The zone of a selectable model profile.
fn profile_zone(host: &IdentityHost, profile_id: &str) -> Result<String, String> {
    host.config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?
        .selectable_chat_llm_profile(profile_id)
        .map(|profile| profile.egress_zone.as_str().to_string())
        .map_err(|error| format!("identity model profile is unavailable: {error}"))
}

async fn require_engine(host: &Arc<IdentityHost>, agent_app_id: &str) -> Result<(), String> {
    let agent_app_id = AppId::new(agent_app_id);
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
    .await
}

/// Install the identity's principal. Every grant goes through trusted chrome.
async fn install(host: &Arc<IdentityHost>, identity: &Identity) -> Result<(), String> {
    let (manifest, handlers) = crate::identity::install_parts(host, identity);
    install_kernel_app_phased(
        host.kernel.clone(),
        host.permission_memory.clone(),
        manifest,
        handlers,
        app_host_kernel::primitives::grant::GrantOrigin::UserAdded,
    )
    .await
}

pub(crate) async fn create(
    host: Arc<IdentityHost>,
    spec: IdentitySpec,
) -> Result<Identity, String> {
    let _guard = host.managed_app_transition.lock().await;
    let display_name = validate_name(&spec.display_name, &list(&host.store)?)?;
    if spec.agent_app_id.trim().is_empty() || spec.profile_id.trim().is_empty() {
        return Err("identity display name, agent app id, and profile id are required".into());
    }
    let identity = Identity {
        id: format!("identity.{}", Uuid::new_v4()),
        zone: profile_zone(&host, &spec.profile_id)?,
        spec: IdentitySpec {
            display_name,
            ..spec
        },
    };
    require_engine(&host, &identity.spec.agent_app_id).await?;
    install(&host, &identity).await?;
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

/// Change an identity. Name, instructions and skills keep its permissions. A
/// different engine or model is a different authority: every permission of the
/// identity is revoked and the new ones are asked for again.
pub(crate) async fn update(
    host: Arc<IdentityHost>,
    id: String,
    spec: IdentitySpec,
) -> Result<Identity, String> {
    let _guard = host.managed_app_transition.lock().await;
    let current = get(&host.store, &id)?;
    let others = list(&host.store)?
        .into_iter()
        .filter(|other| other.id != id)
        .collect::<Vec<_>>();
    // An unchanged name stays valid, also one saved before the limits.
    let display_name = if spec.display_name.trim() == current.spec.display_name {
        current.spec.display_name.clone()
    } else {
        validate_name(&spec.display_name, &others)?
    };
    let spec = IdentitySpec {
        display_name,
        ..spec
    };
    let new_authority = spec.agent_app_id != current.spec.agent_app_id
        || spec.profile_id != current.spec.profile_id;
    let zone = if new_authority {
        require_engine(&host, &spec.agent_app_id).await?;
        let zone = profile_zone(&host, &spec.profile_id)?;
        // Its earlier chats were written for a local model.
        if current.zone == "local" && zone != "local" {
            return Err(
                "A local identity cannot move to a cloud model, because its chats would be sent \
                 there. Create a new identity instead."
                    .into(),
            );
        }
        zone
    } else {
        current.zone.clone()
    };
    let next = Identity {
        id: id.clone(),
        spec,
        zone,
    };
    host.store
        .lock()
        .map_err(|_| "identity store lock poisoned".to_string())?
        .replace(next.clone())?;
    let principal = identity_app_id(&id);
    if new_authority {
        with_kernel_blocking(host.kernel.clone(), move |kernel| {
            match kernel.installed_app(&principal) {
                Ok(_) => kernel.uninstall(&principal).map_err(|e| e.to_string()),
                Err(_) => Ok(()),
            }
        })
        .await?;
        install(&host, &next).await?;
    } else if next.spec.display_name != current.spec.display_name {
        let name = next.spec.display_name.clone();
        with_kernel_blocking(host.kernel.clone(), move |kernel| {
            kernel
                .rename_app(&principal, &name)
                .map_err(|e| e.to_string())
        })
        .await?;
    }
    Ok(next)
}

/// An engine that was turned off lost the permissions its identities held to
/// use it. Ask for the missing ones again, except those the owner refused before.
pub(crate) async fn restore_for_engine(
    host: &Arc<IdentityHost>,
    engine: &str,
) -> Result<(), String> {
    for identity in list(&host.store)? {
        if identity.spec.agent_app_id != engine {
            continue;
        }
        let principal = identity_app_id(&identity.id);
        let lookup = principal.clone();
        let (installed, live, missing) = with_kernel_blocking(host.kernel.clone(), move |kernel| {
            let Ok(app) = kernel.installed_app(&lookup) else {
                return Ok((false, false, Vec::new()));
            };
            let held = kernel.grants_for(&lookup);
            let missing = app
                .manifest
                .grant_requests
                .iter()
                .filter(|request| {
                    !held.iter().any(|grant| {
                        grant.scope == request.scope && grant.data_scope == request.data_scope
                    })
                })
                .cloned()
                .collect::<Vec<_>>();
            Ok((true, kernel.is_app_live(&lookup), missing))
        })
        .await?;
        if !installed {
            continue;
        }
        if !live {
            // The engine was off when Kestral started, so this identity was not
            // restored then. Restoring it keeps its open questions for later.
            install(host, &identity).await?;
        } else {
            let holder = principal.clone();
            let memory = host.permission_memory.clone();
            with_kernel_blocking(host.kernel.clone(), move |kernel| {
                let missing = missing.into_iter().map(|request| (holder.clone(), request));
                memory.defer_requests(kernel, missing)
            })
            .await?;
        }
        let missing = host.permission_memory.take_deferred_of(&principal)?;
        // One checklist per identity. A request that no longer applies is
        // left out, and a denial is the owner's answer, not a failure to enable.
        let holder = principal.clone();
        let prepared = with_kernel_blocking(host.kernel.clone(), move |kernel| {
            Ok(missing
                .into_iter()
                .filter_map(|request| {
                    kernel
                        .prepare_grant(&holder, request)
                        .map_err(|error| eprintln!("identity permission was not restored: {error}"))
                        .ok()
                })
                .collect::<Vec<_>>())
        })
        .await?;
        if !prepared.is_empty() {
            if let Err(error) = grants::approve_grant_group(host.kernel.clone(), prepared).await {
                eprintln!("identity permissions were not restored: {error}");
            }
        }
    }
    Ok(())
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
            host.permission_memory.clone(),
            manifest,
            handlers,
            app_host_kernel::primitives::grant::GrantOrigin::UserAdded,
        )
        .await?;
    }
    Ok(())
}

pub(crate) async fn delete(
    host: Arc<IdentityHost>,
    routines: Arc<RoutineHost>,
    id: String,
) -> Result<(), String> {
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
    let reason = format!("The identity {} was deleted", identity.spec.display_name);
    crate::routines::blocking(move || crate::routines::pause_for_identity(&routines, &id, &reason))
        .await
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

pub(crate) async fn list_views(host: &Arc<IdentityHost>) -> Result<Vec<IdentityView>, String> {
    let identities = list(&host.store)?;
    with_kernel_blocking(host.kernel.clone(), move |kernel| {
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
    host: &Arc<ChatHost>,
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
        let model_access = with_kernel_blocking(host.kernel.clone(), move |kernel| {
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
    let (profile, _, _) =
        crate::chat_threads::thread_model_selection(host, thread.model_profile_receipt).await?;
    let next = profile.map(|profile| profile.egress_zone);
    let (display_name, granted) = with_kernel_blocking(host.kernel.clone(), |kernel| {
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
    store: &Mutex<Store>,
    holder: &AppId,
    request: &GrantRequest,
) -> Result<(), String> {
    if valid_id(holder.as_str())
        && request.scope.provider() == &crate::llm_provider::llm_provider_app_id()
    {
        let identity = get(store, holder.as_str())?;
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
