//! Agentic App Host — Tauri shell.
//!
//! The desktop shell contributes the two user-facing boundaries the kernel
//! cannot provide for itself:
//!
//! - **Trusted chrome**: approval prompts and notices rendered in
//!   shell-owned UI that apps cannot draw over ([`chrome::ShellChrome`]).
//! - **A window**: views over the public kernel API (apps, runs, artifacts)
//!   and surface forms that emit `ActionIntent`s.
//!
//! The host runtime also owns adapters, persistence, package and process
//! lifecycle, profiles, and transports outside the protocol-agnostic kernel.
//! Apps still enter kernel authority only through its public action path.

#[cfg(all(feature = "dev-mcp", not(debug_assertions)))]
compile_error!("the dev-mcp feature must not be enabled in production builds");

mod agent_worker;
mod agent_worker_protocol;
mod app_data;
pub mod app_manager;
mod approval_facts;
mod approval_inbox;
mod artifacts_app;
mod atomic_json;
pub mod chat_app;
pub mod chat_model_profiles;
mod chat_operations;
mod chat_runtime;
pub mod chat_store;
mod chrome;
mod command_error;
use command_error::CommandError;
pub mod config;
mod dictation;
mod egress;
mod file_resources;
mod git_source;
pub(crate) mod host_paths;
pub mod identities;
pub mod identity;
mod invocation_executor;
mod kernel_state;
mod llm_client;
pub mod llm_provider;
mod managed_data;
pub mod mcp;
pub mod mcp_export;
pub mod mcp_gateway;
mod memory_contract;
mod node_worker;
mod startup;
use startup::Startup;
mod permissions_app;
mod portable;
mod profile_migration;
// Generic capability-provider fixture for in-crate and integration tests.
pub mod package;
pub(crate) mod profiles;
pub mod publisher_trust;
pub mod remote_api;
mod remote_auth;
mod routines;
mod startup_grants;
mod surface_state;
pub mod surface_ui;
mod system_reset;
#[cfg(any(test, feature = "test-fixtures"))]
pub mod test_app;
mod tool_mapping;

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use chat_store::{ChatStore, ChatThread, ChatThreadSummary};
use config::{
    CompareAppConfigResult, ConnectionTestResult, ConnectorConfigView, ConnectorProbe, HostConfig,
    HostConfigService, McpExportProfileView, McpServerConfigView, ModelListResult,
};
use file_resources::{
    file_broker_handlers, file_broker_manifest, file_resource_grant_request,
    file_resource_registry_path, FileResourceGrantOperation, FileResourceRegistryService,
    FileResourceView, FileResourceWatcher, TrustedFileResourceView,
};
use mcp::{McpConnections, McpServerStatusView};
use mcp_gateway::{AuditLog, BearerProfileAuth, GatewayContext, RunningGateway};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use tauri::ipc::{Channel, CommandArg, CommandItem, InvokeError};
use tauri::webview::DownloadEvent;
use tauri::Runtime;
use tauri::{Emitter, Manager, State};

use app_host_kernel::ids::{
    AppId, ArtifactId, ExtensionPointName, GrantId, ResourceId, RunId, SecretName, SecretRef,
    SurfaceName,
};
use app_host_kernel::invocation::CapabilityHandler;
use app_host_kernel::kernel::{
    CapabilityUseView, Kernel, PreparedGrant, PreparedInstall, SurfaceActionOutcome,
};
use app_host_kernel::manifest::GrantRequest;
use app_host_kernel::primitives::artifact::Artifact;
use app_host_kernel::primitives::grant::{
    DataScope, Grant, GrantCondition, GrantDuration, GrantOrigin, GrantScope, GrantStatus,
    GrantStatusView,
};
use app_host_kernel::primitives::surface::ActionIntent;
use app_host_kernel::schema::{validate_against_schema, SchemaViolation};
use app_host_kernel::services::broker::{GrantCheck, IssueResult};
use app_host_kernel::services::ledger::{LedgerEvent, LedgerRecord};
use app_host_kernel::services::registry::InstalledApp;
use app_host_kernel::services::router::{AppDataChangeKind, AppEventEnvelope, EventInboxStatus};
use app_host_kernel::services::surfaces::SurfaceBinding;
use app_host_kernel::JsonObject;

use host_paths::HostPaths;
use profiles::{ProfileIdentity, ProfileRecord, ProfileRegistryService, ProfileView};
use surface_ui::{SurfaceUiRegistry, SurfaceUiView};

use app_manager::{
    AppManager, AppStatusView, ManagedAppOperation, ManagedAppTransitionPlan,
    ManagedAppTransitionRequest, UpdateJournal, UpdatePhase,
};
use package::PackageInspection;
use publisher_trust::{RevokeKeyRequest, TrustKeyRequest, TrustRecord};

#[derive(Serialize)]
#[serde(deny_unknown_fields)]
struct InstalledAppView {
    #[serde(flatten)]
    app: InstalledApp,
    icon: Option<package::AppIconView>,
    theme_colors: Vec<package::AppThemeColor>,
}

use chat_app::ChatPromptPreview;
use chrome::{
    OAuthPublicEvent, PendingApprovals, PendingOAuthSessions, ShellChrome, TrustedNoticeRecord,
    TrustedNoticeStore, CHROME_OAUTH_EVENT,
};

pub(crate) struct Host {
    // Lock ordering matters: the llm-provider handler may acquire the config
    // lock while the kernel lock is already held, so command paths must never
    // block on the kernel while holding the config lock.
    kernel: Arc<Mutex<Kernel>>,
    kernel_invoker: agent_worker::KernelInvokerClient,
    config: Arc<Mutex<HostConfigService>>,
    chat_store: Arc<Mutex<ChatStore>>,
    pub(crate) identities: Arc<Mutex<identities::Store>>,
    chat_operations: Arc<chat_operations::ChatOperations>,
    dictation: Mutex<dictation::Active>,
    pending: Arc<PendingApprovals>,
    oauth: Arc<PendingOAuthSessions>,
    notices: Arc<Mutex<TrustedNoticeStore>>,
    profiles: Arc<Mutex<ProfileRegistryService>>,
    startup: Startup,
    declined_permissions: Mutex<startup_grants::DeclinedPermissions>,
    /// Questions about restored apps, asked once startup no longer waits.
    deferred_grants: Mutex<Vec<(AppId, GrantRequest)>>,
    routines: Mutex<routines::Store>,
    routine_chrome: Arc<dyn app_host_kernel::services::chrome::TrustedChrome>,
    mcp_export_transition: tauri::async_runtime::Mutex<()>,
    mcp_connections: Arc<McpConnections>,
    mcp_gateway: Mutex<Option<RunningGateway>>,
    /// Shared MCP-gateway audit log. Owned by the Host (not the transient
    /// running gateway) so its in-memory recent-activity window survives
    /// gateway stop/start and can be read by the Settings UI.
    mcp_audit: Arc<AuditLog>,
    file_resources: Arc<Mutex<FileResourceRegistryService>>,
    file_resource_watcher: Mutex<Option<FileResourceWatcher>>,
    file_resource_transition: tauri::async_runtime::Mutex<()>,
    /// Static custom app-surface UI bundles, served to sandboxed frames. Not
    /// kernel state — pure host presentation over the grant-checked action
    /// path (see `surface_ui`).
    surface_ui: Arc<Mutex<SurfaceUiRegistry>>,
    surface_server: Mutex<Option<surface_ui::RunningSurfaceServer>>,
    /// Bounded app-private state for sandboxed surfaces. This is presentation
    /// state, not a capability path; open bindings still scope every access.
    surface_state: Arc<Mutex<surface_state::SurfaceStateStore>>,
    /// Bounded app-owned domain data for backend-free packages. Access is
    /// scoped either by a live surface binding or a generated read capability.
    managed_data: Arc<Mutex<managed_data::ManagedDataStore>>,
    /// Third-party app lifecycle (install/enable/disable/uninstall). Bundled
    /// apps are not managed here.
    app_manager: Arc<Mutex<AppManager>>,
    managed_app_transition: tauri::async_runtime::Mutex<()>,
    completed_reset: system_reset::CompletedReset,
    paths: HostPaths,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct ConfigStorageInfo {
    config_path: String,
    secrets_path: String,
    chat_store_path: String,
    file_resource_registry_path: String,
    profile_registry_path: String,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct SystemResetRequestResult {
    restart_required: bool,
}

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateKestralProfileRequest {
    display_name: String,
    slug: String,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct SendChatMessageResult {
    thread: ChatThread,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct AttachChatArtifactResult {
    thread: ChatThread,
    contribution: crate::chat_store::ChatContribution,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ChatStreamEvent {
    kind: String,
    content: String,
    reasoning: String,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct GrantView {
    #[serde(flatten)]
    grant: Grant,
    holder_display_name: String,
    status: GrantStatus,
    origin: GrantOrigin,
}

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct GrantEditorRequest {
    holder: AppId,
    scope: GrantScope,
    data_scope: DataScope,
    condition: GrantCondition,
    duration: GrantDuration,
    reason: String,
    allow_all_provider_scope: bool,
    #[serde(default)]
    acknowledge_less_interactive_mcp: bool,
}

impl GrantEditorRequest {
    fn grant_request(&self) -> Result<GrantRequest, String> {
        if matches!(&self.scope, GrantScope::AllProviderCapabilities { .. })
            && !self.allow_all_provider_scope
        {
            return Err("all-provider scope requires the advanced-scope acknowledgement".into());
        }
        if self.scope.provider().as_str().starts_with("mcp-")
            && self.condition != GrantCondition::RequiresApproval
            && !self.acknowledge_less_interactive_mcp
        {
            return Err(
                "notify or silent MCP access requires acknowledging that future tool calls may proceed without approval"
                    .into(),
            );
        }
        Ok(GrantRequest {
            scope: self.scope.clone(),
            data_scope: self.data_scope.clone(),
            condition: self.condition,
            duration: self.duration,
            reason: if self.reason.trim().is_empty() {
                "Added from the permissions page".into()
            } else {
                self.reason.trim().to_string()
            },
        })
    }
}

#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "kebab-case", deny_unknown_fields)]
enum PermissionProposalSubmission {
    Issued {
        grant_id: GrantId,
        effective_condition: GrantCondition,
    },
    AlreadyActive {
        grant_id: GrantId,
        effective_condition: GrantCondition,
    },
    Refused,
}

enum HostState<'a> {
    Tauri(State<'a, Arc<Host>>),
    Direct(&'a Arc<Host>),
}

impl<'a> HostState<'a> {
    fn direct(host: &'a Arc<Host>) -> Self {
        Self::Direct(host)
    }

    fn inner(&self) -> &'a Arc<Host> {
        match self {
            Self::Tauri(state) => state.inner(),
            Self::Direct(host) => host,
        }
    }
}

impl std::ops::Deref for HostState<'_> {
    type Target = Arc<Host>;

    fn deref(&self) -> &Self::Target {
        self.inner()
    }
}

impl<'a, 'de: 'a, R: Runtime> CommandArg<'de, R> for HostState<'a> {
    fn from_command(command: CommandItem<'de, R>) -> Result<Self, InvokeError> {
        State::<Arc<Host>>::from_command(command).map(Self::Tauri)
    }
}

/// Wall-clock timestamp for install records. The kernel's own clock is
/// internal; host-side records use system time.
fn now_rfc3339() -> String {
    chrono::Utc::now().to_rfc3339()
}

/// Kernel access for synchronous commands, which Tauri dispatches on the
/// webview's main thread. Must never wait: the kernel mutex is held for the
/// whole duration of a trusted-chrome prompt, and `resolve_approval` — the
/// only way the user's answer reaches the kernel — runs on this same thread.
/// A waiting lock here freezes the window and deadlocks the approval until
/// its timeout. Failing fast lets the frontend simply poll again.
fn with_kernel_now<T>(
    host: &Arc<Host>,
    operation: impl FnOnce(&mut Kernel) -> Result<T, String>,
) -> Result<T, CommandError> {
    // This must stay a non-blocking acquire: some handler paths run under the
    // kernel lock and may reach back into host config, so waiting here while a
    // config lock is held would turn lock inversion into a deadlock.
    let mut kernel = host.kernel.try_lock().map_err(CommandError::lock)?;
    operation(&mut kernel).map_err(Into::into)
}

/// Kernel access for short state transitions. Operations that wait for trusted
/// chrome must use the prepare/approve/commit APIs and call this helper only
/// before and after the wait.
async fn with_kernel_blocking<T: Send + 'static>(
    host: Arc<Host>,
    operation: impl FnOnce(&mut Kernel) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut kernel = host.kernel.lock().map_err(|_| "kernel lock poisoned")?;
        operation(&mut kernel)
    })
    .await
    .map_err(|error| format!("kernel task failed: {error}"))?
}

// Admission and the synchronous update share the send registry lock. A new
// Chat send either observes the completed change or prevents it altogether.
async fn with_provider_change<T: Send + 'static>(
    host: Arc<Host>,
    provider: bool,
    operation: impl FnOnce(&mut Kernel) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let active = host.chat_operations.clone();
    with_kernel_blocking(host, move |kernel| {
        if !provider {
            return operation(kernel);
        }
        active.without_sends(|| operation(kernel))
    })
    .await
}

async fn install_kernel_app_phased(
    host: Arc<Host>,
    manifest: app_host_kernel::manifest::SealedManifest,
    handlers: std::collections::BTreeMap<app_host_kernel::ids::CapabilityName, CapabilityHandler>,
    origin: GrantOrigin,
) -> Result<(), String> {
    let prepare_host = host.clone();
    let prepared = with_kernel_blocking(host.clone(), move |kernel| {
        let expected_manifest = manifest.clone();
        // Only a live app is upgraded directly. A dormant registration restored
        // from durable state goes through prepare_install, where the kernel
        // picks rebind, compatible in-place upgrade, or replacement and
        // re-requests any manifest grant that went missing while dormant.
        let app_id = &expected_manifest.manifest.app_id;
        if let Ok(installed) = kernel.installed_app(app_id) {
            if kernel.is_app_live(app_id)
                && (installed.manifest != expected_manifest.manifest
                    || installed.content_hash != expected_manifest.content_hash)
                && installed
                    .manifest
                    .has_same_upgrade_contract(&expected_manifest.manifest)
            {
                kernel
                    .upgrade_app(expected_manifest, handlers)
                    .map_err(|error| error.to_string())?;
                return Ok(None);
            }
        }
        match kernel.prepare_install_with_grant_origin(manifest, handlers, origin) {
            Ok(mut prepared) => {
                defer_restored_prompts(&prepare_host, kernel, &mut prepared)?;
                Ok(Some(prepared))
            }
            Err(app_host_kernel::KernelError::AppAlreadyInstalled(app_id)) => {
                let installed = kernel
                    .installed_app(&app_id)
                    .map_err(|error| error.to_string())?;
                if installed.manifest == expected_manifest.manifest
                    && installed.content_hash == expected_manifest.content_hash
                {
                    Ok(None)
                } else {
                    Err(format!(
                        "app '{app_id}' is already installed with different content"
                    ))
                }
            }
            Err(error) => Err(error.to_string()),
        }
    })
    .await?;
    let Some(prepared): Option<PreparedInstall> = prepared else {
        return Ok(());
    };
    let approval = tauri::async_runtime::spawn_blocking(move || prepared.await_approval())
        .await
        .map_err(|error| format!("install approval task failed: {error}"))?;
    with_kernel_blocking(host, move |kernel| {
        kernel
            .commit_install(approval)
            .map(|_| ())
            .map_err(|error| error.to_string())
    })
    .await
}

/// Restoring a registered app never waits for an answer: its open questions
/// are kept for after startup. Model requests that name no model are dropped.
fn defer_restored_prompts(
    host: &Host,
    kernel: &Kernel,
    prepared: &mut PreparedInstall,
) -> Result<(), String> {
    let restoring = prepared.restores_registered_app();
    let withheld = prepared.withhold_grant_prompts(|prompt| {
        restoring || startup_grants::names_no_model(&prompt.scope, &prompt.data_scope)
    });
    if !restoring {
        return Ok(());
    }
    let requests = withheld.into_iter().map(|prompt| {
        let request = GrantRequest {
            scope: prompt.scope,
            data_scope: prompt.data_scope,
            condition: prompt.condition,
            duration: prompt.duration,
            reason: prompt.reason,
        };
        (prompt.app_id, request)
    });
    defer_grant_requests(host, kernel, requests)
}

fn defer_grant_requests(
    host: &Host,
    kernel: &Kernel,
    requests: impl IntoIterator<Item = (AppId, GrantRequest)>,
) -> Result<(), String> {
    let declined = host
        .declined_permissions
        .lock()
        .map_err(|_| "declined permission lock poisoned".to_string())?;
    let mut deferred = host
        .deferred_grants
        .lock()
        .map_err(|_| "deferred permission lock poisoned".to_string())?;
    deferred.extend(requests.into_iter().filter(|(holder, request)| {
        startup_grants::still_wanted(kernel, &declined, holder, request)
    }));
    Ok(())
}

/// Ask for several of one holder's permissions in a single checklist.
pub(crate) async fn issue_grant_group(
    host: Arc<Host>,
    holder: AppId,
    requests: Vec<GrantRequest>,
) -> Result<(), String> {
    let prepared = with_kernel_blocking(host.clone(), move |kernel| {
        requests
            .into_iter()
            .map(|request| {
                kernel
                    .prepare_grant(&holder, request)
                    .map_err(|error| error.to_string())
            })
            .collect::<Result<Vec<_>, _>>()
    })
    .await?;
    approve_grant_group(host, prepared).await
}

/// Ask for prepared permissions of one holder in a single checklist and issue
/// the ones the owner allowed.
pub(crate) async fn approve_grant_group(
    host: Arc<Host>,
    prepared: Vec<PreparedGrant>,
) -> Result<(), String> {
    let approvals = tauri::async_runtime::spawn_blocking(move || {
        PreparedGrant::await_grouped_approvals(prepared).map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| format!("grant approval task failed: {error}"))??;
    with_kernel_blocking(host, move |kernel| {
        for approval in approvals {
            kernel
                .commit_grant(approval)
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    })
    .await
}

async fn install_bundled_apps_phased(
    host: Arc<Host>,
    config: Arc<Mutex<HostConfigService>>,
    file_resources: Arc<Mutex<FileResourceRegistryService>>,
) -> Result<(), String> {
    let llm_manifest = app_host_kernel::manifest::seal(llm_provider::llm_provider_manifest());
    install_kernel_app_phased(
        host.clone(),
        llm_manifest,
        llm_provider::llm_provider_handlers(config),
        GrantOrigin::SystemBundled,
    )
    .await?;

    let artifacts_manifest = app_host_kernel::manifest::seal(artifacts_app::artifacts_manifest());
    install_kernel_app_phased(
        host.clone(),
        artifacts_manifest,
        artifacts_app::artifacts_handlers(),
        GrantOrigin::SystemBundled,
    )
    .await?;

    let file_broker = file_broker_manifest();
    let file_broker_sealed = app_host_kernel::manifest::seal(file_broker);

    let permissions_manifest =
        app_host_kernel::manifest::seal(permissions_app::permissions_manifest());
    install_kernel_app_phased(
        host.clone(),
        permissions_manifest,
        permissions_app::permissions_handlers(),
        GrantOrigin::SystemBundled,
    )
    .await?;

    install_kernel_app_phased(
        host.clone(),
        file_broker_sealed,
        file_broker_handlers(file_resources.clone()),
        GrantOrigin::SystemBundled,
    )
    .await?;

    install_kernel_app_phased(
        host.clone(),
        app_host_kernel::manifest::seal(routines::manifest(None)),
        BTreeMap::new(),
        GrantOrigin::SystemBundled,
    )
    .await?;
    let chat_manifest = with_kernel_blocking(host.clone(), |kernel| {
        Ok(chat_app::chat_manifest_for_kernel(kernel))
    })
    .await?;
    let chat_handlers = chat_app::chat_handlers(host.chat_store.clone());
    install_kernel_app_phased(
        host,
        chat_manifest,
        chat_handlers,
        GrantOrigin::SystemBundled,
    )
    .await
}

async fn activate_managed_app(
    host: Arc<Host>,
    app_id: String,
    prepared: app_manager::PreparedActivation,
    at_startup: bool,
) -> Result<(), String> {
    let result =
        activate_managed_app_checked(host.clone(), app_id.clone(), prepared, at_startup).await;
    if let Err(reason) = result {
        host.app_manager
            .lock()
            .map_err(|_| "app manager lock poisoned".to_string())?
            .record_failure(&app_id, reason);
    }
    Ok(())
}

async fn activate_managed_app_checked(
    host: Arc<Host>,
    app_id: String,
    prepared: app_manager::PreparedActivation,
    at_startup: bool,
) -> Result<(), String> {
    let prepared_client = prepared.client();
    let manager = host.app_manager.clone();
    let prepare_app_id = app_id.clone();
    let prepare_host = host.clone();
    let activation = with_kernel_blocking(host.clone(), move |kernel| {
        let manager = manager
            .lock()
            .map_err(|_| "app manager lock poisoned".to_string())?;
        let mut activation = manager
            .prepare_kernel_activation(kernel, &prepare_app_id, prepared)
            .map_err(|error| error.reason)?;
        if at_startup {
            defer_restored_prompts(&prepare_host, kernel, &mut activation.install)?;
            let requests = std::mem::take(&mut activation.continuation.consumer_grant_requests);
            defer_grant_requests(
                &prepare_host,
                kernel,
                requests
                    .into_iter()
                    .map(|consumer| (consumer.holder, consumer.request)),
            )?;
        }
        Ok(activation)
    })
    .await;
    let activation = match activation {
        Ok(activation) => activation,
        Err(error) => {
            if let Some(client) = prepared_client {
                client.shutdown();
            }
            return Err(error);
        }
    };

    let approval =
        tauri::async_runtime::spawn_blocking(move || activation.install.await_approval())
            .await
            .map_err(|error| format!("app approval task failed: {error}"))?;
    let continuation = {
        let manager = host.app_manager.clone();
        let activation = activation.continuation;
        let app_id = app_id.clone();
        with_kernel_blocking(host.clone(), move |kernel| {
            let mut manager = manager
                .lock()
                .map_err(|_| "app manager lock poisoned".to_string())?;
            manager
                .commit_kernel_activation(kernel, &app_id, approval, activation)
                .map_err(|error| error.reason)
        })
        .await
    };
    let continuation = match continuation {
        Ok(continuation) => continuation,
        Err(error) => {
            if let Some(client) = prepared_client.clone() {
                client.shutdown();
            }
            return Err(error);
        }
    };

    let activation_client = continuation.client.clone();
    let prepared_grants = {
        let manager = host.app_manager.clone();
        // One checklist per app that would be allowed to use this one.
        let mut by_holder = BTreeMap::<AppId, Vec<_>>::new();
        for consumer in continuation.consumer_grant_requests.clone() {
            by_holder
                .entry(consumer.holder.clone())
                .or_default()
                .push(consumer);
        }
        with_kernel_blocking(host.clone(), move |kernel| {
            let manager = manager
                .lock()
                .map_err(|_| "app manager lock poisoned".to_string())?;
            by_holder
                .into_values()
                .map(|requests| manager.prepare_consumer_grants(kernel, requests))
                .collect::<Result<Vec<_>, _>>()
        })
        .await
    };
    let grant_plans = match prepared_grants {
        Ok(grant_plans) => grant_plans,
        Err(error) => {
            let rollback = with_kernel_blocking(host.clone(), {
                let app_id = continuation.app_id.clone();
                move |kernel| {
                    if kernel.installed_app(&app_id).is_ok() {
                        kernel
                            .uninstall(&app_id)
                            .map_err(|value| value.to_string())?;
                    }
                    Ok(())
                }
            })
            .await;
            if let Some(client) = activation_client {
                client.shutdown();
            }
            let reason = match rollback {
                Ok(()) => error,
                Err(rollback) => format!("{error}; activation rollback failed: {rollback}"),
            };
            return Err(reason);
        }
    };
    let grant_approvals = tauri::async_runtime::spawn_blocking(move || {
        let mut approvals = Vec::new();
        for group in grant_plans {
            approvals.extend(
                PreparedGrant::await_grouped_approvals(group).map_err(|error| error.to_string())?,
            );
        }
        Ok::<_, String>(approvals)
    })
    .await
    .map_err(|error| format!("consumer grant approval task failed: {error}"))??;

    let surface_ui = host.surface_ui.clone();
    let manager = host.app_manager.clone();
    let finish_app_id = app_id.clone();
    let result = with_kernel_blocking(host.clone(), move |kernel| {
        let mut manager = manager
            .lock()
            .map_err(|_| "app manager lock poisoned".to_string())?;
        let mut surface_ui = surface_ui
            .lock()
            .map_err(|_| "surface UI registry lock poisoned".to_string())?;
        manager
            .finish_kernel_activation(
                kernel,
                &mut surface_ui,
                &finish_app_id,
                continuation,
                grant_approvals,
            )
            .map_err(|error| error.reason)
    })
    .await;
    if let Err(error) = result {
        if let Some(client) = activation_client {
            client.shutdown();
        }
        return Err(error);
    }
    Ok(())
}

async fn prepare_journaled_activation(
    host: &Arc<Host>,
    journal: &UpdateJournal,
    revision_id: &str,
) -> Result<app_manager::PreparedActivation, String> {
    let preparation = host
        .app_manager
        .lock()
        .map_err(|_| "app manager lock poisoned".to_string())?
        .transition_activation_preparation(journal, revision_id, host.kernel_invoker.clone())?;
    tauri::async_runtime::spawn_blocking(move || preparation.prepare())
        .await
        .map_err(|error| format!("app activation preparation failed: {error}"))?
}

async fn rollback_journaled_transition(
    host: &Arc<Host>,
    journal: &mut UpdateJournal,
    activation_error: String,
) -> Result<(), String> {
    let previous_revision_id = if journal.phase == UpdatePhase::DataRollbackCommitted {
        journal
            .current_revision_id
            .clone()
            .ok_or_else(|| "rollback journal is missing the previous revision".to_string())?
    } else {
        host.app_manager
            .lock()
            .map_err(|_| "app manager lock poisoned".to_string())?
            .begin_journaled_rollback(journal)?
    };
    if !journal.enabled {
        host.app_manager
            .lock()
            .map_err(|_| "app manager lock poisoned".to_string())?
            .finish_journaled_rollback(journal, &previous_revision_id)?;
        return Err(format!(
            "update preparation failed and was rolled back to the previous revision: {activation_error}"
        ));
    }
    let rollback_result =
        match prepare_journaled_activation(host, journal, &previous_revision_id).await {
            Ok(prepared) => {
                activate_managed_app_checked(host.clone(), journal.app_id.clone(), prepared, false)
                    .await
            }
            Err(error) => Err(error),
        };
    match rollback_result {
        Ok(()) => {
            host.app_manager
                .lock()
                .map_err(|_| "app manager lock poisoned".to_string())?
                .finish_journaled_rollback(journal, &previous_revision_id)?;
            Err(format!(
                "update activation failed and was rolled back to the previous revision: {activation_error}"
            ))
        }
        Err(rollback_error) => Err(format!(
            "update activation failed ({activation_error}); rollback also failed ({rollback_error})"
        )),
    }
}

async fn continue_journaled_transition(
    host: &Arc<Host>,
    mut journal: UpdateJournal,
    deactivate: bool,
) -> Result<(), String> {
    if deactivate && journal.phase == UpdatePhase::Prepared {
        let manager = host.app_manager.clone();
        let surface_ui = host.surface_ui.clone();
        let (client, next_journal) = with_kernel_blocking(host.clone(), move |kernel| {
            let mut manager = manager
                .lock()
                .map_err(|_| "app manager lock poisoned".to_string())?;
            let mut surface_ui = surface_ui
                .lock()
                .map_err(|_| "surface UI registry lock poisoned".to_string())?;
            let client =
                manager.deactivate_journaled_transition(kernel, &mut surface_ui, &mut journal)?;
            Ok((client, journal))
        })
        .await?;
        journal = next_journal;
        if let Some(client) = client {
            client.shutdown();
        }
    }

    if journal.phase == UpdatePhase::Deactivated && journal.data_transition.is_some() {
        let preparation = host
            .app_manager
            .lock()
            .map_err(|_| "app manager lock poisoned".to_string())?
            .data_migration_preparation(&journal)?
            .ok_or_else(|| "app-data migration preparation is missing".to_string())?;
        let migration = tauri::async_runtime::spawn_blocking(move || preparation.execute())
            .await
            .map_err(|error| format!("app-data migration task failed: {error}"))?;
        let (source_digest, candidate_digest) = match migration {
            Ok(digests) => digests,
            Err(error) => return rollback_journaled_transition(host, &mut journal, error).await,
        };
        host.app_manager
            .lock()
            .map_err(|_| "app manager lock poisoned".to_string())?
            .mark_data_candidate_validated(&mut journal, source_digest, candidate_digest)?;
    }
    if journal.phase == UpdatePhase::DataCandidateValidated {
        host.app_manager
            .lock()
            .map_err(|_| "app manager lock poisoned".to_string())?
            .commit_data_candidate(&mut journal)?;
    }

    let backup_retention = host
        .config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?
        .get_host_config()
        .host
        .app_data_backup_retention;
    if !journal.enabled {
        return host
            .app_manager
            .lock()
            .map_err(|_| "app manager lock poisoned".to_string())?
            .commit_journaled_transition(&mut journal, backup_retention);
    }

    let target_revision_id = journal.target_revision.revision_id.clone();
    let target_result =
        match prepare_journaled_activation(host, &journal, &target_revision_id).await {
            Ok(prepared) => {
                activate_managed_app_checked(host.clone(), journal.app_id.clone(), prepared, false)
                    .await
            }
            Err(error) => Err(error),
        };
    match target_result {
        Ok(()) => host
            .app_manager
            .lock()
            .map_err(|_| "app manager lock poisoned".to_string())?
            .commit_journaled_transition(&mut journal, backup_retention),
        Err(error) => rollback_journaled_transition(host, &mut journal, error).await,
    }
}

async fn recover_managed_app_transition_phased(host: &Arc<Host>) -> Result<(), String> {
    let Some(mut journal) = host
        .app_manager
        .lock()
        .map_err(|_| "app manager lock poisoned".to_string())?
        .pending_update_journal()
    else {
        return Ok(());
    };
    match journal.phase {
        UpdatePhase::Prepared => continue_journaled_transition(host, journal, true).await,
        UpdatePhase::Deactivated => continue_journaled_transition(host, journal, false).await,
        UpdatePhase::DataCandidateValidated | UpdatePhase::DataCommitted => {
            continue_journaled_transition(host, journal, false).await
        }
        UpdatePhase::Activated => {
            let backup_retention = host
                .config
                .lock()
                .map_err(|_| "config lock poisoned".to_string())?
                .get_host_config()
                .host
                .app_data_backup_retention;
            host.app_manager
                .lock()
                .map_err(|_| "app manager lock poisoned".to_string())?
                .commit_journaled_transition(&mut journal, backup_retention)
        }
        UpdatePhase::RollingBack | UpdatePhase::DataRollbackCommitted => {
            rollback_journaled_transition(
                host,
                &mut journal,
                "interrupted target activation".into(),
            )
            .await
        }
        UpdatePhase::RolledBack | UpdatePhase::Committed => host
            .app_manager
            .lock()
            .map_err(|_| "app manager lock poisoned".to_string())?
            .clear_completed_journal(&journal),
    }
}

async fn issue_grant_phased(
    host: Arc<Host>,
    holder: AppId,
    request: GrantRequest,
) -> Result<(), String> {
    issue_grant_phased_result(host, holder, request)
        .await
        .map(|_| ())
}

async fn issue_grant_phased_result(
    host: Arc<Host>,
    holder: AppId,
    request: GrantRequest,
) -> Result<IssueResult, String> {
    identities::validate_grant(&host, &holder, &request)?;
    let prepared = with_kernel_blocking(host.clone(), move |kernel| {
        kernel
            .prepare_grant(&holder, request)
            .map_err(|error| error.to_string())
    })
    .await?;
    let approval = tauri::async_runtime::spawn_blocking(move || prepared.await_approval())
        .await
        .map_err(|error| format!("grant approval task failed: {error}"))?;
    with_kernel_blocking(host, move |kernel| {
        kernel
            .commit_grant(approval)
            .map_err(|error| error.to_string())
    })
    .await
}

/// Install the bundled startup apps. Called by the frontend once its trusted
/// chrome listeners are ready, because installation asks the user to confirm
/// each requested grant.
#[tauri::command]
async fn bootstrap_startup_apps(host: HostState<'_>) -> Result<(), String> {
    let owner = host.inner().clone();
    let attempt = host
        .startup
        .join(async move { initialize_startup_apps(HostState::direct(&owner)).await })?;
    Startup::result(attempt).await
}

async fn initialize_startup_apps(host: HostState<'_>) -> Result<(), String> {
    let _transition_guard = host.managed_app_transition.lock().await;
    if let Err(error) = recover_managed_app_transition_phased(host.inner()).await {
        return Err(format!("managed app transition recovery failed: {error}"));
    }
    let config_state = host.config.clone();
    let manager_state = host.app_manager.clone();
    let surface_ui_state = host.surface_ui.clone();
    let activation_preparations = manager_state
        .lock()
        .map_err(|_| "app manager lock poisoned".to_string())?
        .enabled_activation_preparations_with_invoker(&host.kernel_invoker);
    let prepared_activations = match tauri::async_runtime::spawn_blocking(move || {
        activation_preparations
            .into_iter()
            .map(|(id, preparation)| (id, preparation.and_then(|value| value.prepare())))
            .collect::<Vec<_>>()
    })
    .await
    {
        Ok(activations) => activations,
        Err(error) => {
            return Err(format!("managed app preparation failed: {error}"));
        }
    };
    let install_result = install_bundled_apps_phased(
        host.inner().clone(),
        config_state.clone(),
        host.inner().file_resources.clone(),
    )
    .await;
    let host_state = host.inner().clone();
    let bootstrap_host = host_state.clone();
    let result = async move {
        // Hydrate secrets first, then surface any bundled-install error.
        with_kernel_blocking(bootstrap_host.clone(), {
            let config_state = config_state.clone();
            move |kernel| {
                config_state
                    .lock()
                    .map_err(|_| "config lock poisoned".to_string())?
                    .bootstrap_secrets(kernel)
            }
        })
        .await?;
        install_result?;

        let (export_profiles, export_transitions) = {
            let config = config_state
                .lock()
                .map_err(|_| "config lock poisoned".to_string())?;
            let host_config = config.get_host_config();
            (host_config.mcp_exports, host_config.mcp_export_transitions)
        };
        let pending_export_profiles = export_profiles.clone();
        let pending_export_transitions = export_transitions.clone();
        let pending_exports = with_kernel_blocking(bootstrap_host.clone(), move |kernel| {
            for profile_id in mcp_export::stale_principal_ids(
                kernel,
                &pending_export_profiles,
                &pending_export_transitions,
            ) {
                mcp_export::uninstall_principal(kernel, &profile_id)?;
            }
            Ok::<_, String>(mcp_export::pending_principal_installs(
                kernel,
                &pending_export_profiles,
                &pending_export_transitions,
            ))
        })
        .await?;
        for (profile_id, profile) in pending_exports {
            let (manifest, handlers) = mcp_export::principal_install_parts(&profile_id, &profile);
            install_kernel_app_phased(
                bootstrap_host.clone(),
                manifest,
                handlers,
                GrantOrigin::McpExport,
            )
            .await?;
        }
        let completed_transitions: Vec<String> = export_transitions.keys().cloned().collect();
        if !completed_transitions.is_empty() {
            let mut config = config_state
                .lock()
                .map_err(|_| "config lock poisoned".to_string())?;
            for profile_id in completed_transitions {
                config.complete_mcp_export_transition(&profile_id)?;
            }
        }

        let cleanup_clients = {
            let manager = manager_state.clone();
            let surface_ui = surface_ui_state.clone();
            with_kernel_blocking(bootstrap_host.clone(), move |kernel| {
                let mut manager = manager
                    .lock()
                    .map_err(|_| "app manager lock poisoned".to_string())?;
                let mut surface_ui = surface_ui
                    .lock()
                    .map_err(|_| "surface UI registry lock poisoned".to_string())?;
                manager.reconcile_disabled(kernel, &mut surface_ui)
            })
            .await?
        };
        for client in cleanup_clients {
            client.shutdown();
        }
        let pending_uninstalls = manager_state
            .lock()
            .map_err(|_| "app manager lock poisoned".to_string())?
            .pending_uninstall_ids();
        for id in pending_uninstalls {
            remove_agent_identities(&bootstrap_host, &id).await?;
            let secret_names = manager_state
                .lock()
                .map_err(|_| "app manager lock poisoned".to_string())?
                .pending_uninstall_secret_names(&id);
            if !secret_names.is_empty() {
                let owner = AppId::new(&id);
                with_kernel_blocking(bootstrap_host.clone(), move |kernel| {
                    for name in secret_names {
                        kernel.clear_secret(&SecretRef {
                            owner: owner.clone(),
                            name: SecretName::new(name),
                        });
                    }
                    Ok(())
                })
                .await?;
            }
            let mut config = config_state
                .lock()
                .map_err(|_| "config lock poisoned".to_string())?;
            manager_state
                .lock()
                .map_err(|_| "app manager lock poisoned".to_string())?
                .finish_uninstall(&mut config, &id)?;
        }
        for (id, prepared) in prepared_activations {
            match prepared {
                Ok(prepared) => {
                    activate_managed_app(bootstrap_host.clone(), id.clone(), prepared, true)
                        .await?;
                }
                Err(reason) => {
                    manager_state
                        .lock()
                        .map_err(|_| "app manager lock poisoned".to_string())?
                        .record_failure(&id, reason);
                }
            }
        }
        Ok::<(), String>(())
    }
    .await;
    if result.is_ok()
        && host_state
            .config
            .lock()
            .map(|config| config.mcp_gateway_settings().enabled)
            .unwrap_or(false)
    {
        if let Err(error) = start_gateway_for_host(&host_state) {
            eprintln!("MCP gateway failed to start at bootstrap: {error}");
        }
    }
    if result.is_ok() {
        identities::rebind(host_state.clone()).await?;
        start_file_resource_watcher(HostState::direct(&host_state))?;
        routines::start(&host_state)?;
        let wanted = std::mem::take(
            &mut *host_state
                .deferred_grants
                .lock()
                .map_err(|_| "deferred permission lock poisoned".to_string())?,
        );
        startup_grants::ask_later(host_state.clone(), wanted);
    }
    result
}

#[tauri::command]
async fn list_routines(host: HostState<'_>) -> Result<Vec<routines::Routine>, String> {
    let host = host.inner().clone();
    routines::blocking(move || routines::list(&host)).await
}

#[tauri::command]
async fn create_routine(host: HostState<'_>, request: routines::RoutineSpec) -> Result<(), String> {
    routines::create(host.inner().clone(), request).await
}

#[tauri::command]
async fn update_routine(
    host: HostState<'_>,
    id: String,
    request: routines::RoutineSpec,
) -> Result<(), String> {
    routines::update(host.inner().clone(), id, request).await
}

#[tauri::command]
async fn delete_routine(host: HostState<'_>, id: String) -> Result<(), String> {
    let host = host.inner().clone();
    routines::blocking(move || routines::delete(&host, &id)).await
}

#[tauri::command]
async fn preview_routine(
    host: HostState<'_>,
    request: routines::RoutineSpec,
) -> Result<routines::Preview, String> {
    routines::preview(host.inner().clone(), request).await
}

#[tauri::command]
async fn set_routine_paused(host: HostState<'_>, id: String, paused: bool) -> Result<(), String> {
    let host = host.inner().clone();
    routines::blocking(move || routines::pause(&host, &id, paused)).await
}

#[tauri::command]
async fn test_routine(host: HostState<'_>, id: String) -> Result<(), String> {
    let host = host.inner().clone();
    routines::blocking(move || routines::test(&host, &id)).await
}

#[tauri::command]
async fn list_routine_approvals(host: HostState<'_>) -> Result<Vec<routines::Pending>, String> {
    let host = host.inner().clone();
    routines::blocking(move || routines::approvals(&host)).await
}

#[tauri::command]
async fn resolve_routine_approval(
    host: HostState<'_>,
    run_id: RunId,
    approved: bool,
) -> Result<(), String> {
    let host = host.inner().clone();
    routines::blocking(move || routines::resolve(&host, run_id, approved)).await
}

#[tauri::command]
async fn attach_chat_artifact(
    host: HostState<'_>,
    thread_id: String,
    artifact_id: app_host_kernel::ids::ArtifactId,
    title: String,
) -> Result<AttachChatArtifactResult, String> {
    let (artifact, source_app) = with_kernel_blocking(host.inner().clone(), move |kernel| {
        let artifact = kernel
            .artifacts()
            .find(|artifact| artifact.artifact_id == artifact_id)
            .cloned()
            .ok_or_else(|| format!("unknown artifact: {artifact_id}"))?;
        if artifact.purge.is_some() {
            return Err("The artifact content has been purged".into());
        }
        let source_app = kernel
            .installed_app(&artifact.provenance.produced_by)
            .map(|app| (app.manifest.version.clone(), app.content_hash.clone()))
            .map_err(|error| error.to_string())?;
        Ok((artifact, source_app))
    })
    .await?;
    if artifact.data_class == app_host_kernel::primitives::artifact::ArtifactDataClass::LocalOnly {
        egress::check_attachment(host.inner(), &thread_id).await?;
    }
    let content_digest = format!(
        "{:x}",
        Sha256::digest(
            serde_json::to_vec(&artifact.content)
                .map_err(|error| error.to_string())?
                .as_slice()
        )
    );
    let contribution = crate::chat_store::ChatContribution {
        source_app_id: artifact.provenance.produced_by.to_string(),
        source_app_version: source_app.0,
        source_contract: 1,
        item_id: artifact.artifact_id.to_string(),
        revision: 1,
        digest: content_digest,
        completeness: crate::chat_store::ChatContributionCompleteness::Complete,
        lifecycle: crate::chat_store::ChatContributionLifecycle::Accepted,
        kind: crate::chat_store::ChatContributionKind::ArtifactRef,
        title,
        body: serde_json::json!({"artifact_id": artifact.artifact_id, "provenance": artifact.provenance, "source_app_digest": source_app.1}),
        created_at: chrono::Utc::now().to_rfc3339(),
        updated_at: chrono::Utc::now().to_rfc3339(),
    };
    let thread = {
        let mut store = host
            .chat_store
            .lock()
            .map_err(|_| "chat store lock poisoned".to_string())?;
        store.upsert_contribution(&thread_id, contribution.clone())?
    };
    publish_chat_thread_change(
        host.inner(),
        thread.resource_id.clone(),
        thread.revision,
        AppDataChangeKind::Updated,
    )
    .await;
    Ok(AttachChatArtifactResult {
        thread,
        contribution,
    })
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct McpGatewayStatus {
    running: bool,
    local_address: Option<String>,
}

fn gateway_context(host: &Arc<Host>) -> GatewayContext {
    let pending = host.pending.clone();
    GatewayContext {
        kernel: host.kernel.clone(),
        config: host.config.clone(),
        auth: Arc::new(BearerProfileAuth::new(host.config.clone())),
        // Share the Host-owned audit log so recent activity outlives one
        // gateway session and is visible to the Settings UI.
        audit: host.mcp_audit.clone(),
        cancel_pending_approvals: Arc::new(move || {
            pending.deny_app_id_prefix("mcp-export/");
        }),
    }
}

fn start_gateway_for_host(host: &Arc<Host>) -> Result<McpGatewayStatus, String> {
    let settings = host
        .config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?
        .mcp_gateway_settings();
    let mut gateway = host
        .mcp_gateway
        .lock()
        .map_err(|_| "MCP gateway lock poisoned".to_string())?;
    if gateway.is_none() {
        *gateway = Some(mcp_gateway::start_gateway(
            &settings.bind_address,
            gateway_context(host),
        )?);
    }
    Ok(McpGatewayStatus {
        running: true,
        local_address: gateway
            .as_ref()
            .map(|gateway| gateway.local_addr().to_string()),
    })
}

#[tauri::command]
fn list_mcp_export_profiles(host: HostState<'_>) -> Result<Vec<McpExportProfileView>, String> {
    host.config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())
        .map(|config| config.list_mcp_export_profiles())
}

#[tauri::command]
async fn upsert_mcp_export_profile(
    host: HostState<'_>,
    profile: McpExportProfileView,
) -> Result<McpExportProfileView, String> {
    // Serialize against enable/disable/delete. Those hold this guard across a
    // trusted-chrome approval — up to five minutes — while acting on a profile
    // snapshot taken before the wait. An edit slipping in during that window
    // let the pending install commit the stale snapshot, leaving the installed
    // principal's grants permanently disagreeing with the saved profile.
    let _transition_guard = host.mcp_export_transition.lock().await;
    let saved = host
        .config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?
        .mcp_export_profile(&profile.id);
    // Saving what is already saved changes nothing, whether or not it is live.
    if saved.as_ref() == Some(&profile.profile) {
        return Ok(profile);
    }
    let profile_id = profile.id.clone();
    let next = profile.profile.clone();
    let installed = with_kernel_blocking(host.inner().clone(), move |kernel| {
        let installed = mcp_export::is_principal_installed(kernel, &profile_id);
        if !installed {
            mcp_export::check_profile_change(kernel, saved.as_ref(), &next)?;
        }
        Ok(installed)
    })
    .await?;
    if installed {
        return Err("Disable this sharing profile before changing it.".into());
    }
    host.config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?
        .upsert_mcp_export_profile(profile)
}

#[tauri::command]
async fn list_mcp_shareable_capabilities(
    host: HostState<'_>,
) -> Result<Vec<config::McpExportedCapability>, String> {
    with_kernel_blocking(host.inner().clone(), |kernel| {
        Ok(mcp_export::shareable_capabilities(kernel))
    })
    .await
}

#[tauri::command]
async fn set_mcp_export_enabled(
    host: HostState<'_>,
    profile_id: String,
    enabled: bool,
) -> Result<(), String> {
    let _transition_guard = host.mcp_export_transition.lock().await;
    let profile = host
        .config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?
        .mcp_export_profile(&profile_id)
        .ok_or_else(|| format!("unknown MCP export profile: {profile_id}"))?;
    host.config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?
        .begin_mcp_export_transition(&profile_id, enabled)?;

    let transition_result = if enabled {
        let installed_profile_id = profile_id.clone();
        let already_installed = with_kernel_blocking(host.inner().clone(), move |kernel| {
            Ok(mcp_export::is_principal_installed(
                kernel,
                &installed_profile_id,
            ))
        })
        .await?;
        if already_installed {
            Ok(())
        } else {
            let (manifest, handlers) = mcp_export::principal_install_parts(&profile_id, &profile);
            install_kernel_app_phased(
                host.inner().clone(),
                manifest,
                handlers,
                GrantOrigin::McpExport,
            )
            .await
        }
    } else {
        let uninstall_id = profile_id.clone();
        with_kernel_blocking(host.inner().clone(), move |kernel| {
            if mcp_export::is_principal_installed(kernel, &uninstall_id) {
                mcp_export::uninstall_principal(kernel, &uninstall_id)?;
            }
            Ok(())
        })
        .await
    };
    transition_result?;
    host.config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?
        .complete_mcp_export_transition(&profile_id)
}

#[tauri::command]
async fn delete_mcp_export_profile(host: HostState<'_>, profile_id: String) -> Result<(), String> {
    let _transition_guard = host.mcp_export_transition.lock().await;
    host.config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?
        .begin_mcp_export_transition(&profile_id, false)?;
    let uninstall_id = profile_id.clone();
    with_kernel_blocking(host.inner().clone(), move |kernel| {
        if mcp_export::is_principal_installed(kernel, &uninstall_id) {
            mcp_export::uninstall_principal(kernel, &uninstall_id)?;
        }
        Ok(())
    })
    .await?;
    host.config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?
        .delete_mcp_export_profile(&profile_id)
}

#[tauri::command]
fn rotate_mcp_export_token(host: HostState<'_>, profile_id: String) -> Result<String, String> {
    host.config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?
        .rotate_mcp_export_token(&profile_id)
}

#[tauri::command]
fn has_mcp_export_token(host: HostState<'_>, profile_id: String) -> Result<bool, String> {
    host.config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())
        .map(|config| config.has_mcp_export_token(&profile_id))
}

#[tauri::command]
fn revoke_mcp_export_token(host: HostState<'_>, profile_id: String) -> Result<(), String> {
    host.config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?
        .revoke_mcp_export_token(&profile_id)
}

#[tauri::command]
fn start_mcp_gateway(host: HostState<'_>) -> Result<McpGatewayStatus, String> {
    start_gateway_for_host(host.inner())
}

#[tauri::command]
fn stop_mcp_gateway(host: HostState<'_>) -> Result<(), String> {
    if let Some(gateway) = host
        .mcp_gateway
        .lock()
        .map_err(|_| "MCP gateway lock poisoned".to_string())?
        .take()
    {
        gateway.stop();
    }
    Ok(())
}

#[tauri::command]
fn mcp_gateway_status(host: HostState<'_>) -> Result<McpGatewayStatus, String> {
    let gateway = host
        .mcp_gateway
        .lock()
        .map_err(|_| "MCP gateway lock poisoned".to_string())?;
    Ok(McpGatewayStatus {
        running: gateway.is_some(),
        local_address: gateway
            .as_ref()
            .map(|gateway| gateway.local_addr().to_string()),
    })
}

/// Recent MCP-gateway audit events (newest last): remote calls and their
/// outcomes, auth failures, session and origin rejections. Session-scoped and
/// in-memory — enough to answer "what did a remote client just do?".
#[tauri::command]
fn mcp_export_recent_activity(host: HostState<'_>) -> Vec<serde_json::Value> {
    host.mcp_audit.recent()
}

#[tauri::command]
fn get_host_config(host: HostState<'_>) -> Result<HostConfig, String> {
    host.config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())
        .map(|config| config.get_host_config())
}

#[tauri::command]
fn get_config_storage_info(host: HostState<'_>) -> Result<ConfigStorageInfo, String> {
    Ok(ConfigStorageInfo {
        config_path: host.paths.config_path().display().to_string(),
        secrets_path: host.paths.secrets_index_path().display().to_string(),
        chat_store_path: host.paths.chat_store_path().display().to_string(),
        file_resource_registry_path: host
            .paths
            .file_resource_registry_path()
            .display()
            .to_string(),
        profile_registry_path: host.paths.profile_registry_path().display().to_string(),
    })
}

#[tauri::command]
fn request_system_reset<R: Runtime>(
    host: HostState<'_>,
    app: tauri::AppHandle<R>,
    confirmation: String,
) -> Result<SystemResetRequestResult, String> {
    system_reset::stage(&host.paths, &confirmation)?;
    std::thread::spawn(move || {
        // Let the successful IPC response reach the webview before shutdown.
        std::thread::sleep(std::time::Duration::from_millis(250));
        app.request_restart();
    });
    Ok(SystemResetRequestResult {
        restart_required: false,
    })
}

#[tauri::command]
fn get_system_reset_status(host: HostState<'_>) -> Result<system_reset::SystemResetStatus, String> {
    system_reset::status(&host.paths, &host.completed_reset)
}

#[tauri::command]
fn cancel_system_reset(host: HostState<'_>) -> Result<(), String> {
    system_reset::cancel(&host.paths)
}

#[tauri::command]
fn dismiss_system_reset_notice(host: HostState<'_>) {
    host.completed_reset.dismiss();
}

#[tauri::command]
async fn export_portable_profile(
    host: HostState<'_>,
    destination: String,
    replace_existing: Option<bool>,
) -> Result<portable::PortableExportResult, String> {
    let paths = host.paths.clone();
    let replace = replace_existing.unwrap_or(false);
    tauri::async_runtime::spawn_blocking(move || {
        portable::export(&paths, Path::new(&destination), replace)
    })
    .await
    .map_err(|error| format!("portable export task failed: {error}"))?
}

#[tauri::command]
async fn import_portable_profile<R: Runtime>(
    host: HostState<'_>,
    app: tauri::AppHandle<R>,
    archive_path: String,
    target: portable::PortableImportTarget,
) -> Result<portable::PortableImportResult, String> {
    let paths = host.paths.clone();
    let profiles = host.profiles.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let mut profiles = profiles
            .lock()
            .map_err(|_| "profile registry lock poisoned".to_string())?;
        portable::import(&paths, &mut profiles, Path::new(&archive_path), target)
    })
    .await
    .map_err(|error| format!("portable import task failed: {error}"))??;
    if result.restart_required {
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(250));
            app.request_restart();
        });
    }
    Ok(result)
}

#[tauri::command]
fn get_portable_recovery_status(
    host: HostState<'_>,
) -> Result<Option<portable::RecoveryStatus>, String> {
    portable::recovery_status(host.paths.root())
}

#[tauri::command]
fn get_active_kestral_profile(host: HostState<'_>) -> Result<ProfileView, String> {
    let ProfileIdentity {
        profile_id,
        display_name,
        slug,
        root,
        created_at,
        source,
    } = host.paths.profile_identity().clone();
    let launch = host.paths.launch_instructions();
    let selected_for_next_launch = host
        .profiles
        .lock()
        .map_err(|_| "profile registry lock poisoned".to_string())?
        .selected_next_launch_profile_id()
        == profile_id;
    Ok(ProfileView {
        profile: ProfileRecord {
            profile_id,
            display_name,
            slug,
            root,
            created_at,
        },
        current_runtime: true,
        selected_for_next_launch,
        source,
        launch_args: launch.launch_args,
        restart_instructions: launch.restart_instructions,
    })
}

#[tauri::command]
fn list_kestral_profiles(host: HostState<'_>) -> Result<Vec<ProfileView>, String> {
    host.profiles
        .lock()
        .map_err(|_| "profile registry lock poisoned".to_string())?
        .list_profiles(host.paths.profile_id())
}

#[tauri::command]
fn create_kestral_profile(
    host: HostState<'_>,
    request: CreateKestralProfileRequest,
) -> Result<ProfileView, String> {
    host.profiles
        .lock()
        .map_err(|_| "profile registry lock poisoned".to_string())?
        .create_clean_profile(request.display_name, request.slug)
}

#[tauri::command]
fn delete_kestral_profile(host: HostState<'_>, profile_id: String) -> Result<(), String> {
    host.profiles
        .lock()
        .map_err(|_| "profile registry lock poisoned".to_string())?
        .delete_profile(&profile_id, host.paths.profile_id())
}

#[tauri::command]
async fn update_host_config(
    host: HostState<'_>,
    patch: app_host_kernel::JsonObject,
) -> Result<HostConfig, String> {
    let config = host.config.clone();
    with_provider_change(host.inner().clone(), true, move |kernel| {
        let mut config = config
            .lock()
            .map_err(|_| "config lock poisoned".to_string())?;
        let updated = config.update_host_config(patch)?;
        config.refresh_active_llm_secret(kernel);
        Ok(updated)
    })
    .await
}

#[tauri::command]
fn get_app_config(
    host: HostState<'_>,
    app_id: AppId,
) -> Result<app_host_kernel::JsonObject, String> {
    host.config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())
        .map(|config| config.get_app_config(app_id.as_str()))
}

#[tauri::command]
async fn update_app_config(
    host: HostState<'_>,
    app_id: AppId,
    config: app_host_kernel::JsonObject,
) -> Result<app_host_kernel::JsonObject, String> {
    let _transition_guard = host.managed_app_transition.lock().await;
    let app_id_for_lookup = app_id.clone();
    let manifest = with_kernel_blocking(host.inner().clone(), move |kernel| {
        kernel
            .installed_apps()
            .find(|app| app.manifest.app_id == app_id_for_lookup)
            .map(|app| app.manifest.clone())
            .ok_or_else(|| format!("unknown app: {app_id_for_lookup}"))
    })
    .await?;
    host.config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?
        .update_app_config(app_id.as_str(), &manifest, config)
}

#[tauri::command]
async fn compare_and_update_app_config(
    host: HostState<'_>,
    app_id: AppId,
    expected_config: app_host_kernel::JsonObject,
    config: app_host_kernel::JsonObject,
) -> Result<CompareAppConfigResult, String> {
    let _transition_guard = host.managed_app_transition.lock().await;
    let app_id_for_lookup = app_id.clone();
    let manifest = with_kernel_blocking(host.inner().clone(), move |kernel| {
        kernel
            .installed_apps()
            .find(|app| app.manifest.app_id == app_id_for_lookup)
            .map(|app| app.manifest.clone())
            .ok_or_else(|| format!("unknown app: {app_id_for_lookup}"))
    })
    .await?;
    host.config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?
        .compare_and_update_app_config(app_id.as_str(), &manifest, expected_config, config)
}

async fn require_secret_owner(host: &Arc<Host>, owner: &AppId) -> Result<(), String> {
    let owner_for_kernel = owner.clone();
    let installed = with_kernel_blocking(host.clone(), move |kernel| {
        Ok(kernel.installed_app(&owner_for_kernel).is_ok())
    })
    .await?;
    if installed {
        return Ok(());
    }
    let managed = host
        .app_manager
        .lock()
        .map_err(|_| "app manager lock poisoned".to_string())?
        .records()
        .any(|record| record.id == owner.as_str() && !record.uninstalling);
    if managed {
        Ok(())
    } else {
        Err(format!("unknown app: {owner}"))
    }
}

type ThreadModelSelection = (
    Option<config::LlmProfileRuntime>,
    String,
    Option<chat_model_profiles::ChatModelProfilePrompt>,
);

/// The model an unbound thread uses next: its model profile while that is
/// still current, otherwise the default provider.
pub(crate) async fn thread_model_selection(
    host: &Arc<Host>,
    model_profile_receipt: Option<chat_model_profiles::ChatModelProfileReceipt>,
) -> Result<ThreadModelSelection, String> {
    let source_app_version = if let Some(receipt) = &model_profile_receipt {
        let source_app_id = receipt.source_app_id.clone();
        with_kernel_blocking(host.clone(), move |kernel| {
            Ok(
                crate::chat_model_profiles::model_profile_source(kernel, &source_app_id)
                    .ok()
                    .map(|app| app.manifest.version.clone()),
            )
        })
        .await?
    } else {
        None
    };
    let config = host
        .config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?;
    let selected = match (&model_profile_receipt, source_app_version.as_deref()) {
        (Some(receipt), Some(version))
            if crate::chat_model_profiles::profile_is_current(
                &config.get_app_config(&receipt.source_app_id),
                &receipt.source_app_id,
                version,
                receipt,
            )? =>
        {
            config
                .selectable_chat_llm_profile(&receipt.connector_id)
                .ok()
                .map(|profile| (Some(profile), receipt.model.clone(), receipt.prompt.clone()))
        }
        _ => None,
    };
    if let Some(selected) = selected {
        return Ok(selected);
    }
    let profile = config.current_llm_profile()?;
    let model = profile
        .as_ref()
        .map(|profile| profile.default_model.clone())
        .unwrap_or_default();
    Ok((profile, model, None))
}

#[tauri::command]
async fn get_chat_prompt_preview(
    host: HostState<'_>,
    candidate_config: Option<app_host_kernel::JsonObject>,
    thread_id: Option<String>,
) -> Result<ChatPromptPreview, String> {
    let (model_profile_receipt, identity_id) = match thread_id {
        Some(thread_id) => {
            let thread = host
                .chat_store
                .lock()
                .map_err(|_| "chat store lock poisoned".to_string())?
                .get_thread(&thread_id)?;
            (thread.model_profile_receipt, thread.identity_id)
        }
        None => (None, None),
    };
    // A bound thread sends its identity's pinned model and instructions.
    let identity = identity_id
        .map(|id| identities::get(host.inner(), &id))
        .transpose()?;
    let (llm_profile, model_id, selected_prompt) = if let Some(identity) = &identity {
        let profile = host
            .config
            .lock()
            .map_err(|_| "config lock poisoned".to_string())?
            .llm_profile(&identity.spec.profile_id)?;
        let model = profile.default_model.clone();
        (Some(profile), model, None)
    } else {
        thread_model_selection(host.inner(), model_profile_receipt).await?
    };
    let config = if let Some(candidate_config) = candidate_config {
        let manifest = with_kernel_blocking(host.inner().clone(), |kernel| {
            kernel
                .installed_app(&chat_app::chat_app_id())
                .map(|installed| installed.manifest.clone())
                .map_err(|error| error.to_string())
        })
        .await?;
        let parsed = serde_json::from_value::<serde_json::Value>(serde_json::Value::Object(
            candidate_config,
        ))
        .map_err(|error| format!("invalid candidate chat config: {error}"))?;
        let object = parsed
            .as_object()
            .cloned()
            .ok_or_else(|| "candidate config must be object".to_string())?;
        let validated = host
            .config
            .lock()
            .map_err(|_| "config lock poisoned".to_string())?
            .validate_candidate_app_config("chat", &manifest, object)?;
        validated
    } else {
        host.config
            .lock()
            .map_err(|_| "config lock poisoned".to_string())?
            .get_app_config("chat")
    };
    let runtime = chat_app::ChatPromptRuntimeInput {
        host_version: crate::package::HOST_VERSION.into(),
        mode: String::new(),
        model_id,
        connector_kind: llm_profile
            .as_ref()
            .map(|profile| profile.kind.as_str().to_string())
            .unwrap_or_default(),
        connector_id: llm_profile
            .as_ref()
            .map(|profile| profile.connector_id.clone())
            .unwrap_or_default(),
        profile_id: llm_profile
            .as_ref()
            .map(|profile| {
                profile
                    .connector_id
                    .split_once('/')
                    .map(|(_, profile)| profile)
                    .unwrap_or(&profile.connector_id)
                    .to_string()
            })
            .unwrap_or_default(),
    };
    with_kernel_blocking(host.inner().clone(), move |kernel| {
        chat_app::current_prompt_preview_for(
            kernel,
            &config,
            &runtime,
            selected_prompt.as_ref(),
            identity.as_ref(),
        )
    })
    .await
}

#[tauri::command]
async fn list_chat_profiles(
    host: HostState<'_>,
) -> Result<Vec<crate::chat_store::ChatProfileView>, String> {
    with_kernel_blocking(host.inner().clone(), |kernel| {
        Ok(chat_app::list_available_profiles(kernel))
    })
    .await
}

#[tauri::command]
async fn list_chat_model_profiles(
    host: HostState<'_>,
) -> Result<Vec<crate::chat_model_profiles::ChatModelProfileView>, String> {
    let (sources, granted_tools) = with_kernel_blocking(host.inner().clone(), |kernel| {
        let sources = crate::chat_model_profiles::model_profile_sources(kernel)
            .into_iter()
            .map(|app| crate::chat_model_profiles::ModelProfileSource {
                app_id: app.manifest.app_id.to_string(),
                display_name: app.manifest.display_name.clone(),
                version: app.manifest.version.clone(),
            })
            .collect::<Vec<_>>();
        let granted_tools = kernel
            .available_capabilities_for(&chat_app::chat_app_id())
            .map_err(|error| error.to_string())?
            .into_iter()
            .filter(|view| {
                view.capability.as_str() != "llm.generate"
                    && view.capability.as_str() != chat_app::CHAT_AGENT_ENGINE_CONTRACT
            })
            .map(|view| format!("{}/{}", view.provider_app_id, view.capability))
            .collect::<std::collections::BTreeSet<_>>();
        Ok((sources, granted_tools))
    })
    .await?;
    if sources.is_empty() {
        return Ok(Vec::new());
    }
    let (source_configs, configured_connectors, selectable_connectors, current_chat_config) = {
        let config = host
            .config
            .lock()
            .map_err(|_| "config lock poisoned".to_string())?;
        let source_configs = sources
            .iter()
            .map(|source| (source.app_id.clone(), config.get_app_config(&source.app_id)))
            .collect::<std::collections::BTreeMap<_, _>>();
        let configured_connectors = config
            .get_host_config()
            .connectors
            .into_keys()
            .collect::<std::collections::BTreeSet<_>>();
        let selectable_connectors = configured_connectors
            .iter()
            .filter(|connector_id| config.selectable_chat_llm_profile(connector_id).is_ok())
            .cloned()
            .collect::<std::collections::BTreeSet<_>>();
        (
            source_configs,
            configured_connectors,
            selectable_connectors,
            config.get_app_config("chat"),
        )
    };
    let runtime = chat_app::ChatPromptRuntimeInput {
        host_version: crate::package::HOST_VERSION.into(),
        mode: String::new(),
        model_id: String::new(),
        connector_kind: String::new(),
        connector_id: String::new(),
        profile_id: String::new(),
    };
    let current_prompt_layers = with_kernel_blocking(host.inner().clone(), move |kernel| {
        chat_app::current_prompt_preview(kernel, &current_chat_config, &runtime).map(|preview| {
            preview
                .layers
                .into_iter()
                .filter(|layer| layer.included)
                .map(|layer| layer.id)
                .collect::<std::collections::BTreeSet<_>>()
        })
    })
    .await?;
    let mut views = Vec::new();
    for source in sources {
        let source_config = source_configs
            .get(&source.app_id)
            .expect("source config was collected for every model profile app");
        views.extend(crate::chat_model_profiles::profile_views(
            source_config,
            &source,
            &granted_tools,
            &configured_connectors,
            &selectable_connectors,
            &current_prompt_layers,
        )?);
    }
    Ok(views)
}

#[tauri::command]
async fn list_chat_agent_engines(
    host: HostState<'_>,
) -> Result<Vec<crate::chat_store::ChatAgentEngineView>, String> {
    with_kernel_blocking(host.inner().clone(), |kernel| {
        chat_app::list_chat_agent_engines(kernel)
    })
    .await
}

#[tauri::command]
async fn set_chat_agent_engine(
    host: HostState<'_>,
    thread_id: String,
    app_id: Option<String>,
) -> Result<crate::chat_store::ChatThread, String> {
    let receipt = if let Some(app_id) = app_id.as_deref() {
        let selected_app_id = app_id.to_string();
        Some(
            with_kernel_blocking(host.inner().clone(), move |kernel| {
                chat_app::resolve_chat_agent_engine_selection(kernel, &selected_app_id)
            })
            .await?,
        )
    } else {
        None
    };
    let updated = {
        let mut store = host
            .chat_store
            .lock()
            .map_err(|_| "chat store lock poisoned".to_string())?;
        if let Some(app_id) = app_id {
            store.set_chat_agent_engine(&thread_id, Some(app_id), receipt, None)?
        } else {
            store.set_chat_agent_engine(&thread_id, None, None, None)?
        }
    };
    let resource_id = updated.resource_id.clone();
    publish_chat_thread_change(
        host.inner(),
        resource_id,
        updated.revision,
        AppDataChangeKind::Updated,
    )
    .await;
    Ok(updated)
}

#[tauri::command]
async fn set_chat_model_profile(
    host: HostState<'_>,
    thread_id: String,
    profile_ref: Option<String>,
) -> Result<crate::chat_store::ChatThread, String> {
    let receipt = if let Some(profile_ref) = profile_ref.as_deref() {
        let (source_app_id, profile_id) = profile_ref
            .split_once('/')
            .ok_or_else(|| format!("invalid model profile reference: {profile_ref}"))?;
        let source_app_id_for_lookup = source_app_id.to_string();
        let source_app_version = with_kernel_blocking(host.inner().clone(), move |kernel| {
            crate::chat_model_profiles::model_profile_source(kernel, &source_app_id_for_lookup)
                .map(|app| app.manifest.version.clone())
        })
        .await?;
        let config = host
            .config
            .lock()
            .map_err(|_| "config lock poisoned".to_string())?;
        let app_config = config.get_app_config(source_app_id);
        let receipt = crate::chat_model_profiles::resolve_profile(
            &app_config,
            profile_id,
            source_app_id,
            &source_app_version,
        )?;
        config.selectable_chat_llm_profile(&receipt.connector_id)?;
        Some(receipt)
    } else {
        None
    };
    let thread = {
        let mut store = host
            .chat_store
            .lock()
            .map_err(|_| "chat store lock poisoned".to_string())?;
        store.set_model_profile(&thread_id, profile_ref, receipt)?
    };
    let resource_id = thread.resource_id.clone();
    publish_chat_thread_change(
        host.inner(),
        resource_id,
        thread.revision,
        AppDataChangeKind::Updated,
    )
    .await;
    Ok(thread)
}

pub(crate) async fn publish_chat_thread_change(
    host: &Arc<Host>,
    resource_id: String,
    revision: u64,
    change_kind: AppDataChangeKind,
) {
    let result = with_kernel_blocking(host.clone(), move |kernel| {
        kernel
            .publish_app_data_change(
                &chat_app::chat_app_id(),
                &resource_id,
                revision,
                change_kind,
            )
            .map_err(|error| error.to_string())
    })
    .await;
    if let Err(error) = result {
        eprintln!("failed to publish chat data change: {error}");
    }
}

#[tauri::command]
async fn set_chat_thread_profile(
    host: HostState<'_>,
    thread_id: String,
    app_id: String,
    profile_name: String,
) -> Result<crate::chat_store::ChatThread, String> {
    let receipt_app_id = app_id.clone();
    let receipt_profile_name = profile_name.clone();
    let receipt = with_kernel_blocking(host.inner().clone(), move |kernel| {
        let (app, profile) =
            chat_app::resolve_live_profile(kernel, &receipt_app_id, &receipt_profile_name)?;
        let reviewed_skill_digests = profile
            .instruction_skill_refs
            .iter()
            .map(|skill| {
                let instructions = app
                    .manifest
                    .skills
                    .iter()
                    .find(|decl| decl.name == *skill)
                    .ok_or_else(|| {
                        format!("unknown assistant profile skill: {receipt_app_id}/{skill}")
                    })?
                    .instructions
                    .clone();
                Ok(chat_app::hash_skill(&instructions))
            })
            .collect::<Result<Vec<_>, String>>()?;
        let digest = chat_app::profile_digest_for(&app.manifest, profile, &reviewed_skill_digests)?;
        Ok(crate::chat_store::ChatProfileReceipt {
            app_id: receipt_app_id.clone(),
            profile_name: profile.profile_name.clone(),
            version: app.manifest.version.clone(),
            digest,
            reviewed_skill_digests,
            capability_refs: profile
                .suggested_capability_refs
                .iter()
                .map(|capability| format!("{}/{}", capability.provider, capability.capability))
                .collect(),
            engine_contract: profile.suggested_agent_engine_contract.clone(),
            status: "available".into(),
        })
    })
    .await?;
    let thread = {
        let mut store = host
            .chat_store
            .lock()
            .map_err(|_| "chat store lock poisoned".to_string())?;
        store.set_assistant_profile(
            &thread_id,
            Some(format!("{app_id}/{profile_name}")),
            Some(receipt),
        )?
    };
    let resource_id = thread.resource_id.clone();
    publish_chat_thread_change(
        host.inner(),
        resource_id,
        thread.revision,
        AppDataChangeKind::Updated,
    )
    .await;
    Ok(thread)
}

#[tauri::command]
async fn remove_chat_contribution(
    host: HostState<'_>,
    thread_id: String,
    source_app_id: String,
    kind: crate::chat_store::ChatContributionKind,
    item_id: String,
) -> Result<crate::chat_store::ChatThread, String> {
    let thread = {
        let mut store = host
            .chat_store
            .lock()
            .map_err(|_| "chat store lock poisoned".to_string())?;
        store.remove_contribution(
            &thread_id,
            &crate::chat_store::ContributionIdentity {
                source_app_id,
                kind,
                item_id,
            },
        )?
    };
    publish_chat_thread_change(
        host.inner(),
        thread.resource_id.clone(),
        thread.revision,
        AppDataChangeKind::Updated,
    )
    .await;
    Ok(thread)
}

#[tauri::command]
fn list_connector_configs(host: HostState<'_>) -> Result<Vec<ConnectorConfigView>, String> {
    host.config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())
        .map(|config| config.list_connector_configs())
}

#[tauri::command]
async fn upsert_connector_config(
    host: HostState<'_>,
    connector: ConnectorConfigView,
    acknowledge_data_egress: bool,
) -> Result<ConnectorConfigView, String> {
    let config = host.config.clone();
    with_provider_change(host.inner().clone(), true, move |kernel| {
        let mut config = config
            .lock()
            .map_err(|_| "config lock poisoned".to_string())?;
        // A previously local profile must never transfer its exact grants to
        // a different endpoint. Require explicit removal and re-authorization.
        if let Some(old) = config.list_connector_configs().iter().find(|c| c.id == connector.id) {
            if (old.kind != connector.kind || old.base_url != connector.base_url)
                && kernel.installed_apps().any(|app| kernel.grants_for(&app.manifest.app_id).iter().any(|grant|
                    grant.scope.provider() == &llm_provider::llm_provider_app_id()
                    && matches!(&grant.data_scope, DataScope::Resources { resource_ids }
                        if resource_ids.contains(&llm_provider::llm_profile_resource_id(&connector.id))))) {
                return Err("Revoke exact profile permissions before changing the provider endpoint.".into());
            }
        }
        let connector = if acknowledge_data_egress {
            config.upsert_connector_config_with_egress_acknowledgement(connector)?
        } else {
            config.upsert_connector_config(connector)?
        };
        config.refresh_active_llm_secret(kernel);
        egress::refresh(kernel, &config);
        Ok(connector)
    })
    .await
}

#[tauri::command]
async fn delete_connector_config(host: HostState<'_>, connector_id: String) -> Result<(), String> {
    let config = host.config.clone();
    with_provider_change(host.inner().clone(), true, move |kernel| {
        let mut config = config
            .lock()
            .map_err(|_| "config lock poisoned".to_string())?;
        kernel
            .revoke_grants_for_resource(&llm_provider::llm_profile_resource_id(&connector_id))
            .map_err(|error| error.to_string())?;
        config.delete_connector_config(&connector_id)?;
        HostConfigService::clear_llm_profile_secrets(kernel, &connector_id);
        config.refresh_active_llm_secret(kernel);
        egress::refresh(kernel, &config);
        Ok(())
    })
    .await
}

#[tauri::command]
async fn put_secret(
    host: HostState<'_>,
    owner: AppId,
    secret_name: String,
    value: String,
) -> Result<(), String> {
    let _transition_guard = host.managed_app_transition.lock().await;
    require_secret_owner(host.inner(), &owner).await?;
    let config = host.config.clone();
    with_provider_change(
        host.inner().clone(),
        owner == AppId::new("llm-provider"),
        move |kernel| {
            config
                .lock()
                .map_err(|_| "config lock poisoned".to_string())?
                .put_secret(kernel, &owner, &secret_name, value)
        },
    )
    .await
}

/// A plain explanation when keys cannot be stored here, so it can be shown
/// before anyone types one. The platform error goes to the log only.
#[tauri::command]
fn check_credential_store(host: HostState<'_>) -> Result<Option<String>, String> {
    let config = host
        .config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?;
    Ok(config.probe_secret_storage().err().map(|error| {
        eprintln!("credential store unavailable: {error}");
        "This computer has no usable credential store, so Kestral cannot keep a key. On Linux, \
         install and unlock a Secret Service provider such as GNOME Keyring or KWallet, then \
         restart Kestral."
            .to_string()
    }))
}

#[tauri::command]
fn has_secret(host: HostState<'_>, owner: AppId, secret_name: String) -> Result<bool, String> {
    let config = host
        .config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?;
    config.has_secret(&owner, &secret_name)
}

#[tauri::command]
fn list_file_resources(host: HostState<'_>) -> Result<Vec<FileResourceView>, String> {
    host.file_resources
        .lock()
        .map_err(|_| "file resource registry lock poisoned".to_string())
        .map(|registry| registry.list_resources())
}

#[tauri::command]
fn list_trusted_file_resources(
    host: HostState<'_>,
) -> Result<Vec<TrustedFileResourceView>, String> {
    host.file_resources
        .lock()
        .map_err(|_| "file resource registry lock poisoned".to_string())
        .map(|registry| registry.list_trusted_resources())
}

#[tauri::command]
async fn register_file_resource(
    host: HostState<'_>,
    path: String,
) -> Result<TrustedFileResourceView, String> {
    let _transition_guard = host.file_resource_transition.lock().await;
    let path = path.trim().to_string();
    if path.is_empty() {
        return Err("file resource path is required".into());
    }
    host.file_resources
        .lock()
        .map_err(|_| "file resource registry lock poisoned".to_string())?
        .register_resource(Path::new(&path))
}

#[tauri::command]
async fn set_file_resource_watch(
    host: HostState<'_>,
    resource_id: ResourceId,
    enabled: bool,
) -> Result<TrustedFileResourceView, String> {
    let _transition_guard = host.file_resource_transition.lock().await;
    host.file_resources
        .lock()
        .map_err(|_| "file resource registry lock poisoned".to_string())?
        .set_watch_enabled(&resource_id, enabled)
}

fn start_file_resource_watcher(host: HostState<'_>) -> Result<(), String> {
    let mut watcher_slot = host
        .file_resource_watcher
        .lock()
        .map_err(|_| "file resource watcher lock poisoned".to_string())?;
    if watcher_slot.is_none() {
        let watcher = FileResourceWatcher::start(host.kernel.clone(), host.file_resources.clone());
        *watcher_slot = Some(watcher);
    }
    Ok(())
}

#[tauri::command]
async fn remove_file_resource(host: HostState<'_>, resource_id: ResourceId) -> Result<(), String> {
    let _transition_guard = host.file_resource_transition.lock().await;
    host.file_resources
        .lock()
        .map_err(|_| "file resource registry lock poisoned".to_string())?
        .begin_removal(&resource_id)?;
    let resource_id_for_kernel = resource_id.clone();
    with_kernel_blocking(host.inner().clone(), move |kernel| {
        kernel
            .revoke_grants_for_resource(&resource_id_for_kernel)
            .map_err(|error| error.to_string())
    })
    .await?;
    host.file_resources
        .lock()
        .map_err(|_| "file resource registry lock poisoned".to_string())?
        .finalize_removal(&resource_id)
}

#[tauri::command]
async fn grant_file_resource_access(
    host: HostState<'_>,
    holder: AppId,
    resource_id: ResourceId,
    operations: Vec<FileResourceGrantOperation>,
) -> Result<(), String> {
    let _transition_guard = host.file_resource_transition.lock().await;
    if operations.is_empty() {
        return Err("at least one file resource operation is required".into());
    }
    {
        let registry = host
            .file_resources
            .lock()
            .map_err(|_| "file resource registry lock poisoned".to_string())?;
        registry.active_resource(&resource_id)?;
    }
    for operation in operations {
        issue_grant_phased(
            host.inner().clone(),
            holder.clone(),
            file_resource_grant_request(holder.clone(), resource_id.clone(), operation),
        )
        .await?;
    }
    Ok(())
}

#[tauri::command]
async fn grant_artifact_access(
    host: HostState<'_>,
    holder: AppId,
    target: artifacts_app::ArtifactAccessTarget,
) -> Result<(), String> {
    let target_for_prepare = target.clone();
    let holder_for_prepare = holder.clone();
    let prepared = with_kernel_blocking(host.inner().clone(), move |kernel| {
        artifacts_app::validate_access_target(kernel, &target_for_prepare)?;
        artifacts_app::artifact_access_grant_requests(&holder_for_prepare, &target_for_prepare)
            .into_iter()
            .filter(|request| {
                let GrantScope::ExactCapability {
                    provider,
                    capability,
                } = &request.scope
                else {
                    return true;
                };
                let capability = app_host_kernel::primitives::capability::CapabilityRef {
                    provider: provider.clone(),
                    capability: capability.clone(),
                };
                !kernel
                    .grants_for(&holder_for_prepare)
                    .into_iter()
                    .any(|grant| {
                        grant.scope.covers(&capability)
                            && grant.data_scope.covers(&request.data_scope)
                    })
            })
            .map(|request| {
                kernel
                    .prepare_grant(&holder_for_prepare, request)
                    .map_err(|error| error.to_string())
            })
            .collect::<Result<Vec<_>, _>>()
    })
    .await?;
    if prepared.is_empty() {
        return Ok(());
    }
    let approvals = tauri::async_runtime::spawn_blocking(move || {
        PreparedGrant::await_grouped_approvals(prepared).map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| format!("grant approval task failed: {error}"))??;
    with_kernel_blocking(host.inner().clone(), move |kernel| {
        // Approval may outlive the selected resource. Recheck before any grant
        // commits so a future artifact-removal path cannot leave stale access.
        artifacts_app::validate_access_target(kernel, &target)?;
        for approval in approvals {
            kernel
                .commit_grant(approval)
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    })
    .await
}

#[tauri::command]
async fn clear_secret(
    host: HostState<'_>,
    owner: AppId,
    secret_name: String,
) -> Result<(), String> {
    let _transition_guard = host.managed_app_transition.lock().await;
    require_secret_owner(host.inner(), &owner).await?;
    let config = host.config.clone();
    with_provider_change(
        host.inner().clone(),
        owner == AppId::new("llm-provider"),
        move |kernel| {
            config
                .lock()
                .map_err(|_| "config lock poisoned".to_string())?
                .clear_secret(kernel, &owner, &secret_name)
        },
    )
    .await
}

/// Capture the probe under a brief config lock, then run the HTTP round-trip
/// without it. Holding the config lock across network I/O would stall every
/// config command for up to the 15s timeout.
fn connector_probe_now(host: &Arc<Host>, connector_id: &str) -> Result<ConnectorProbe, String> {
    host.config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?
        .connector_probe(connector_id)
}

#[tauri::command]
async fn test_connector_config(
    host: HostState<'_>,
    connector_id: String,
) -> Result<ConnectionTestResult, String> {
    let probe = connector_probe_now(host.inner(), &connector_id)?;
    tauri::async_runtime::spawn_blocking(move || config::run_connector_test(&probe))
        .await
        .map_err(|error| format!("connector test task failed: {error}"))?
}

/// Model discovery probes the draft endpoint directly so the user can
/// discover a model BEFORE the profile is complete enough to save (a saved
/// profile's fields are just a draft that equals the persisted state).
/// Receives only the secret NAME — the value is resolved host-side.
#[tauri::command]
async fn discover_connector_models_draft(
    host: HostState<'_>,
    kind: config::ConnectorKind,
    base_url: String,
    default_model: Option<String>,
    api_key_secret_name: Option<String>,
) -> Result<ModelListResult, String> {
    if base_url.trim().is_empty() {
        return Err("base URL is required for model discovery".into());
    }
    let probe = host
        .config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?
        .draft_probe(kind, &base_url, api_key_secret_name.as_deref());
    tauri::async_runtime::spawn_blocking(move || {
        let models = llm_client::models_from_config(
            kind,
            config::runtime_base_url(kind, &base_url),
            default_model.filter(|model| !model.trim().is_empty()),
            probe.api_key,
            true,
        )?;
        let count = models.len();
        Ok(ModelListResult {
            models: models
                .into_iter()
                .map(|model| config::ModelInfo {
                    id: model.id,
                    display_name: Some(model.display_name),
                    variants: model.variants,
                    text_verbosity: model.text_verbosity,
                })
                .collect(),
            message: match count {
                0 => "No models found. You can still type a model manually.".into(),
                1 => "Discovered 1 model".into(),
                count => format!("Discovered {count} models"),
            },
        })
    })
    .await
    .map_err(|error| format!("connector model discovery task failed: {error}"))?
}

#[tauri::command]
fn list_apps(host: HostState<'_>) -> Result<Vec<InstalledAppView>, CommandError> {
    let presentations = host
        .app_manager
        .lock()
        .map_err(|_| "app manager lock poisoned".to_string())?
        .app_presentation_views()?;
    with_kernel_now(host.inner(), |kernel| {
        Ok(kernel
            .installed_apps()
            .cloned()
            .map(|app| InstalledAppView {
                icon: presentations
                    .get(app.manifest.app_id.as_str())
                    .and_then(|presentation| presentation.icon.clone()),
                theme_colors: presentations
                    .get(app.manifest.app_id.as_str())
                    .map(|presentation| presentation.theme_colors.clone())
                    .unwrap_or_default(),
                app,
            })
            .collect())
    })
}

/// Grant-aware capability introspection for a consuming app. The consumer
/// sees only capabilities it holds a covering grant for, annotated with the
/// effective grant condition.
#[tauri::command]
async fn available_capabilities_for(
    host: HostState<'_>,
    app_id: AppId,
) -> Result<Vec<CapabilityUseView>, String> {
    with_kernel_blocking(host.inner().clone(), move |kernel| {
        let mut available = kernel
            .available_capabilities_for(&app_id)
            .map_err(|error| error.to_string())?;
        permissions_app::contextualize_tools(kernel, &app_id, &mut available)?;
        artifacts_app::contextualize_tools(kernel, &mut available);
        Ok(available)
    })
    .await
}

/// Validates host-supplied extension-slot context against the target app's
/// sealed contract before it crosses into a sandboxed extension surface.
#[tauri::command]
async fn validate_extension_context(
    host: HostState<'_>,
    target_app: AppId,
    extension_point: ExtensionPointName,
    context: JsonObject,
) -> Result<(), String> {
    // This gates whether an extension slot (e.g. Chat's per-message actions)
    // renders its surface at all, and it runs once per slot. A non-blocking
    // acquire would fail whenever the kernel is briefly busy with a run, and
    // the caller fails closed with no retry — so the slot would silently never
    // appear. Wait for the lock (this is a cheap read) so a transient run does
    // not permanently hide the surface, matching `get_surface_ui`'s intent.
    with_kernel_blocking(host.inner().clone(), move |kernel| {
        let app = kernel
            .installed_app(&target_app)
            .map_err(|error| error.to_string())?;
        let point = app
            .manifest
            .extension_points
            .iter()
            .find(|point| point.name == extension_point)
            .ok_or_else(|| {
                format!("app '{target_app}' does not declare extension point '{extension_point}'")
            })?;
        validate_against_schema(
            &serde_json::Value::Object(context),
            &point.context_schema,
            SchemaViolation::CapabilityInput,
            &format!("extension context for '{target_app}/{extension_point}'"),
        )
        .map_err(|error| error.to_string())
    })
    .await
}

#[tauri::command]
fn list_grants(host: HostState<'_>) -> Result<Vec<GrantView>, CommandError> {
    with_kernel_now(host.inner(), |kernel| {
        let apps: Vec<InstalledApp> = kernel.installed_apps().cloned().collect();
        let holders: Vec<AppId> = apps.iter().map(|app| app.manifest.app_id.clone()).collect();
        let display_names = apps
            .iter()
            .map(|app| {
                (
                    app.manifest.app_id.clone(),
                    app.manifest.display_name.clone(),
                )
            })
            .collect::<std::collections::BTreeMap<_, _>>();
        let mut grants = holders
            .iter()
            .flat_map(|holder| kernel.grant_statuses_for(holder))
            .map(|GrantStatusView { grant, status }| {
                let origin = grant.origin;
                GrantView {
                    holder_display_name: display_names
                        .get(&grant.holder)
                        .cloned()
                        .unwrap_or_else(|| grant.holder.as_str().to_string()),
                    grant,
                    status,
                    origin,
                }
            })
            .collect::<Vec<_>>();
        grants.sort_by(|left, right| {
            right
                .grant
                .issued_at
                .cmp(&left.grant.issued_at)
                .then_with(|| left.grant.grant_id.cmp(&right.grant.grant_id))
        });
        Ok(grants)
    })
}

#[tauri::command]
fn ledger_records(host: HostState<'_>) -> Result<Vec<LedgerRecord>, CommandError> {
    with_kernel_now(host.inner(), |kernel| Ok(kernel.records().to_vec()))
}

#[tauri::command]
async fn artifact_retention(host: HostState<'_>) -> Result<BTreeMap<String, u32>, String> {
    with_kernel_blocking(host.inner().clone(), |kernel| {
        Ok(kernel.artifact_retention_days().clone())
    })
    .await
}

#[tauri::command]
async fn set_artifact_retention(
    host: HostState<'_>,
    kind: String,
    days: Option<u32>,
) -> Result<(), String> {
    with_kernel_blocking(host.inner().clone(), move |kernel| {
        kernel
            .apply_artifact_retention(Some((kind, days)))
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn purge_artifact(host: HostState<'_>, artifact_id: ArtifactId) -> Result<Artifact, String> {
    with_kernel_blocking(host.inner().clone(), move |kernel| {
        kernel
            .purge_artifact(&artifact_id)
            .map_err(|error| error.to_string())
    })
    .await
}

#[tauri::command]
fn list_artifacts(host: HostState<'_>) -> Result<Vec<Artifact>, CommandError> {
    with_kernel_now(host.inner(), |kernel| {
        Ok(kernel.artifacts().cloned().collect())
    })
}

/// A sandboxed app surface reads only ITS OWN artifacts. Scoped by
/// kernel-written provenance (`produced_by`), which apps cannot forge — the
/// bridge never hands a surface another app's artifacts.
#[tauri::command]
fn list_app_artifacts(host: HostState<'_>, app_id: AppId) -> Result<Vec<Artifact>, CommandError> {
    with_kernel_now(host.inner(), |kernel| {
        Ok(kernel
            .artifacts()
            .filter(|artifact| artifact.provenance.produced_by == app_id)
            .cloned()
            .collect())
    })
}

// Validate the live instance and access its queue under the same lock.
// A stale frame must not consume a later installation's inbox.
fn require_subscriber(kernel: &Kernel, binding: &SurfaceBinding) -> Result<(), String> {
    kernel
        .require_open_surface(binding)
        .map_err(|error| error.to_string())?;
    let app = kernel
        .installed_app(&binding.app_id)
        .map_err(|error| error.to_string())?;
    if app.manifest.event_subscriptions.is_empty() {
        return Err("this app has no event subscriptions".into());
    }
    Ok(())
}

#[tauri::command]
fn event_inbox_status(
    host: HostState<'_>,
    binding: SurfaceBinding,
) -> Result<EventInboxStatus, CommandError> {
    with_kernel_now(host.inner(), |kernel| {
        require_subscriber(kernel, &binding)?;
        kernel
            .inbox_status(&binding.app_id)
            .map_err(|error| error.to_string())
    })
}

#[tauri::command]
fn drain_event_inbox(
    host: HostState<'_>,
    binding: SurfaceBinding,
) -> Result<Vec<AppEventEnvelope>, CommandError> {
    with_kernel_now(host.inner(), |kernel| {
        require_subscriber(kernel, &binding)?;
        kernel
            .drain_inbox(&binding.app_id)
            .map_err(|error| error.to_string())
    })
}

/// Minimized event views for an app's own runs: topic,
/// attribution, and stable ids only — never raw ledger records. Computed
/// read-only from the ledger and scoped to runs the app initiated, so a
/// sandboxed surface observes only its own work.
#[tauri::command]
fn app_surface_events(
    host: HostState<'_>,
    app_id: AppId,
) -> Result<Vec<AppEventEnvelope>, CommandError> {
    with_kernel_now(host.inner(), |kernel| {
        // Map each run to its initiating app from the RunStarted event, then
        // emit minimized views for events belonging to this app's runs.
        let mut own_runs = std::collections::BTreeSet::new();
        for record in kernel.records() {
            if let LedgerEvent::RunStarted {
                run_id, initiator, ..
            } = &record.event
            {
                if initiator.app_id() == &app_id {
                    own_runs.insert(run_id.clone());
                }
            }
        }
        Ok(kernel
            .records()
            .iter()
            .filter(|record| own_runs.contains(record.event.run_id()))
            .map(|record| AppEventEnvelope::from_event(&record.event, app_id.clone()))
            .collect())
    })
}

/// The static custom UI bundle for a surface, if the app registered one.
/// `None` means the surface uses a bundled Svelte screen or a generic
/// renderer. The bundle is served into a sandboxed frame (see
/// `host/src/lib/surfaces/AppSurfaceFrame.svelte`).
#[tauri::command]
fn get_surface_ui(
    host: HostState<'_>,
    app_id: AppId,
    surface: SurfaceName,
    remote: bool,
) -> Result<Option<SurfaceUiView>, String> {
    // The registry is populated only after kernel installation and is cleared
    // during disable/uninstall. Reading it directly keeps surface startup from
    // degrading permanently when the kernel is briefly busy with another run.
    let route = host
        .surface_ui
        .lock()
        .map_err(|_| "surface UI registry lock poisoned".to_string())
        .map(|registry| registry.get(&app_id, &surface))?;
    let Some(route) = route else {
        return Ok(None);
    };
    let document_url = if remote {
        format!("/api/surfaces/{}", route.route_token)
    } else {
        host.surface_server
            .lock()
            .map_err(|_| "surface document server lock poisoned".to_string())?
            .as_ref()
            .ok_or_else(|| "surface document server is not running".to_string())?
            .document_url(&route.route_token)
    };
    Ok(Some(surface_ui::surface_ui_view(route, document_url)))
}

/// Ask once, in one checklist, for the permissions an app's manifest requests
/// and no active grant covers yet.
#[tauri::command]
async fn request_app_grants(host: HostState<'_>, app_id: AppId) -> Result<(), String> {
    let holder = app_id.clone();
    let requests = with_kernel_blocking(host.inner().clone(), move |kernel| {
        let manifest = &kernel
            .installed_app(&holder)
            .map_err(|error| error.to_string())?
            .manifest;
        Ok(uncovered_grant_requests(
            &holder,
            &manifest.grant_requests,
            &kernel.grant_statuses_for(&holder),
        ))
    })
    .await?;
    for request in &requests {
        identities::validate_grant(host.inner(), &app_id, request)?;
    }
    // One request that cannot be asked for (its provider is gone) must not
    // hide the others.
    let (prepared, failed) = with_kernel_blocking(host.inner().clone(), move |kernel| {
        let mut prepared = Vec::new();
        let mut failed = None;
        for request in requests {
            match kernel.prepare_grant(&app_id, request) {
                Ok(grant) => prepared.push(grant),
                Err(error) => failed = Some(error.to_string()),
            }
        }
        Ok((prepared, failed))
    })
    .await?;
    if !prepared.is_empty() {
        approve_grant_group(host.inner().clone(), prepared).await?;
    }
    failed.map_or(Ok(()), Err)
}

/// The manifest requests worth asking `holder` for. A named identity's
/// permission to release its own summaries is not one: it runs without it.
fn uncovered_grant_requests(
    holder: &AppId,
    requests: &[GrantRequest],
    grants: &[GrantStatusView],
) -> Vec<GrantRequest> {
    requests
        .iter()
        .filter(|request| {
            !startup_grants::names_no_model(&request.scope, &request.data_scope)
                && !(identities::valid_id(holder.as_str()) && request.scope.provider() == holder)
                && !grants.iter().any(|view| {
                    view.status == GrantStatus::Active
                        && grant_scope_covers(&view.grant.scope, &request.scope)
                        && view.grant.data_scope.covers(&request.data_scope)
                })
        })
        .cloned()
        .collect()
}

fn grant_scope_covers(granted: &GrantScope, requested: &GrantScope) -> bool {
    match requested {
        GrantScope::ExactCapability {
            provider,
            capability,
        } => granted.covers(&app_host_kernel::primitives::capability::CapabilityRef {
            provider: provider.clone(),
            capability: capability.clone(),
        }),
        GrantScope::AllProviderCapabilities { .. } => granted == requested,
    }
}

#[tauri::command]
async fn request_manifest_grant(
    host: HostState<'_>,
    app_id: AppId,
    request: GrantRequest,
) -> Result<(), String> {
    let lookup_app_id = app_id.clone();
    let expected_request = request.clone();
    with_kernel_blocking(host.inner().clone(), move |kernel| {
        let manifest = &kernel
            .installed_app(&lookup_app_id)
            .map_err(|error| error.to_string())?
            .manifest;
        if !manifest.grant_requests.contains(&expected_request) {
            return Err("permission is not declared by this app's manifest".into());
        }
        Ok(())
    })
    .await?;
    issue_grant_phased(host.inner().clone(), app_id, request).await
}

#[tauri::command]
fn list_package_permission_requests(
    host: HostState<'_>,
) -> Result<Vec<app_manager::PackagePermissionRequest>, CommandError> {
    Ok(host
        .app_manager
        .lock()
        .map_err(|_| "app manager lock poisoned".to_string())?
        .package_permission_requests())
}

#[tauri::command]
async fn request_package_permission(
    host: HostState<'_>,
    app_id: AppId,
    holder: AppId,
    request: GrantRequest,
) -> Result<(), String> {
    // Only what an installed package itself declares can be asked for here.
    let declared = host
        .app_manager
        .lock()
        .map_err(|_| "app manager lock poisoned".to_string())?
        .package_permission_requests()
        .into_iter()
        .any(|entry| entry.app_id == app_id && entry.holder == holder && entry.request == request);
    if !declared {
        return Err("permission is not declared by this app's package".into());
    }
    issue_grant_phased(host.inner().clone(), holder, request).await
}

#[tauri::command]
async fn issue_editor_grant(
    host: HostState<'_>,
    request: GrantEditorRequest,
) -> Result<(), String> {
    host.file_resources
        .lock()
        .map_err(|_| "file resource registry lock poisoned".to_string())?
        .validate_grant_data_scope(&request.scope, &request.data_scope)?;
    let grant_request = request.grant_request()?;
    let duplicate_request = grant_request.clone();
    let holder = request.holder.clone();
    with_kernel_blocking(host.inner().clone(), move |kernel| {
        artifacts_app::validate_grant_data_scope(
            kernel,
            &duplicate_request.scope,
            &duplicate_request.data_scope,
        )?;
        let duplicate = duplicate_request.duration == GrantDuration::NonExpiring
            && kernel.grant_statuses_for(&holder).into_iter().any(|view| {
                view.status == GrantStatus::Active
                    && view.grant.scope == duplicate_request.scope
                    && view.grant.data_scope == duplicate_request.data_scope
                    && view.grant.condition == duplicate_request.condition
                    && view.grant.expires_at.is_none()
            });
        if duplicate {
            return Err("an equivalent active permission already exists".into());
        }
        Ok(())
    })
    .await?;
    issue_grant_phased(host.inner().clone(), request.holder, grant_request).await
}

#[tauri::command]
async fn replace_grant(
    host: HostState<'_>,
    grant_id: GrantId,
    request: GrantEditorRequest,
) -> Result<(), String> {
    host.file_resources
        .lock()
        .map_err(|_| "file resource registry lock poisoned".to_string())?
        .validate_grant_data_scope(&request.scope, &request.data_scope)?;
    let grant_request = request.grant_request()?;
    // A request that can never be granted must not cost the existing grant.
    identities::validate_grant(host.inner(), &request.holder, &grant_request)?;
    let validated_request = grant_request.clone();
    let holder = request.holder.clone();
    let remember = host.inner().clone();
    with_kernel_blocking(host.inner().clone(), move |kernel| {
        artifacts_app::validate_grant_data_scope(
            kernel,
            &validated_request.scope,
            &validated_request.data_scope,
        )?;
        let exists = kernel
            .grant_statuses_for(&holder)
            .into_iter()
            .any(|view| view.grant.grant_id == grant_id);
        if !exists {
            return Err("grant does not belong to the selected holder".into());
        }
        // Keep both immutable facts: a denied replacement leaves the revocation visible.
        revoke_and_remember(&remember, kernel, &grant_id)
    })
    .await?;
    issue_grant_phased(host.inner().clone(), request.holder, grant_request).await
}

#[tauri::command]
async fn submit_permission_proposal(
    host: HostState<'_>,
    artifact_id: ArtifactId,
) -> Result<PermissionProposalSubmission, String> {
    let proposal = with_kernel_blocking(host.inner().clone(), move |kernel| {
        let artifact = kernel
            .artifact(&artifact_id)
            .map_err(|error| error.to_string())?;
        let proposal = permissions_app::proposal_from_artifact(artifact)?;
        let run = kernel
            .run_view(&artifact.provenance.run_id)
            .map_err(|error| error.to_string())?;
        if run.initiating_app() != &proposal.holder {
            return Err("permission proposal holder does not match its initiating app".into());
        }
        kernel
            .installed_app(&proposal.holder)
            .map_err(|error| error.to_string())?;
        let GrantScope::ExactCapability {
            provider,
            capability,
        } = &proposal.scope
        else {
            return Err("permission proposal must name one exact capability".into());
        };
        kernel
            .capability_declaration(&app_host_kernel::primitives::capability::CapabilityRef {
                provider: provider.clone(),
                capability: capability.clone(),
            })
            .map_err(|error| error.to_string())?;
        Ok(proposal)
    })
    .await?;
    let capability = match &proposal.scope {
        GrantScope::ExactCapability {
            provider,
            capability,
        } => app_host_kernel::primitives::capability::CapabilityRef {
            provider: provider.clone(),
            capability: capability.clone(),
        },
        GrantScope::AllProviderCapabilities { .. } => {
            return Err("permission proposal must name one exact capability".into())
        }
    };
    let holder = proposal.holder.clone();
    let existing = with_kernel_blocking(host.inner().clone(), {
        let holder = holder.clone();
        let capability = capability.clone();
        move |kernel| Ok(kernel.check_grant(&holder, &capability))
    })
    .await?;
    if let GrantCheck::Allowed(grant) | GrantCheck::ApprovalRequired(grant) = existing {
        return Ok(PermissionProposalSubmission::AlreadyActive {
            grant_id: grant.grant_id,
            effective_condition: grant.condition,
        });
    }

    match issue_grant_phased_result(
        host.inner().clone(),
        holder.clone(),
        proposal.grant_request(),
    )
    .await?
    {
        IssueResult::Refused => Ok(PermissionProposalSubmission::Refused),
        IssueResult::Issued(grant) => {
            let effective_condition = with_kernel_blocking(host.inner().clone(), move |kernel| {
                match kernel.check_grant(&holder, &capability) {
                    GrantCheck::Allowed(effective) | GrantCheck::ApprovalRequired(effective) => {
                        Ok(effective.condition)
                    }
                    GrantCheck::Denied(reason) => Err(format!(
                        "new permission is not effective after issuance: {reason:?}"
                    )),
                }
            })
            .await?;
            Ok(PermissionProposalSubmission::Issued {
                grant_id: grant.grant_id,
                effective_condition,
            })
        }
    }
}

// -- MCP servers ---------------------------------------------------------------
//
// Configured servers live in host-owned config; nothing dials, installs, or
// grants until the user explicitly connects. Connecting dials and discovers
// tools OFF the kernel lock (a dead server must not stall the shell), then
// installs under it, where trusted chrome confirms every requires-approval
// grant.

#[tauri::command]
fn list_mcp_servers(host: HostState<'_>) -> Result<Vec<McpServerStatusView>, String> {
    let config = host
        .config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?;
    config
        .list_mcp_servers()
        .into_iter()
        .map(|server| {
            Ok(McpServerStatusView {
                connected: host.mcp_connections.is_active(&server.id)?,
                access: host
                    .kernel
                    .try_lock()
                    .ok()
                    .and_then(|kernel| mcp::tool_access(&kernel, &server.id)),
                id: server.id,
                display_name: server.display_name,
                transport: server.transport,
            })
        })
        .collect()
}

#[tauri::command]
fn upsert_mcp_server(
    host: HostState<'_>,
    server: McpServerConfigView,
) -> Result<McpServerConfigView, String> {
    let _reservation = host.mcp_connections.reserve(&server.id)?;
    let mut config = host
        .config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?;
    let previous = config.mcp_server(&server.id);
    let saved = config.upsert_mcp_server(server)?;
    // A different command or address is a different server: whatever another
    // app could do with the old one is not offered for it.
    if previous.is_some_and(|previous| previous.transport != saved.transport) {
        mcp::remembered_access::forget(host.paths.root(), &saved.id)?;
    }
    Ok(saved)
}

#[tauri::command]
fn delete_mcp_server(host: HostState<'_>, server_id: String) -> Result<(), String> {
    let _reservation = host.mcp_connections.reserve(&server_id)?;
    host.config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?
        .delete_mcp_server(&server_id)?;
    mcp::remembered_access::forget(host.paths.root(), &server_id)
}

#[tauri::command]
fn put_mcp_http_auth_secret(
    host: HostState<'_>,
    server_id: String,
    value: String,
) -> Result<(), String> {
    let _reservation = host.mcp_connections.reserve(&server_id)?;
    host.config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?
        .put_mcp_http_auth_secret(&server_id, value)
}

#[tauri::command]
fn clear_mcp_http_auth_secret(host: HostState<'_>, server_id: String) -> Result<(), String> {
    let _reservation = host.mcp_connections.reserve(&server_id)?;
    host.config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?
        .clear_mcp_http_auth_secret(&server_id)
}

#[tauri::command]
fn has_mcp_http_auth_secret(host: HostState<'_>, server_id: String) -> Result<bool, String> {
    host.config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?
        .has_mcp_http_auth_secret(&server_id)
}

#[tauri::command]
async fn connect_mcp_server(
    host: HostState<'_>,
    server_id: String,
    allow_unsafe_stdio: bool,
) -> Result<(), String> {
    connect_mcp_server_for_host(host.inner().clone(), server_id, allow_unsafe_stdio).await
}

async fn connect_mcp_server_for_host(
    host: Arc<Host>,
    server_id: String,
    allow_unsafe_stdio: bool,
) -> Result<(), String> {
    let reservation = host.mcp_connections.reserve(&server_id)?;
    let (server_config, http_auth_header) = {
        let config = host
            .config
            .lock()
            .map_err(|_| "config lock poisoned".to_string())?;
        match config.mcp_server(&server_id) {
            Some(server) => config
                .mcp_http_auth_header(&server_id)
                .map(|header| (server, header)),
            None => Err(format!("unknown MCP server: {server_id}")),
        }
    }?;

    // Dial + handshake + tool discovery with no host lock held.
    let dialed = {
        let server_config = server_config.clone();
        let stdio_data_dir = mcp::stdio_data_dir(host.paths.root(), &server_id);
        let cancel = reservation.cancel_probe();
        tauri::async_runtime::spawn_blocking(move || {
            mcp::dial_server(
                &stdio_data_dir,
                &server_config,
                http_auth_header,
                allow_unsafe_stdio,
                cancel,
            )
        })
        .await
        .map_err(|error| format!("MCP dial task failed: {error}"))
    };
    let (client, tools) = match dialed {
        Ok(Ok(dialed)) => dialed,
        Ok(Err(error)) | Err(error) => {
            if error.contains("HTTP 401") {
                return Err("The server rejected the credential (HTTP 401 Unauthorized). Add or update it, then retry.".to_string());
            }
            return Err(error);
        }
    };

    // Prepare, prompt, and commit in separate phases so the kernel mutex is
    // not held while trusted chrome waits for the user.
    let (manifest, handlers) =
        mcp::dialed_server_install_parts(&server_id, &server_config, &client, &tools);
    let prepared = with_kernel_blocking(host.clone(), move |kernel| {
        kernel
            .prepare_install_with_grant_origin(manifest, handlers, GrantOrigin::ManifestRequested)
            .map_err(|error| error.to_string())
    })
    .await?;
    let approval = tauri::async_runtime::spawn_blocking(move || prepared.await_approval())
        .await
        .map_err(|error| format!("MCP approval task failed: {error}"))?;
    // Once dispatched the blocking job owns both the install and publication;
    // dropping the caller can no longer strand a handler without its client.
    let unisolated = allow_unsafe_stdio
        && matches!(
            server_config.transport,
            config::McpTransportConfig::Stdio { .. }
        );
    with_kernel_blocking(host.clone(), move |kernel| {
        reservation.install(kernel, approval, client, unisolated)
    })
    .await?;
    // The server is connected either way; a failed offer is not a failed
    // connection.
    if let Err(error) = mcp::remembered_access::offer(host, server_id).await {
        eprintln!("could not offer earlier tool server access again: {error}");
    }
    Ok(())
}

#[tauri::command]
fn cancel_mcp_connect(host: HostState<'_>, server_id: String) -> Result<(), String> {
    host.mcp_connections.cancel_connect(&server_id)
}

#[tauri::command]
async fn disconnect_mcp_server(host: HostState<'_>, server_id: String) -> Result<(), String> {
    let connections = host.mcp_connections.clone();
    let surface_ui = host.surface_ui.clone();
    let removed_app = mcp::app_id_for_server(&server_id);
    let kernel = host.kernel.clone();
    let profile_root = host.paths.root().to_path_buf();
    tauri::async_runtime::spawn_blocking(move || {
        let transition = mcp::begin_server_disconnect(&connections, &server_id)?;
        let result = kernel
            .lock()
            .map_err(|_| "kernel lock poisoned".to_string())
            .and_then(|mut kernel| {
                if let Err(error) =
                    mcp::remembered_access::remember(&profile_root, &kernel, &server_id)
                {
                    eprintln!("could not remember tool server access: {error}");
                }
                mcp::uninstall_server(&mut kernel, &server_id)
            });
        // Uninstalling an app drops any custom surface UI it registered, so a
        // removed app leaves no bundle behind for a later app to inherit.
        if let Err(error) = result {
            connections
                .rollback_disconnect(&transition)
                .map_err(|state_error| {
                    format!("{error}; disconnect rollback failed: {state_error}")
                })?;
            return Err(error);
        }

        let client = connections.complete_disconnect(&transition)?;
        client.shutdown();
        {
            let mut registry = surface_ui
                .lock()
                .map_err(|_| "surface UI registry lock poisoned".to_string())?;
            registry.remove_app(&removed_app);
        }
        Ok(())
    })
    .await
    .map_err(|error| format!("MCP disconnect task failed: {error}"))?
}

#[tauri::command]
async fn open_surface(
    host: HostState<'_>,
    app_id: AppId,
    surface: SurfaceName,
) -> Result<SurfaceBinding, String> {
    with_kernel_blocking(host.inner().clone(), move |kernel| {
        kernel
            .open_surface(&app_id, &surface)
            .map_err(|error| error.to_string())
    })
    .await
}

/// Release a surface binding when its frame unmounts. Idempotent: closing an
/// already-closed or unknown binding is a no-op, so teardown never fails.
#[tauri::command]
async fn close_surface(host: HostState<'_>, binding: SurfaceBinding) -> Result<(), String> {
    with_kernel_blocking(host.inner().clone(), move |kernel| {
        kernel.close_surface(&binding);
        Ok(())
    })
    .await
}

// -- App manager (install / inspect / lifecycle) ------------------------------

fn app_status_views_now(host: &Arc<Host>) -> Result<Vec<AppStatusView>, CommandError> {
    // Read presentation state first, then try the kernel. The reverse order can
    // hold the entire kernel unavailable while backend startup owns the manager.
    let manager = host
        .app_manager
        .lock()
        .map_err(|_| "app manager lock poisoned".to_string())?;
    let surface_ui = host
        .surface_ui
        .lock()
        .map_err(|_| "surface UI registry lock poisoned".to_string())?;
    let unisolated = host.mcp_connections.unisolated_app_ids()?;
    with_kernel_now(host, |kernel| {
        let mut views = manager.status_views(kernel, &surface_ui);
        for view in &mut views {
            view.unsandboxed |= unisolated.iter().any(|app| app.as_str() == view.id);
        }
        Ok(views)
    })
}

/// The full manager list: bundled apps (read-only) plus every managed app.
#[tauri::command]
fn list_installed_apps(host: HostState<'_>) -> Result<Vec<AppStatusView>, CommandError> {
    app_status_views_now(host.inner())
}

/// Inspect a package directory before install. Runs no package code.
#[tauri::command]
fn inspect_package(host: HostState<'_>, package_dir: String) -> Result<PackageInspection, String> {
    let mut manager = host
        .app_manager
        .lock()
        .map_err(|_| "app manager lock poisoned".to_string())?;
    manager.inspect(std::path::Path::new(&package_dir))
}

/// Fetch and inspect an app package from a public HTTPS Git repository.
/// Repository code is never checked out or executed.
#[tauri::command]
async fn inspect_git_package(
    host: HostState<'_>,
    git_url: String,
) -> Result<PackageInspection, String> {
    let manager = host.app_manager.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let staging_root = manager
            .lock()
            .map_err(|_| "app manager lock poisoned".to_string())?
            .staging_root()
            .to_path_buf();
        let exported = git_source::export_public_repository(&git_url, &staging_root)?;
        let mut manager = manager
            .lock()
            .map_err(|_| "app manager lock poisoned".to_string())?;
        manager.inspect(exported.path())
    })
    .await
    .map_err(|error| format!("Git package inspection task failed: {error}"))?
}

/// Install a package. May block on trusted-chrome grant prompts, so it runs on
/// a blocking thread. Returns the refreshed manager list.
#[tauri::command]
async fn install_app(
    host: HostState<'_>,
    staged_id: String,
    package_digest: String,
) -> Result<Vec<AppStatusView>, String> {
    let _transition_guard = host.managed_app_transition.lock().await;
    let manager = host.app_manager.clone();
    let installed_at = now_rfc3339();
    let record = tauri::async_runtime::spawn_blocking({
        let manager = manager.clone();
        move || {
            let mut manager = manager
                .lock()
                .map_err(|_| "app manager lock poisoned".to_string())?;
            manager.install_record(&staged_id, &package_digest, &installed_at)
        }
    })
    .await
    .map_err(|error| format!("app install task failed: {error}"))??;

    let preparation = manager
        .lock()
        .map_err(|_| "app manager lock poisoned".to_string())?
        .activation_preparation_with_invoker(&record.id, host.kernel_invoker.clone())?;
    let prepared = tauri::async_runtime::spawn_blocking(move || preparation.prepare())
        .await
        .map_err(|error| format!("app activation preparation failed: {error}"))?;

    let prepared = match prepared {
        Ok(prepared) => prepared,
        Err(reason) => {
            manager
                .lock()
                .map_err(|_| "app manager lock poisoned".to_string())?
                .record_failure(&record.id, reason);
            return app_status_views_now(host.inner()).map_err(|error| error.message);
        }
    };

    let record_id = record.id.clone();
    activate_managed_app(host.inner().clone(), record_id, prepared, false).await?;
    app_status_views_now(host.inner()).map_err(|error| error.message)
}

/// Enable or disable a managed app. Enabling may prompt for grants.
#[tauri::command]
async fn set_app_enabled(
    host: HostState<'_>,
    app_id: String,
    enabled: bool,
) -> Result<Vec<AppStatusView>, String> {
    let _transition_guard = host.managed_app_transition.lock().await;
    let manager = host.app_manager.clone();
    let surface_ui = host.surface_ui.clone();
    if enabled {
        manager
            .lock()
            .map_err(|_| "app manager lock poisoned".to_string())?
            .set_enabled_state(&app_id, true)?;
        let installed_app_id = AppId::new(&app_id);
        // A registered app whose backend did not start is not live; enabling
        // it again is the retry, and keeps the permissions already granted.
        if with_kernel_blocking(host.inner().clone(), move |kernel| {
            Ok(kernel.is_app_live(&installed_app_id))
        })
        .await?
        {
            return app_status_views_now(host.inner()).map_err(|error| error.message);
        }
        let preparation = manager
            .lock()
            .map_err(|_| "app manager lock poisoned".to_string())?
            .activation_preparation_with_invoker(&app_id, host.kernel_invoker.clone())?;
        let prepared = tauri::async_runtime::spawn_blocking(move || preparation.prepare())
            .await
            .map_err(|error| format!("app activation preparation failed: {error}"))?;
        match prepared {
            Err(reason) => {
                manager
                    .lock()
                    .map_err(|_| "app manager lock poisoned".to_string())?
                    .record_failure(&app_id, reason);
            }
            Ok(prepared) => {
                activate_managed_app(host.inner().clone(), app_id.clone(), prepared, false).await?;
                identities::restore_for_engine(host.inner(), &app_id).await?;
            }
        }
    } else {
        let removal_manager = manager.clone();
        let removal_surface_ui = surface_ui.clone();
        let removal_app_id = app_id.clone();
        let client = with_kernel_blocking(host.inner().clone(), move |kernel| {
            let mut manager = removal_manager
                .lock()
                .map_err(|_| "app manager lock poisoned".to_string())?;
            let mut surface_ui = removal_surface_ui
                .lock()
                .map_err(|_| "surface UI registry lock poisoned".to_string())?;
            manager.remove_runtime(kernel, &mut surface_ui, &removal_app_id)
        })
        .await?;
        if let Some(client) = client {
            client.shutdown();
        }
        manager
            .lock()
            .map_err(|_| "app manager lock poisoned".to_string())?
            .set_enabled_state(&app_id, false)?;
    }

    app_status_views_now(host.inner()).map_err(|error| error.message)
}

/// Uninstall a managed app, purging secrets / app data per the user's choice.
async fn remove_agent_identities(host: &Arc<Host>, app_id: &str) -> Result<(), String> {
    for identity in identities::list(host)? {
        if identity.spec.agent_app_id == app_id {
            identities::delete(host.clone(), identity.id).await?;
        }
    }
    Ok(())
}

#[tauri::command]
async fn uninstall_app(
    host: HostState<'_>,
    app_id: String,
    purge_secrets: bool,
    purge_data: bool,
) -> Result<Vec<AppStatusView>, String> {
    let _transition_guard = host.managed_app_transition.lock().await;
    let manager = host.app_manager.clone();
    let surface_ui = host.surface_ui.clone();
    let config = host.config.clone();
    manager
        .lock()
        .map_err(|_| "app manager lock poisoned".to_string())?
        .begin_uninstall(&app_id, purge_secrets, purge_data)?;
    remove_agent_identities(host.inner(), &app_id).await?;
    let runtime_app_id = app_id.clone();
    let runtime_manager = manager.clone();
    let runtime_surface_ui = surface_ui.clone();
    let client = with_kernel_blocking(host.inner().clone(), move |kernel| {
        let mut manager = runtime_manager
            .lock()
            .map_err(|_| "app manager lock poisoned".to_string())?;
        let mut surface_ui = runtime_surface_ui
            .lock()
            .map_err(|_| "surface UI registry lock poisoned".to_string())?;
        manager.remove_runtime(kernel, &mut surface_ui, &runtime_app_id)
    })
    .await?;
    if let Some(client) = client {
        client.shutdown();
    }
    let mut config = config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?;
    manager
        .lock()
        .map_err(|_| "app manager lock poisoned".to_string())?
        .finish_uninstall(&mut config, &app_id)?;
    app_status_views_now(host.inner()).map_err(|error| error.message)
}

#[tauri::command]
fn plan_managed_app_transition(
    host: HostState<'_>,
    request: ManagedAppTransitionRequest,
) -> Result<ManagedAppTransitionPlan, CommandError> {
    let mut manager = host
        .app_manager
        .lock()
        .map_err(|_| "app manager lock poisoned".to_string())?;
    with_kernel_now(host.inner(), |kernel| {
        let manifests = kernel
            .installed_apps()
            .map(|app| app.manifest.clone())
            .collect::<Vec<_>>();
        manager.plan_managed_app_transition_with_manifests(request, &manifests)
    })
}

#[tauri::command]
async fn apply_managed_app_transition(
    host: HostState<'_>,
    transition_id: String,
) -> Result<Vec<AppStatusView>, String> {
    let plan = {
        let _transition_guard = host.managed_app_transition.lock().await;
        host.app_manager
            .lock()
            .map_err(|_| "app manager lock poisoned".to_string())?
            .take_managed_app_transition_plan(&transition_id)?
    };
    if matches!(plan.operation, ManagedAppOperation::Install) {
        let staged_id = plan
            .staged_id
            .ok_or_else(|| "install plan is missing staged_id".to_string())?;
        let package_digest = plan
            .package_digest
            .ok_or_else(|| "install plan is missing package_digest".to_string())?;
        return install_app(host, staged_id, package_digest).await;
    }
    let _transition_guard = host.managed_app_transition.lock().await;
    let journal = host
        .app_manager
        .lock()
        .map_err(|_| "app manager lock poisoned".to_string())?
        .begin_journaled_transition(plan)?;
    let Some(journal) = journal else {
        return app_status_views_now(host.inner()).map_err(|error| error.message);
    };
    continue_journaled_transition(host.inner(), journal, true).await?;
    app_status_views_now(host.inner()).map_err(|error| error.message)
}

/// One chat message → one run through the public action path. May block on
/// an approval prompt (e.g. the weather grant), so it runs on a blocking
/// thread.
#[tauri::command]
fn list_chat_threads(host: HostState<'_>) -> Result<Vec<ChatThreadSummary>, String> {
    host.chat_store
        .lock()
        .map_err(|_| "chat store lock poisoned".to_string())
        .map(|store| store.list_threads())
}

#[tauri::command]
fn get_chat_thread(host: HostState<'_>, thread_id: String) -> Result<ChatThread, String> {
    host.chat_operations
        .read_thread(&host.chat_store, &thread_id)
}

#[tauri::command]
async fn create_chat_thread(
    host: HostState<'_>,
    agent_engine: Option<String>,
) -> Result<ChatThread, String> {
    let selected_engine = with_kernel_blocking(host.inner().clone(), move |kernel| {
        Ok(chat_app::new_chat_engine(kernel, agent_engine.as_deref()))
    })
    .await?;
    let thread = {
        let mut store = host
            .chat_store
            .lock()
            .map_err(|_| "chat store lock poisoned".to_string())?;
        match selected_engine {
            Some((engine_ref, receipt)) => {
                store.create_thread_with_agent_engine(Some(engine_ref), Some(receipt))?
            }
            None => store.create_thread()?,
        }
    };
    publish_chat_thread_change(
        host.inner(),
        thread.resource_id.clone(),
        thread.revision,
        AppDataChangeKind::Created,
    )
    .await;
    Ok(thread)
}

#[tauri::command]
async fn list_identities(host: HostState<'_>) -> Result<Vec<identities::IdentityView>, String> {
    identities::list_views(host.inner()).await
}

#[tauri::command]
async fn get_thread_identity(
    host: HostState<'_>,
    thread_id: String,
) -> Result<identities::ThreadIdentityView, String> {
    identities::thread_view(host.inner(), &thread_id).await
}

#[tauri::command]
async fn create_identity(
    host: HostState<'_>,
    request: identities::IdentitySpec,
) -> Result<(), String> {
    identities::create(host.inner().clone(), request)
        .await
        .map(|_| ())
}

#[tauri::command]
async fn update_identity(
    host: HostState<'_>,
    id: String,
    request: identities::IdentitySpec,
) -> Result<(), String> {
    identities::update(host.inner().clone(), id, request)
        .await
        .map(|_| ())
}

#[tauri::command]
async fn delete_identity(host: HostState<'_>, id: String) -> Result<(), String> {
    identities::delete(host.inner().clone(), id).await
}

#[tauri::command]
fn bind_thread_identity(
    host: HostState<'_>,
    thread_id: String,
    identity_id: String,
) -> Result<(), String> {
    let identity = if identity_id.is_empty() {
        None
    } else {
        Some(identities::get(host.inner(), &identity_id)?.id)
    };
    // A running send already chose its principal, but may still wait for an
    // approval with no message stored.
    host.chat_operations.without_send(&thread_id, || {
        host.chat_store
            .lock()
            .map_err(|_| "chat store lock poisoned".to_string())?
            .bind_identity(&thread_id, identity)
            .map(|_| ())
    })
}

#[tauri::command]
fn rename_chat_thread(
    host: HostState<'_>,
    thread_id: String,
    title: String,
) -> Result<ChatThread, String> {
    host.chat_store
        .lock()
        .map_err(|_| "chat store lock poisoned".to_string())?
        .rename_thread(&thread_id, &title)
}

#[tauri::command]
async fn delete_chat_thread(host: HostState<'_>, thread_id: String) -> Result<(), String> {
    let _reservation = host.chat_operations.reserve_delete(&thread_id)?;
    let (resource_id, revision) = {
        let store = host
            .chat_store
            .lock()
            .map_err(|_| "chat store lock poisoned".to_string())?;
        let thread = store.get_thread(&thread_id)?;
        (thread.resource_id, thread.revision)
    };
    let resource_id_for_kernel = resource_id.clone();
    with_kernel_blocking(host.inner().clone(), move |kernel| {
        kernel
            .revoke_grants_for_resource(&ResourceId::new(resource_id_for_kernel.clone()))
            .map_err(|error| error.to_string())
    })
    .await?;
    {
        let mut store = host
            .chat_store
            .lock()
            .map_err(|_| "chat store lock poisoned".to_string())?;
        store.delete_thread(&thread_id)?;
    }
    publish_chat_thread_change(
        host.inner(),
        resource_id,
        revision,
        AppDataChangeKind::Deleted,
    )
    .await;
    Ok(())
}

#[tauri::command]
async fn transcribe_chat_audio(
    host: HostState<'_>,
    provider: AppId,
    request_id: String,
    recording: dictation::Recording,
) -> Result<String, String> {
    let host = host.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        dictation::transcribe(host, provider, request_id, recording)
    })
    .await
    .map_err(|error| format!("Transcription task failed: {error}"))?
}

#[tauri::command]
async fn cancel_chat_audio(host: HostState<'_>, request_id: String) -> Result<(), String> {
    let owner = host.inner().clone();
    with_kernel_blocking(host.inner().clone(), move |kernel| {
        dictation::cancel(&owner, kernel, &request_id)
    })
    .await
}

#[tauri::command]
async fn cancel_chat_message(host: HostState<'_>, thread_id: String) -> Result<(), String> {
    let run_ids = host.chat_operations.cancel(&thread_id)?;
    with_kernel_blocking(host.inner().clone(), move |kernel| {
        for run_id in run_ids {
            kernel.cancel_pending_invocations_for_run(&run_id);
        }
        Ok(())
    })
    .await
}

/// Lets a client that lost the response to a send follow it by request id.
/// Read-only: it never starts or repeats a send.
#[tauri::command]
fn get_chat_request_status(
    host: HostState<'_>,
    thread_id: String,
    request_id: String,
) -> Result<chat_operations::ChatRequestStatus, String> {
    host.chat_operations
        .request_status(&host.chat_store, &thread_id, &request_id)
}

#[tauri::command]
async fn send_chat_message(
    host: HostState<'_>,
    thread_id: String,
    message: String,
    request_id: String,
    on_event: Channel<ChatStreamEvent>,
) -> Result<SendChatMessageResult, String> {
    let progress = Arc::new(move |event| {
        let _ = on_event.send(event);
    });
    send_chat_message_with_progress(host, thread_id, message, request_id, progress).await
}

async fn send_chat_message_with_progress(
    host: HostState<'_>,
    thread_id: String,
    message: String,
    request_id: String,
    on_event: Arc<dyn Fn(ChatStreamEvent) + Send + Sync>,
) -> Result<SendChatMessageResult, String> {
    chat_runtime::send_chat_message_with_progress(
        host.inner().clone(),
        thread_id,
        message,
        request_id,
        on_event,
    )
    .await
}

/// Map a finished invocation to the terminal state its Run should end in.
/// Model providers no longer accept unscoped authority. A surface that asks
/// for `llm-provider` work without naming a resource is resolved here to the
/// exact profile (or its egress zone) the provider will use, exactly like Chat
/// and agent model calls, so the kernel checks the grant for that endpoint.
/// An explicit app-supplied scope is left for the kernel and handler to check.
fn surface_intent_with_llm_scope(
    kernel: &Kernel,
    config: &Mutex<HostConfigService>,
    holder: &AppId,
    mut intent: ActionIntent,
) -> Result<ActionIntent, String> {
    if intent.capability.provider != llm_provider::llm_provider_app_id()
        || intent.data_scope != DataScope::None
    {
        return Ok(intent);
    }
    let (profile, zone) = {
        let config = config
            .lock()
            .map_err(|_| "config lock poisoned".to_string())?;
        llm_provider::resolve_target_profile_and_zone(&intent.input, &config)
    };
    intent.data_scope = llm_provider::invocation_data_scope_for_target(
        kernel,
        holder,
        &intent.capability,
        profile.as_deref(),
        zone,
    );
    Ok(intent)
}

async fn submit_action_inner(
    host_state: Arc<Host>,
    binding: SurfaceBinding,
    intent: ActionIntent,
    progress: app_host_kernel::ProgressReporter,
) -> Result<SurfaceActionOutcome, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let (run_id, prepared) = {
            let mut kernel = host_state
                .kernel
                .lock()
                .map_err(|_| "kernel lock poisoned".to_string())?;
            let intent = surface_intent_with_llm_scope(
                &kernel,
                &host_state.config,
                &binding.app_id,
                intent,
            )?;
            kernel
                .prepare_surface_action(&binding, intent)
                .map_err(|error| error.to_string())?
        };
        progress.report(serde_json::json!({
            "kind": "invocation-start",
            "run_id": run_id.to_string(),
        }));
        let outcome = invocation_executor::execute(
            &host_state.kernel,
            &run_id,
            Ok(prepared),
            app_host_kernel::primitives::run::RunTerminalState::Cancelled,
            |token| token.execute_with_progress(progress),
        )
        .map_err(invocation_executor::Failure::message)?;
        Ok(SurfaceActionOutcome {
            run_id,
            result: outcome.result,
        })
    })
    .await
    .map_err(|error| {
        format!("surface action task failed; check the Run before retrying: {error}")
    })?
}

/// The surface -> kernel action path (spec section 3.4). May block on an
/// approval prompt, so it runs on a blocking thread.
#[tauri::command]
async fn submit_action(
    host: HostState<'_>,
    binding: SurfaceBinding,
    intent: ActionIntent,
) -> Result<SurfaceActionOutcome, String> {
    submit_action_inner(
        host.inner().clone(),
        binding,
        intent,
        app_host_kernel::ProgressReporter::default(),
    )
    .await
}

#[tauri::command]
async fn submit_action_with_progress(
    host: HostState<'_>,
    binding: SurfaceBinding,
    intent: ActionIntent,
    on_event: Channel<serde_json::Value>,
) -> Result<SurfaceActionOutcome, String> {
    submit_action_inner(
        host.inner().clone(),
        binding,
        intent,
        app_host_kernel::ProgressReporter::new_checked(move |value| {
            on_event.send(value).map_err(|_| ())
        }),
    )
    .await
}

#[tauri::command]
async fn cancel_surface_action(
    host: HostState<'_>,
    binding: SurfaceBinding,
    run_id: RunId,
) -> Result<(), String> {
    with_kernel_blocking(host.inner().clone(), move |kernel| {
        let run = kernel
            .run_view(&run_id)
            .map_err(|error| error.to_string())?;
        match run.initiator {
            app_host_kernel::primitives::run::Initiator::SurfaceAction { app_id, surface }
                if app_id == binding.app_id && surface == binding.surface =>
            {
                kernel.cancel_pending_invocations_for_run(&run_id);
                Ok(())
            }
            _ => Err("surface may cancel only its own action run".into()),
        }
    })
    .await
}

#[tauri::command]
async fn get_surface_state(
    host: HostState<'_>,
    binding: SurfaceBinding,
    key: String,
) -> Result<surface_state::SurfaceStateEntry, String> {
    let binding_for_validation = binding.clone();
    with_kernel_blocking(host.inner().clone(), move |kernel| {
        kernel
            .require_open_surface(&binding_for_validation)
            .map_err(|error| error.to_string())
    })
    .await?;
    host.surface_state
        .lock()
        .map_err(|_| "surface state lock poisoned".to_string())?
        .get(&binding.app_id, &binding.surface, &key)
}

#[tauri::command]
async fn put_surface_state(
    host: HostState<'_>,
    binding: SurfaceBinding,
    key: String,
    expected_revision: u64,
    value: Option<JsonObject>,
) -> Result<surface_state::SurfaceStateEntry, String> {
    let binding_for_validation = binding.clone();
    with_kernel_blocking(host.inner().clone(), move |kernel| {
        kernel
            .require_open_surface(&binding_for_validation)
            .map_err(|error| error.to_string())
    })
    .await?;
    host.surface_state
        .lock()
        .map_err(|_| "surface state lock poisoned".to_string())?
        .put(
            &binding.app_id,
            &binding.surface,
            &key,
            expected_revision,
            value,
        )
}

#[tauri::command]
async fn managed_data_request(
    host: HostState<'_>,
    binding: SurfaceBinding,
    request: managed_data::ManagedDataCommand,
) -> Result<Value, CommandError> {
    let host = host.inner().clone();
    tokio::task::spawn_blocking(move || {
        // Keep the active package generation and live binding stable while
        // filesystem and schema work runs off the UI thread.
        let manager = host
            .app_manager
            .lock()
            .map_err(|_| "app manager lock poisoned".to_string())?;
        let data = manager.active_host_managed_data(binding.app_id.as_str())?;
        let contract = data
            .host_managed()
            .ok_or_else(|| "app does not declare host-managed data".to_string())?;
        let kernel = host.kernel.try_lock().map_err(CommandError::lock)?;
        kernel
            .require_open_surface(&binding)
            .map_err(|error| error.to_string())?;
        let result = match request {
            managed_data::ManagedDataCommand::V1(request) => host
                .managed_data
                .lock()
                .map_err(|_| "managed data lock poisoned".to_string())?
                .request(&binding.app_id, contract, request),
            managed_data::ManagedDataCommand::V1Tagged {
                contract_version,
                request,
            } => {
                if contract_version != 1 {
                    return Err(format!(
                        "unsupported managed-data command contract version {contract_version}"
                    )
                    .into());
                }
                host.managed_data
                    .lock()
                    .map_err(|_| "managed data lock poisoned".to_string())?
                    .request(&binding.app_id, contract, request)
            }
            managed_data::ManagedDataCommand::V2 {
                contract_version,
                request,
            } => {
                if contract_version != 2 {
                    return Err(format!(
                        "unsupported managed-data command contract version {contract_version}"
                    )
                    .into());
                }
                host.managed_data
                    .lock()
                    .map_err(|_| "managed data lock poisoned".to_string())?
                    .request_v2(&binding.app_id, contract, request)
            }
        };
        result.map_err(CommandError::from)
    })
    .await
    .map_err(|error| format!("managed-data worker failed: {error}"))?
}

#[tauri::command]
async fn revoke_grant(host: HostState<'_>, grant_id: GrantId) -> Result<(), String> {
    let remember = host.inner().clone();
    with_kernel_blocking(host.inner().clone(), move |kernel| {
        revoke_and_remember(&remember, kernel, &grant_id)
    })
    .await
}

/// The owner's own revocation: a restart must not ask for it again.
fn revoke_and_remember(host: &Host, kernel: &mut Kernel, grant_id: &GrantId) -> Result<(), String> {
    let grant = kernel
        .installed_apps()
        .flat_map(|app| kernel.grants_for(&app.manifest.app_id))
        .find(|grant| &grant.grant_id == grant_id)
        .cloned();
    kernel
        .revoke_grant(grant_id)
        .map_err(|error| error.to_string())?;
    if let Some(grant) = grant {
        host.declined_permissions
            .lock()
            .map_err(|_| "declined permission lock poisoned".to_string())?
            .revoked(&grant)?;
    }
    Ok(())
}

/// The user's answer to a trusted-chrome prompt.
#[tauri::command]
fn resolve_approval(
    host: HostState<'_>,
    request_id: u64,
    approved: bool,
) -> Result<chrome::Resolution, String> {
    let asked = host.pending.request(request_id);
    let resolution = host.pending.resolve(request_id, approved)?;
    if let Some(chrome::ChromeRequest::GrantIssuance { prompt, .. }) = asked {
        if resolution == chrome::Resolution::Recorded {
            remember_answers(&host, [(prompt, approved)]);
        }
    }
    Ok(resolution)
}

/// Permission requests that were denied because nobody answered in time.
#[tauri::command]
fn list_timed_out_requests(host: HostState<'_>) -> Vec<chrome::ChromeRequest> {
    host.pending.timed_out()
}

#[tauri::command]
fn dismiss_timed_out_request(host: HostState<'_>, request_id: u64) {
    host.pending.dismiss_timed_out(request_id);
}

/// Only an answer counts. A request that timed out is not remembered.
fn remember_answers(
    host: &Host,
    answers: impl IntoIterator<Item = (app_host_kernel::services::chrome::GrantIssuancePrompt, bool)>,
) {
    let Ok(mut declined) = host.declined_permissions.lock() else {
        return;
    };
    for (prompt, approved) in answers {
        if let Err(error) = declined.answered(&prompt, approved) {
            eprintln!("remembering a permission answer failed: {error}");
        }
    }
}

/// The user's answer to a batched install checklist: one decision per grant
/// (aligned with the prompt's grants) plus the optional event-feed decision.
#[tauri::command]
fn resolve_install_approval(
    host: HostState<'_>,
    request_id: u64,
    event_approved: Option<bool>,
    grant_approvals: Vec<bool>,
) -> Result<chrome::Resolution, String> {
    let asked = host.pending.request(request_id);
    let resolution =
        host.pending
            .resolve_install(request_id, event_approved, grant_approvals.clone())?;
    if let Some(chrome::ChromeRequest::InstallApproval { prompt, .. }) = asked {
        if resolution == chrome::Resolution::Recorded {
            remember_answers(&host, prompt.grants.into_iter().zip(grant_approvals));
        }
    }
    Ok(resolution)
}

#[tauri::command]
async fn start_llm_oauth(host: HostState<'_>, connector_id: String) -> Result<String, String> {
    let (profile, previous) = {
        let config = host
            .config
            .lock()
            .map_err(|_| "config lock poisoned".to_string())?;
        let profile = config.llm_profile(&connector_id)?;
        let previous = if profile.kind.defaults().oauth_credential_required {
            config.read_llm_profile_oauth_credential(&connector_id)?
        } else {
            None
        };
        (profile, previous)
    };
    if !profile.kind.defaults().oauth_credential_required {
        return Err(format!(
            "LLM profile '{connector_id}' is not an OAuth profile"
        ));
    }
    if profile
        .oauth_secret_ref
        .as_deref()
        .is_none_or(|name| name.trim().is_empty())
    {
        return Err(format!(
            "LLM profile '{connector_id}' has no OAuth secret reference"
        ));
    }

    let session_id = uuid::Uuid::new_v4().to_string();
    let (sender, controls) = std::sync::mpsc::channel();
    host.oauth
        .register(session_id.clone(), connector_id.clone(), sender)?;
    let host = host.inner().clone();
    let task_session_id = session_id.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let result = llm_client::run_oauth_login(
            &task_session_id,
            profile.kind,
            profile.base_url.clone(),
            &host.oauth,
            controls,
        );
        match result {
            Ok(credential) => {
                let persist = (|| {
                    let serialized = credential.serialize()?;
                    let mut kernel = host
                        .kernel
                        .lock()
                        .map_err(|_| "kernel lock poisoned".to_string())?;
                    host.chat_operations.without_sends(|| {
                        let mut config = host
                            .config
                            .lock()
                            .map_err(|_| "config lock poisoned".to_string())?;
                        config.require_current_credential(&profile, previous.as_deref())?;
                        config.write_llm_profile_oauth_credential(
                            &mut kernel,
                            &connector_id,
                            serialized,
                        )
                    })
                })();
                match persist {
                    Ok(()) => {
                        let _ = host.oauth.publish(OAuthPublicEvent::Completed {
                            session_id: task_session_id.clone(),
                        });
                    }
                    Err(error) => {
                        let _ = host.oauth.publish(OAuthPublicEvent::Failed {
                            session_id: task_session_id.clone(),
                            message: bounded_public_error(error),
                        });
                    }
                }
            }
            Err(error) => {
                let _ = host
                    .oauth
                    .publish(if host.oauth.was_cancelled(&task_session_id) {
                        OAuthPublicEvent::Cancelled {
                            session_id: task_session_id.clone(),
                        }
                    } else {
                        OAuthPublicEvent::Failed {
                            session_id: task_session_id.clone(),
                            message: bounded_public_error(error.to_string()),
                        }
                    });
            }
        }
        host.oauth.finish(&task_session_id);
    });
    Ok(session_id)
}

fn bounded_public_error(mut value: String) -> String {
    const MAX_BYTES: usize = 16 * 1024;
    if value.len() > MAX_BYTES {
        let mut end = MAX_BYTES;
        while !value.is_char_boundary(end) {
            end -= 1;
        }
        value.truncate(end);
    }
    value
}

#[tauri::command]
fn resolve_llm_oauth_prompt(
    host: HostState<'_>,
    session_id: String,
    prompt_id: String,
    value: Option<String>,
    cancelled: bool,
) -> Result<(), String> {
    host.oauth
        .resolve_prompt(&session_id, prompt_id, value, cancelled)
}

#[tauri::command]
fn cancel_llm_oauth(host: HostState<'_>, session_id: String) -> Result<(), String> {
    host.oauth.cancel(&session_id)
}

#[tauri::command]
fn list_trusted_notices(host: HostState<'_>) -> Result<Vec<TrustedNoticeRecord>, String> {
    host.notices
        .lock()
        .map_err(|_| "trusted notice store lock poisoned".to_string())
        .map(|inbox| inbox.recent())
}

#[tauri::command]
fn list_publisher_trust(host: HostState<'_>) -> Result<Vec<TrustRecord>, String> {
    let manager = host
        .app_manager
        .lock()
        .map_err(|_| "app manager lock poisoned".to_string())?;
    Ok(manager.list_trusted_publishers())
}

#[tauri::command]
fn list_managed_app_revisions(
    host: HostState<'_>,
    app_id: String,
) -> Result<Vec<app_manager::AppRevision>, String> {
    let manager = host
        .app_manager
        .lock()
        .map_err(|_| "app manager lock poisoned".to_string())?;
    manager.managed_app_revisions(&app_id)
}

#[tauri::command]
fn trust_publisher_key(
    host: HostState<'_>,
    request: TrustKeyRequest,
) -> Result<Vec<TrustRecord>, String> {
    let mut manager = host
        .app_manager
        .lock()
        .map_err(|_| "app manager lock poisoned".to_string())?;
    manager.trust_publisher_key(&request.key_id, &request.public_key, request.scope)
}

#[tauri::command]
fn revoke_publisher_key(
    host: HostState<'_>,
    request: RevokeKeyRequest,
) -> Result<Vec<TrustRecord>, String> {
    let mut manager = host
        .app_manager
        .lock()
        .map_err(|_| "app manager lock poisoned".to_string())?;
    manager.revoke_publisher_key(&request.key_id, &request.scope)
}

#[cfg(test)]
pub(crate) fn build_host(
    paths: impl Into<HostPaths>,
    chrome: Arc<dyn app_host_kernel::services::chrome::TrustedChrome>,
    pending: Arc<PendingApprovals>,
    notices: Arc<Mutex<TrustedNoticeStore>>,
) -> Result<Arc<Host>, String> {
    let paths = paths.into();
    let profile_lock = kernel_state::ProfileLock::acquire(paths.kernel_state_path())?;
    profile_migration::run(&paths)?;
    build_host_with_lock(paths, profile_lock, chrome, pending, notices)
}

fn build_host_with_lock(
    paths: HostPaths,
    profile_lock: Arc<kernel_state::ProfileLock>,
    chrome: Arc<dyn app_host_kernel::services::chrome::TrustedChrome>,
    pending: Arc<PendingApprovals>,
    notices: Arc<Mutex<TrustedNoticeStore>>,
) -> Result<Arc<Host>, String> {
    let profiles = Arc::new(Mutex::new(ProfileRegistryService::open(
        paths.default_root().to_path_buf(),
    )?));
    let config = HostConfigService::new_with_namespace(
        paths.config_path().to_path_buf(),
        paths.profile_id().to_string(),
    )?;
    let chat_store = ChatStore::new(paths.chat_store_path().to_path_buf())?;
    let identities = identities::Store::open(paths.root().join("identities.json"))?;
    let file_resources = Arc::new(Mutex::new(FileResourceRegistryService::new(
        file_resource_registry_path(paths.root()).to_path_buf(),
    )?));
    let mut app_manager = AppManager::new(
        paths.app_store_path().to_path_buf(),
        paths.trust_store_path().to_path_buf(),
        paths.app_records_root().to_path_buf(),
        paths.update_journal_path().to_path_buf(),
        paths.allow_unsafe_native_backends(),
    )?;
    let state_store =
        kernel_state::FileKernelStateStore::open_with_lock(paths.kernel_state_path(), profile_lock);
    let mut kernel = Kernel::with_state_store(chrome.clone(), state_store.clone())
        .map_err(|error| error.to_string())?;
    state_store.finish_migration()?;
    kernel
        .apply_artifact_retention(None)
        .map_err(|e| e.to_string())?;
    egress::refresh(&mut kernel, &config);
    // A crash between kernel install and identity-store commit must not
    // strand durable authority. Only the reserved UUID namespace is ours.
    let orphaned: Vec<_> = kernel
        .installed_apps()
        .map(|app| app.manifest.app_id.clone())
        .filter(|id| identities::valid_id(id.as_str()) && identities.get(id.as_str()).is_none())
        .collect();
    for id in orphaned {
        kernel
            .uninstall(&id)
            .map_err(|e| format!("remove incomplete identity {id}: {e}"))?;
    }
    // MCP connections are explicitly user-initiated and their handlers are
    // process-local. Remove durable bridged principals on restart instead of
    // exposing a stale app with grants but no live transport.
    let stale_mcp_apps: Vec<AppId> = kernel
        .installed_apps()
        .filter_map(|app| {
            let id = app.manifest.app_id.as_str();
            (id.starts_with("mcp-") && !id.starts_with("mcp-export/"))
                .then(|| app.manifest.app_id.clone())
        })
        .collect();
    for app_id in stale_mcp_apps {
        if let Some(server_id) = app_id.as_str().strip_prefix("mcp-") {
            if let Err(error) = mcp::remembered_access::remember(paths.root(), &kernel, server_id) {
                eprintln!("could not remember tool server access: {error}");
            }
        }
        kernel
            .uninstall(&app_id)
            .map_err(|error| format!("remove stale MCP app '{}': {error}", app_id))?;
    }
    let kernel = Arc::new(Mutex::new(kernel));
    let config = Arc::new(Mutex::new(config));
    app_manager.set_app_config_source(&config);
    let kernel_invoker =
        agent_worker::KernelInvokerClient::spawn(kernel.clone(), Some(config.clone()));
    kernel_invoker.use_file_resources(file_resources.clone());
    let surface_ui = Arc::new(Mutex::new(SurfaceUiRegistry::new()));
    {
        let mut kernel_guard = kernel
            .lock()
            .map_err(|_| "kernel lock poisoned".to_string())?;
        file_resources
            .lock()
            .map_err(|_| "file resource registry lock poisoned".to_string())?
            .reconcile_with_kernel(&mut kernel_guard)?;
    }
    Ok(Arc::new(Host {
        declined_permissions: Mutex::new(startup_grants::DeclinedPermissions::open(
            paths.root().join("declined-permissions.json"),
        )?),
        deferred_grants: Mutex::new(Vec::new()),
        routines: Mutex::new(routines::Store::open(paths.root())?),
        routine_chrome: chrome,
        kernel,
        kernel_invoker,
        config,
        chat_store: Arc::new(Mutex::new(chat_store)),
        identities: Arc::new(Mutex::new(identities)),
        chat_operations: Default::default(),
        dictation: Mutex::new(None),
        pending,
        oauth: Arc::new(PendingOAuthSessions::default()),
        notices,
        profiles,
        file_resources,
        startup: Startup::default(),
        file_resource_watcher: Mutex::new(None),
        mcp_export_transition: tauri::async_runtime::Mutex::new(()),
        mcp_connections: Arc::new(McpConnections::default()),
        mcp_gateway: Mutex::new(None),
        mcp_audit: Arc::new(AuditLog::new(Some(paths.mcp_audit_path().to_path_buf()))),
        surface_ui,
        surface_server: Mutex::new(None),
        surface_state: Arc::new(Mutex::new(surface_state::SurfaceStateStore::new(
            surface_state::data_root(paths.app_records_root()),
        ))),
        managed_data: Arc::new(Mutex::new(managed_data::ManagedDataStore::new(
            managed_data::data_root(paths.app_records_root()),
        ))),
        app_manager: Arc::new(Mutex::new(app_manager)),
        managed_app_transition: tauri::async_runtime::Mutex::new(()),
        completed_reset: Default::default(),
        paths,
        file_resource_transition: tauri::async_runtime::Mutex::new(()),
    }))
}

fn setup_host(app: &tauri::App) -> Result<(), String> {
    let pending = Arc::new(PendingApprovals::default());
    let app_config_dir = app
        .path()
        .app_config_dir()
        .map_err(|error| error.to_string())?;
    let resource_dir = app
        .path()
        .resource_dir()
        .map_err(|error| error.to_string())?;
    std::env::set_var("KESTRAL_WORKER_RESOURCE_DIR", resource_dir);
    let registry_lock = kernel_state::ProfileRegistryLock::acquire(&app_config_dir)?;
    let host_paths = HostPaths::resolve_startup(app_config_dir)?;
    let profile_lock = kernel_state::ProfileLock::acquire_for_startup(
        host_paths.kernel_state_path(),
        registry_lock,
    )?;
    portable::apply_pending(&host_paths)?;
    profile_migration::run(&host_paths)?;
    let reset_applied = system_reset::apply_pending(&host_paths)?;
    let notices = Arc::new(Mutex::new(
        TrustedNoticeStore::new(host_paths.notices_path().to_path_buf())
            .map_err(|error| error.to_string())?,
    ));
    let sources = Arc::new(approval_facts::ApprovalSources::default());
    let shell_chrome = ShellChrome::new(
        app.handle().clone(),
        pending.clone(),
        notices.clone(),
        sources.clone(),
    );
    let host = build_host_with_lock(
        host_paths,
        profile_lock,
        Arc::new(shell_chrome),
        pending,
        notices,
    )?;
    host.completed_reset.record(reset_applied);
    sources.attach(host.file_resources.clone());
    let surface_server = surface_ui::RunningSurfaceServer::start(host.surface_ui.clone())?;
    *host
        .surface_server
        .lock()
        .map_err(|_| "surface document server lock poisoned".to_string())? = Some(surface_server);
    let app_handle = app.handle().clone();
    host.oauth.set_publisher(Arc::new(move |event| {
        app_handle
            .emit(CHROME_OAUTH_EVENT, event)
            .map_err(|error| format!("emit OAuth event failed: {error}"))
    }))?;
    app.manage(host);
    Ok(())
}

fn startup_failure_message(error: &str) -> String {
    format!(
        "Kestral could not start:\n\n{error}\n\nIf a persisted file failed to load, it is \
         persisted state that this version does not read. Delete the named file (or the profile \
         data directory) and start Kestral again."
    )
}

const HOST_DOWNLOAD_EVENT: &str = "host-download:event";

#[derive(Clone, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
enum HostDownloadEvent {
    Requested {
        file_name: String,
        directory: String,
    },
    Finished {
        file_name: String,
        directory: String,
        success: bool,
    },
    Failed {
        file_name: String,
        error: String,
    },
}

fn download_file_name(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("download")
        .to_string()
}

fn available_download_path(
    directory: &Path,
    file_name: &str,
    is_reserved: impl Fn(&Path) -> bool,
) -> PathBuf {
    let requested = Path::new(file_name);
    let stem = requested
        .file_stem()
        .and_then(|value| value.to_str())
        .filter(|value| !value.is_empty())
        .unwrap_or("download");
    let extension = requested
        .extension()
        .and_then(|value| value.to_str())
        .filter(|value| !value.is_empty());
    let initial = directory.join(file_name);
    if !initial.exists() && !is_reserved(&initial) {
        return initial;
    }
    for suffix in 1..10_000 {
        let candidate = match extension {
            Some(extension) => directory.join(format!("{stem} ({suffix}).{extension}")),
            None => directory.join(format!("{stem} ({suffix})")),
        };
        if !candidate.exists() && !is_reserved(&candidate) {
            return candidate;
        }
    }
    let suffix = uuid::Uuid::new_v4().simple();
    match extension {
        Some(extension) => directory.join(format!("{stem}-{suffix}.{extension}")),
        None => directory.join(format!("{stem}-{suffix}")),
    }
}

fn emit_download_event<R: Runtime>(webview: &tauri::Webview<R>, event: HostDownloadEvent) {
    if let Err(error) = webview.emit(HOST_DOWNLOAD_EVENT, event) {
        eprintln!("failed to emit host download event: {error}");
    }
}

type PendingDownloads = BTreeMap<String, VecDeque<PathBuf>>;

fn reserve_download(pending: &mut PendingDownloads, url: String, path: PathBuf) {
    pending.entry(url).or_default().push_back(path);
}

fn take_download(
    pending: &mut PendingDownloads,
    url: &str,
    completed_path: Option<&Path>,
) -> Option<PathBuf> {
    let queue = pending.get_mut(url)?;
    let path = completed_path
        .and_then(|completed| queue.iter().position(|reserved| reserved == completed))
        .and_then(|index| queue.remove(index))
        .or_else(|| queue.pop_front());
    if queue.is_empty() {
        pending.remove(url);
    }
    path
}

fn create_main_window(app: &tauri::App) -> Result<(), String> {
    let config = app
        .config()
        .app
        .windows
        .first()
        .ok_or_else(|| "main window configuration is missing".to_string())?;
    if config.create {
        return Err("main window must be configured for manual creation".to_string());
    }

    let download_directory = app
        .path()
        .download_dir()
        .or_else(|_| app.path().home_dir().map(|home| home.join("Downloads")))
        .map_err(|error| format!("resolve download directory failed: {error}"));
    let pending = Arc::new(Mutex::new(PendingDownloads::new()));
    tauri::WebviewWindowBuilder::from_config(app, config)
        .map_err(|error| format!("build main window configuration failed: {error}"))?
        .on_download(move |webview, event| match event {
            DownloadEvent::Requested { url, destination } => {
                let requested_name = download_file_name(destination);
                let directory = match &download_directory {
                    Ok(directory) => directory,
                    Err(error) => {
                        emit_download_event(
                            &webview,
                            HostDownloadEvent::Failed {
                                file_name: requested_name,
                                error: error.clone(),
                            },
                        );
                        return false;
                    }
                };
                if let Err(error) = std::fs::create_dir_all(directory) {
                    emit_download_event(
                        &webview,
                        HostDownloadEvent::Failed {
                            file_name: requested_name,
                            error: format!("create download directory failed: {error}"),
                        },
                    );
                    return false;
                }
                let selected = match pending.lock() {
                    Ok(mut pending) => {
                        let selected =
                            available_download_path(directory, &requested_name, |candidate| {
                                pending.values().flatten().any(|path| path == candidate)
                            });
                        reserve_download(&mut pending, url.to_string(), selected.clone());
                        selected
                    }
                    Err(_) => {
                        emit_download_event(
                            &webview,
                            HostDownloadEvent::Failed {
                                file_name: requested_name,
                                error: "download state lock poisoned".to_string(),
                            },
                        );
                        return false;
                    }
                };
                let file_name = download_file_name(&selected);
                *destination = selected;
                emit_download_event(
                    &webview,
                    HostDownloadEvent::Requested {
                        file_name,
                        directory: directory.display().to_string(),
                    },
                );
                true
            }
            DownloadEvent::Finished { url, path, success } => {
                let reserved = pending.lock().ok().and_then(|mut pending| {
                    take_download(&mut pending, url.as_str(), path.as_deref())
                });
                let selected = path.or(reserved);
                emit_download_event(
                    &webview,
                    HostDownloadEvent::Finished {
                        file_name: selected
                            .as_deref()
                            .map(download_file_name)
                            .unwrap_or_else(|| "download".to_string()),
                        directory: selected
                            .as_deref()
                            .and_then(Path::parent)
                            .map(|directory| directory.display().to_string())
                            .unwrap_or_else(|| "the download directory".to_string()),
                        success,
                    },
                );
                true
            }
            _ => true,
        })
        .build()
        .map_err(|error| format!("create main window failed: {error}"))?;
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default();

    #[cfg(all(debug_assertions, feature = "dev-mcp"))]
    let builder = builder.plugin(
        tauri_plugin_mcp_bridge::Builder::new()
            .bind_address("127.0.0.1")
            .build(),
    );

    builder
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            if let Err(error) = setup_host(app) {
                use tauri_plugin_dialog::{DialogExt, MessageDialogKind};

                let message = startup_failure_message(&error);
                eprintln!("Kestral startup failed: {error}");
                let app_handle = app.handle().clone();
                app.dialog()
                    .message(message)
                    .title("Kestral failed to start")
                    .kind(MessageDialogKind::Error)
                    // Tauri setup runs on the main thread; blocking_show freezes GTK here.
                    .show(move |_| app_handle.exit(1));
            } else if let Err(error) = create_main_window(app) {
                use tauri_plugin_dialog::{DialogExt, MessageDialogKind};

                let message = startup_failure_message(&error);
                eprintln!("Kestral startup failed: {error}");
                let app_handle = app.handle().clone();
                app.dialog()
                    .message(message)
                    .title("Kestral failed to start")
                    .kind(MessageDialogKind::Error)
                    .show(move |_| app_handle.exit(1));
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            available_capabilities_for,
            validate_extension_context,
            bootstrap_startup_apps,
            list_routines,
            create_routine,
            set_routine_paused,
            test_routine,
            list_routine_approvals,
            update_routine,
            delete_routine,
            preview_routine,
            resolve_routine_approval,
            attach_chat_artifact,
            clear_secret,
            connect_mcp_server,
            cancel_mcp_connect,
            create_chat_thread,
            list_identities,
            get_thread_identity,
            create_identity,
            delete_identity,
            update_identity,
            bind_thread_identity,
            create_kestral_profile,
            cancel_chat_message,
            transcribe_chat_audio,
            cancel_chat_audio,
            cancel_llm_oauth,
            cancel_surface_action,
            compare_and_update_app_config,
            delete_chat_thread,
            delete_connector_config,
            delete_kestral_profile,
            delete_mcp_server,
            clear_mcp_http_auth_secret,
            disconnect_mcp_server,
            export_portable_profile,
            discover_connector_models_draft,
            get_chat_request_status,
            get_chat_thread,
            get_chat_prompt_preview,
            list_chat_profiles,
            list_chat_model_profiles,
            list_chat_agent_engines,
            set_chat_model_profile,
            set_chat_thread_profile,
            set_chat_agent_engine,
            remove_chat_contribution,
            get_config_storage_info,
            get_active_kestral_profile,
            get_system_reset_status,
            cancel_system_reset,
            dismiss_system_reset_notice,
            get_app_config,
            get_host_config,
            get_portable_recovery_status,
            has_secret,
            check_credential_store,
            has_mcp_http_auth_secret,
            grant_artifact_access,
            grant_file_resource_access,
            set_file_resource_watch,
            list_file_resources,
            list_kestral_profiles,
            list_trusted_file_resources,
            list_apps,
            list_trusted_notices,
            list_chat_threads,
            list_connector_configs,
            list_grants,
            list_mcp_servers,
            list_mcp_export_profiles,
            ledger_records,
            list_artifacts,
            purge_artifact,
            artifact_retention,
            set_artifact_retention,
            list_app_artifacts,
            app_surface_events,
            event_inbox_status,
            drain_event_inbox,
            get_surface_ui,
            get_surface_state,
            managed_data_request,
            open_surface,
            close_surface,
            list_installed_apps,
            list_publisher_trust,
            list_managed_app_revisions,
            inspect_package,
            inspect_git_package,
            import_portable_profile,
            plan_managed_app_transition,
            apply_managed_app_transition,
            install_app,
            set_app_enabled,
            trust_publisher_key,
            uninstall_app,
            put_secret,
            put_mcp_http_auth_secret,
            put_surface_state,
            request_app_grants,
            request_manifest_grant,
            list_package_permission_requests,
            request_package_permission,
            submit_permission_proposal,
            request_system_reset,
            rename_chat_thread,
            submit_action,
            submit_action_with_progress,
            revoke_grant,
            revoke_publisher_key,
            issue_editor_grant,
            replace_grant,
            resolve_approval,
            list_timed_out_requests,
            dismiss_timed_out_request,
            resolve_install_approval,
            resolve_llm_oauth_prompt,
            register_file_resource,
            send_chat_message,
            start_llm_oauth,
            test_connector_config,
            start_mcp_gateway,
            stop_mcp_gateway,
            mcp_gateway_status,
            mcp_export_recent_activity,
            remove_file_resource,
            update_app_config,
            update_host_config,
            upsert_connector_config,
            upsert_mcp_server,
            upsert_mcp_export_profile,
            list_mcp_shareable_capabilities,
            set_mcp_export_enabled,
            delete_mcp_export_profile,
            rotate_mcp_export_token,
            revoke_mcp_export_token,
            has_mcp_export_token,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod tests;
