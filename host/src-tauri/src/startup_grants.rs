//! Which declared permissions Kestral asks about when it restores its apps,
//! and the owner's memory of the ones refused.
//!
//! Nothing here can grant anything. It only decides whether trusted chrome is
//! asked, and every grant still needs the owner's answer there.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use app_host_kernel::ids::{AppId, GrantId};
use app_host_kernel::kernel::{Kernel, PreparedInstall};
use app_host_kernel::manifest::GrantRequest;
use app_host_kernel::primitives::grant::{
    DataScope, Grant, GrantCondition, GrantDuration, GrantScope,
};
use app_host_kernel::services::chrome::GrantIssuancePrompt;

use crate::atomic_json::{load_json_document, persist_json_document, standard_writer};
use crate::grants;

const LABEL: &str = "declined permission store";
const VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Declined {
    holder: AppId,
    scope: GrantScope,
    data_scope: DataScope,
    condition: GrantCondition,
    duration: GrantDuration,
}

impl Declined {
    fn of_request(holder: &AppId, request: &GrantRequest) -> Self {
        Self {
            holder: holder.clone(),
            scope: request.scope.clone(),
            data_scope: request.data_scope.clone(),
            condition: request.condition,
            duration: request.duration,
        }
    }

    fn of_prompt(prompt: &GrantIssuancePrompt) -> Self {
        Self {
            holder: prompt.app_id.clone(),
            scope: prompt.scope.clone(),
            data_scope: prompt.data_scope.clone(),
            condition: prompt.condition,
            duration: prompt.duration,
        }
    }

    fn of_grant(grant: &Grant) -> Self {
        let duration = grant
            .expires_at
            .and_then(|end| u32::try_from((end - grant.issued_at).num_seconds()).ok())
            .and_then(std::num::NonZeroU32::new)
            .map_or(GrantDuration::NonExpiring, |seconds| {
                GrantDuration::ExpiresAfter { seconds }
            });
        Self {
            holder: grant.holder.clone(),
            scope: grant.scope.clone(),
            data_scope: grant.data_scope.clone(),
            condition: grant.condition,
            duration,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u32,
    declined: Vec<Declined>,
}

/// Permissions the owner refused, revoked or replaced, kept so a restart does
/// not ask for them again.
struct DeclinedPermissions {
    path: PathBuf,
    document: Document,
}

impl DeclinedPermissions {
    pub(crate) fn open(path: PathBuf) -> Result<Self, String> {
        let document = load_json_document::<Document>(&path, LABEL)?.unwrap_or(Document {
            version: VERSION,
            declined: Vec::new(),
        });
        if document.version != VERSION {
            return Err(format!("unsupported {LABEL} version: {}", document.version));
        }
        Ok(Self { path, document })
    }

    /// Record the owner's answer to one standing-permission question.
    pub(crate) fn answered(
        &mut self,
        prompt: &GrantIssuancePrompt,
        approved: bool,
    ) -> Result<(), String> {
        self.set(Declined::of_prompt(prompt), !approved)
    }

    /// Record that the owner took this permission away.
    pub(crate) fn revoked(&mut self, grant: &Grant) -> Result<(), String> {
        self.set(Declined::of_grant(grant), true)
    }

    fn contains(&self, holder: &AppId, request: &GrantRequest) -> bool {
        self.document
            .declined
            .contains(&Declined::of_request(holder, request))
    }

    fn set(&mut self, entry: Declined, declined: bool) -> Result<(), String> {
        let present = self.document.declined.contains(&entry);
        if present == declined {
            return Ok(());
        }
        let mut entries = self.document.declined.clone();
        if declined {
            entries.push(entry);
        } else {
            entries.retain(|existing| existing != &entry);
        }
        let document = Document {
            version: VERSION,
            declined: entries,
        };
        persist_json_document(&self.path, &document, LABEL, standard_writer().as_ref())
            .map_err(|error| error.into_message())?;
        self.document = document;
        Ok(())
    }
}

/// A model request without a profile or egress zone can never authorize a
/// call. Chat asks for the chosen profile when the owner first sends to it.
pub(crate) fn names_no_model(scope: &GrantScope, data_scope: &DataScope) -> bool {
    scope.provider() == &crate::llm_provider::llm_provider_app_id()
        && *data_scope == DataScope::None
}

fn request_of(prompt: GrantIssuancePrompt) -> (AppId, GrantRequest) {
    let request = GrantRequest {
        scope: prompt.scope,
        data_scope: prompt.data_scope,
        condition: prompt.condition,
        duration: prompt.duration,
        reason: prompt.reason,
    };
    (prompt.app_id, request)
}

/// Requests of restored apps that are still worth asking about: not refused,
/// and not already held under any origin.
fn still_wanted(
    kernel: &Kernel,
    declined: &DeclinedPermissions,
    holder: &AppId,
    request: &GrantRequest,
) -> bool {
    !names_no_model(&request.scope, &request.data_scope)
        && !declined.contains(holder, request)
        && !kernel.grants_for(holder).into_iter().any(|grant| {
            grant.scope == request.scope
                && grant.data_scope == request.data_scope
                && grant.condition == request.condition
        })
}

/// What the owner answered before, and what still waits to be asked.
pub(crate) struct PermissionMemory {
    declined: Mutex<DeclinedPermissions>,
    /// Questions about restored apps, asked once startup no longer waits.
    deferred: Mutex<Vec<(AppId, GrantRequest)>>,
}

impl PermissionMemory {
    pub(crate) fn open(path: PathBuf) -> Result<Self, String> {
        Ok(Self {
            declined: Mutex::new(DeclinedPermissions::open(path)?),
            deferred: Mutex::default(),
        })
    }

    /// Restoring a registered app never waits for an answer: its open questions
    /// are kept for after startup. Model requests that name no model are dropped.
    pub(crate) fn defer_restored_prompts(
        &self,
        kernel: &Kernel,
        prepared: &mut PreparedInstall,
    ) -> Result<(), String> {
        let restoring = prepared.restores_registered_app();
        let withheld = prepared.withhold_grant_prompts(|prompt| {
            restoring || names_no_model(&prompt.scope, &prompt.data_scope)
        });
        if !restoring {
            return Ok(());
        }
        self.defer_requests(kernel, withheld.into_iter().map(request_of))
    }

    /// Starting a registered app again asks only what the owner has not
    /// answered: neither what they refused, revoked or replaced, nor what is
    /// already granted.
    pub(crate) fn drop_answered(
        &self,
        kernel: &Kernel,
        prepared: &mut PreparedInstall,
        consumers: &mut Vec<(AppId, GrantRequest)>,
    ) -> Result<(), String> {
        let declined = self
            .declined
            .lock()
            .map_err(|_| "declined permission lock poisoned".to_string())?;
        prepared.withhold_grant_prompts(|prompt| {
            let (holder, request) = request_of(prompt.clone());
            !still_wanted(kernel, &declined, &holder, &request)
        });
        consumers.retain(|(holder, request)| still_wanted(kernel, &declined, holder, request));
        Ok(())
    }

    pub(crate) fn defer_requests(
        &self,
        kernel: &Kernel,
        requests: impl IntoIterator<Item = (AppId, GrantRequest)>,
    ) -> Result<(), String> {
        let declined = self
            .declined
            .lock()
            .map_err(|_| "declined permission lock poisoned".to_string())?;
        let mut deferred = self
            .deferred
            .lock()
            .map_err(|_| "deferred permission lock poisoned".to_string())?;
        deferred.extend(
            requests
                .into_iter()
                .filter(|(holder, request)| still_wanted(kernel, &declined, holder, request)),
        );
        Ok(())
    }

    pub(crate) fn take_deferred(&self) -> Result<Vec<(AppId, GrantRequest)>, String> {
        self.deferred
            .lock()
            .map(|mut deferred| std::mem::take(&mut *deferred))
            .map_err(|_| "deferred permission lock poisoned".to_string())
    }

    /// What waits to be asked about one app that was restored after startup.
    pub(crate) fn take_deferred_of(&self, holder: &AppId) -> Result<Vec<GrantRequest>, String> {
        let mut deferred = self
            .deferred
            .lock()
            .map_err(|_| "deferred permission lock poisoned".to_string())?;
        let (wanted, rest) = std::mem::take(&mut *deferred)
            .into_iter()
            .partition::<Vec<_>, _>(|(app, _)| app == holder);
        *deferred = rest;
        Ok(wanted.into_iter().map(|(_, request)| request).collect())
    }

    /// The owner's own revocation: a restart must not ask for it again.
    pub(crate) fn revoke(&self, kernel: &mut Kernel, grant_id: &GrantId) -> Result<(), String> {
        let grant = kernel
            .installed_apps()
            .flat_map(|app| kernel.grants_for(&app.manifest.app_id))
            .find(|grant| &grant.grant_id == grant_id)
            .cloned();
        kernel
            .revoke_grant(grant_id)
            .map_err(|error| error.to_string())?;
        if let Some(grant) = grant {
            self.declined
                .lock()
                .map_err(|_| "declined permission lock poisoned".to_string())?
                .revoked(&grant)?;
        }
        Ok(())
    }

    /// Only an answer counts. A request that timed out is not remembered.
    pub(crate) fn remember_answers(
        &self,
        answers: impl IntoIterator<Item = (GrantIssuancePrompt, bool)>,
    ) {
        let Ok(mut declined) = self.declined.lock() else {
            return;
        };
        for (prompt, approved) in answers {
            if let Err(error) = declined.answered(&prompt, approved) {
                eprintln!("remembering a permission answer failed: {error}");
            }
        }
    }
}

/// Ask, one checklist per app, after startup has finished. Nothing waits on
/// the answers, and an unanswered question grants nothing.
pub(crate) fn ask_later(kernel: Arc<Mutex<Kernel>>, wanted: Vec<(AppId, GrantRequest)>) {
    let mut by_holder: BTreeMap<AppId, Vec<GrantRequest>> = BTreeMap::new();
    for (holder, request) in wanted {
        by_holder.entry(holder).or_default().push(request);
    }
    if by_holder.is_empty() {
        return;
    }
    tauri::async_runtime::spawn(async move {
        for (holder, requests) in by_holder {
            if let Err(error) = grants::issue_grant_group(kernel.clone(), holder, requests).await {
                eprintln!("restoring permissions failed: {error}");
            }
        }
    });
}

#[cfg(test)]
mod tests;
