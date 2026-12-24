//! Access that other apps held to a tool server when it went away.
//!
//! Disconnecting a server, or restarting Kestral, uninstalls its app and so
//! revokes every grant over it. This keeps a list of what was lost, and the
//! next explicit connect offers it again through trusted chrome. Nothing is
//! restored without that new decision.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use app_host_kernel::ids::AppId;
use app_host_kernel::kernel::Kernel;
use app_host_kernel::manifest::GrantRequest;
use app_host_kernel::primitives::grant::{DataScope, GrantCondition, GrantDuration, GrantScope};
use app_host_kernel::PreparedGrant;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::atomic_json::{load_json_document, persist_json_document, standard_writer};

const FILE: &str = "mcp-remembered-access.json";
const LABEL: &str = "remembered tool server access";
const FORMAT_VERSION: u32 = 1;
static FILE_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Lost {
    holder: AppId,
    scope: GrantScope,
    data_scope: DataScope,
    expires_at: Option<DateTime<Utc>>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    format_version: u32,
    servers: BTreeMap<String, Vec<Lost>>,
}

fn path(profile_root: &Path) -> PathBuf {
    profile_root.join(FILE)
}

fn load(profile_root: &Path) -> Result<Document, String> {
    let document: Document = load_json_document(&path(profile_root), LABEL)?.unwrap_or(Document {
        format_version: FORMAT_VERSION,
        servers: BTreeMap::new(),
    });
    if document.format_version != FORMAT_VERSION {
        return Err(format!(
            "unsupported {LABEL} format {}",
            document.format_version
        ));
    }
    Ok(document)
}

fn update(
    profile_root: &Path,
    change: impl FnOnce(&mut BTreeMap<String, Vec<Lost>>) -> bool,
) -> Result<(), String> {
    let _guard = FILE_LOCK
        .lock()
        .map_err(|_| format!("{LABEL} lock poisoned"))?;
    let mut document = load(profile_root)?;
    if !change(&mut document.servers) {
        return Ok(());
    }
    persist_json_document(
        &path(profile_root),
        &document,
        LABEL,
        standard_writer().as_ref(),
    )
    .map_err(|error| error.into_message())
}

/// Record what other apps may do with this server, just before its app is
/// uninstalled. Sharing principals are managed by their profile instead.
pub(crate) fn remember(
    profile_root: &Path,
    kernel: &Kernel,
    server_id: &str,
) -> Result<(), String> {
    let provider = super::app_id_for_server(server_id);
    let lost: Vec<Lost> = kernel
        .installed_apps()
        .map(|app| app.manifest.app_id.clone())
        .filter(|holder| *holder != provider && !holder.as_str().starts_with("mcp-export/"))
        .flat_map(|holder| {
            kernel
                .grants_for(&holder)
                .into_iter()
                .filter(|grant| *grant.scope.provider() == provider)
                .map(|grant| Lost {
                    holder: grant.holder.clone(),
                    scope: grant.scope.clone(),
                    data_scope: grant.data_scope.clone(),
                    expires_at: grant.expires_at,
                })
                .collect::<Vec<_>>()
        })
        .collect();
    if lost.is_empty() {
        return Ok(());
    }
    update(profile_root, |servers| {
        servers.insert(server_id.to_string(), lost);
        true
    })
}

pub(crate) fn forget(profile_root: &Path, server_id: &str) -> Result<(), String> {
    update(profile_root, |servers| servers.remove(server_id).is_some())
}

/// The requests that would restore what was lost, grouped by holder. Every one
/// asks for approval per use, whatever the old grant said, and an expiring one
/// keeps its original end.
fn requests(
    kernel: &Kernel,
    lost: Vec<Lost>,
    now: DateTime<Utc>,
) -> BTreeMap<AppId, Vec<GrantRequest>> {
    let mut by_holder: BTreeMap<AppId, Vec<GrantRequest>> = BTreeMap::new();
    for entry in lost {
        let duration = match entry.expires_at {
            None => GrantDuration::NonExpiring,
            Some(end) => match u32::try_from((end - now).num_seconds())
                .ok()
                .and_then(std::num::NonZeroU32::new)
            {
                Some(seconds) => GrantDuration::ExpiresAfter { seconds },
                None => continue,
            },
        };
        let covered = kernel
            .grants_for(&entry.holder)
            .into_iter()
            .any(|grant| grant.scope == entry.scope && grant.data_scope.covers(&entry.data_scope));
        let requests = by_holder.entry(entry.holder).or_default();
        if !covered
            && !requests
                .iter()
                .any(|seen| seen.scope == entry.scope && seen.data_scope == entry.data_scope)
        {
            requests.push(GrantRequest {
                scope: entry.scope,
                data_scope: entry.data_scope,
                condition: GrantCondition::RequiresApproval,
                duration,
                reason: "Restore the access it had before this tool server was disconnected \
                         or Kestral restarted"
                    .into(),
            });
        }
    }
    by_holder
}

/// Ask again for the access lost with this server, one dialog per app. The
/// list is cleared once asked, so a refusal is not repeated.
pub(crate) async fn offer(host: Arc<crate::Host>, server_id: String) -> Result<(), String> {
    let root = host.paths.root().to_path_buf();
    let Some(lost) = load(&root)?.servers.remove(&server_id) else {
        return Ok(());
    };
    let groups = crate::with_kernel_blocking(host.clone(), move |kernel| {
        Ok(requests(kernel, lost, Utc::now())
            .into_iter()
            .map(|(holder, requests)| {
                requests
                    .into_iter()
                    // A tool the server no longer offers cannot be restored.
                    .filter_map(|request| kernel.prepare_grant(&holder, request).ok())
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>())
    })
    .await?;
    for prepared in groups {
        let approvals = tauri::async_runtime::spawn_blocking(move || {
            PreparedGrant::await_grouped_approvals(prepared).map_err(|error| error.to_string())
        })
        .await
        .map_err(|error| format!("grant approval task failed: {error}"))??;
        crate::with_kernel_blocking(host.clone(), move |kernel| {
            for approval in approvals {
                kernel
                    .commit_grant(approval)
                    .map_err(|error| error.to_string())?;
            }
            Ok(())
        })
        .await?;
    }
    forget(&root, &server_id)
}

#[cfg(test)]
mod tests;
