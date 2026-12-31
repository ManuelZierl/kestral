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

mod agent_account;
mod agent_worker;
mod agent_worker_protocol;
mod app_data;
mod app_files;
mod app_lifecycle;
pub mod app_manager;
mod approval_facts;
mod approval_inbox;
mod artifacts_app;
mod atomic_json;
pub mod chat_app;
mod chat_attachments;
mod chat_documents;
mod chat_import;
pub mod chat_model_profiles;
mod chat_operations;
mod chat_runtime;
mod chat_search;
pub mod chat_store;
mod chat_threads;
mod chrome;
mod command_error;
use command_error::CommandError;
pub mod config;
mod dictation;
mod downloads;
mod egress;
mod file_resources;
mod git_source;
mod grants;
pub(crate) mod host_paths;
pub mod identities;
pub mod identity;
mod invocation_executor;
mod kernel_access;
mod kernel_state;
mod llm_client;
pub mod llm_provider;
mod managed_data;
pub mod mcp;
pub mod mcp_export;
pub mod mcp_gateway;
mod memory_contract;
mod microphone;
mod model_facts;
mod node_worker;
mod startup;
use startup::Startup;
mod owner_calls;
mod permissions_app;
mod portable;
mod profile_migration;
// Generic capability-provider fixture for in-crate and integration tests.
pub mod package;
pub(crate) mod profiles;
mod provider_settings;
pub mod publisher_trust;
mod read_aloud;
pub mod remote_api;
mod remote_auth;
mod routines;
mod startup_grants;
mod stored_files;
mod surface_actions;
mod surface_files;
mod surface_state;
pub mod surface_ui;
mod system_reset;
#[cfg(any(test, feature = "test-fixtures"))]
pub mod test_app;
mod tool_mapping;
mod usage;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use chat_store::{ChatStore, ChatThread, ChatThreadSummary};
use chat_threads::AttachChatArtifactResult;
use config::{
    CompareAppConfigResult, ConnectionTestResult, ConnectorConfigView, ConnectorProbe, HostConfig,
    HostConfigService, McpExportProfileView, McpServerConfigView, ModelListResult,
};
use file_resources::{
    file_resource_grant_request, file_resource_registry_path, FileResourceGrantOperation,
    FileResourceRegistryService, FileResourceView, FileResourceWatcher, TrustedFileResourceView,
};
use mcp::{sign_in::McpSignInRequest, McpConnections, McpServerStatusView};
use mcp_gateway::{AuditLog, BearerProfileAuth, GatewayContext, RunningGateway};
use serde::Serialize;
use serde_json::Value;
use tauri::ipc::{Channel, CommandArg, CommandItem, InvokeError};
use tauri::Runtime;
use tauri::{Emitter, Manager, State};

use app_host_kernel::ids::{
    AppId, ArtifactId, ExtensionPointName, GrantId, ResourceId, RunId, SurfaceName,
};
use app_host_kernel::kernel::{CapabilityUseView, Kernel, SurfaceActionOutcome};
use app_host_kernel::manifest::GrantRequest;
use app_host_kernel::primitives::artifact::Artifact;
use app_host_kernel::primitives::grant::{Grant, GrantStatus, GrantStatusView};
use app_host_kernel::primitives::surface::ActionIntent;
use app_host_kernel::schema::{validate_against_schema, SchemaViolation};
use app_host_kernel::services::ledger::{LedgerEvent, LedgerRecord};
use app_host_kernel::services::registry::InstalledApp;
use app_host_kernel::services::router::{AppEventEnvelope, EventInboxStatus};
use app_host_kernel::services::surfaces::SurfaceBinding;
use app_host_kernel::JsonObject;

use grants::{GrantEditorRequest, PermissionProposalSubmission};
use host_paths::HostPaths;
use kernel_access::{with_kernel_blocking, with_kernel_now};
use profiles::{ProfileIdentity, ProfileRecord, ProfileRegistryService, ProfileView};
use surface_ui::{SurfaceUiRegistry, SurfaceUiView};

use app_manager::{
    AppManager, AppStatusView, ManagedAppTransitionPlan, ManagedAppTransitionRequest,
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
    PendingApprovals, PendingOAuthSessions, ShellChrome, TrustedNoticeRecord, TrustedNoticeStore,
    CHROME_OAUTH_EVENT,
};

/// Composition root: it owns the shared state and wires the services together.
/// Locks nest in one order, documented under "Lock order" in
/// `docs/architecture.md`; in particular, never wait for the kernel while
/// holding any lock that comes after it.
pub(crate) struct Host {
    /// Narrow handles over the shared state below: an operation receives one of
    /// these, or the exact stores it needs. Only the command adapters in this file
    /// and startup see the whole Host.
    chat: Arc<chat_runtime::ChatHost>,
    routines: Arc<routines::RoutineHost>,
    dictation: Arc<owner_calls::OwnerCalls>,
    read_aloud: Arc<owner_calls::OwnerCalls>,
    pub(crate) identities: Arc<identities::IdentityHost>,
    lifecycle: Arc<app_lifecycle::LifecycleHost>,
    kernel: Arc<Mutex<Kernel>>,
    config: Arc<Mutex<HostConfigService>>,
    usage: Arc<usage::UsageStore>,
    chat_store: Arc<Mutex<ChatStore>>,
    chat_operations: Arc<chat_operations::ChatOperations>,
    microphone: Arc<microphone::MicrophoneGate>,
    pending: Arc<PendingApprovals>,
    oauth: Arc<PendingOAuthSessions>,
    notices: Arc<Mutex<TrustedNoticeStore>>,
    profiles: Arc<Mutex<ProfileRegistryService>>,
    startup: Startup,
    permission_memory: Arc<startup_grants::PermissionMemory>,
    mcp_export_transition: tauri::async_runtime::Mutex<()>,
    mcp_connections: Arc<McpConnections>,
    mcp_sign_ins: Arc<mcp::sign_in::McpSignIns>,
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
    /// Files that open surfaces are handing to their own backends.
    surface_files: Arc<surface_files::SurfaceFiles>,
    /// Bounded app-owned domain data for backend-free packages. Access is
    /// scoped either by a live surface binding or a generated read capability.
    managed_data: Arc<Mutex<managed_data::ManagedDataStore>>,
    /// Third-party app lifecycle (install/enable/disable/uninstall). Bundled
    /// apps are not managed here.
    app_manager: Arc<Mutex<AppManager>>,
    managed_app_transition: Arc<tokio::sync::Mutex<()>>,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
enum ChatStreamEventKind {
    LlmStreamStart,
    LlmStreamDelta,
    /// The model waits for an app; `content` is the app's ID.
    AppCall,
    /// Earlier messages are being summarized before the reply starts.
    Summarizing,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ChatStreamEvent {
    kind: ChatStreamEventKind,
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

/// Install the bundled startup apps. Called by the frontend once its trusted
/// chrome listeners are ready, because installation asks the user to confirm
/// each requested grant.
#[tauri::command]
async fn bootstrap_startup_apps(host: HostState<'_>) -> Result<(), String> {
    let owner = host.inner().clone();
    let attempt = host
        .startup
        .join(async move { startup::initialize(owner).await })?;
    Startup::result(attempt).await
}

#[tauri::command]
async fn list_routines(host: HostState<'_>) -> Result<Vec<routines::Routine>, String> {
    let host = host.routines.clone();
    routines::blocking(move || routines::list(&host)).await
}

#[tauri::command]
async fn create_routine(host: HostState<'_>, request: routines::RoutineSpec) -> Result<(), String> {
    routines::create(host.routines.clone(), request).await
}

#[tauri::command]
async fn update_routine(
    host: HostState<'_>,
    id: String,
    request: routines::RoutineSpec,
) -> Result<(), String> {
    routines::update(host.routines.clone(), id, request).await
}

#[tauri::command]
async fn delete_routine(host: HostState<'_>, id: String) -> Result<(), String> {
    let host = host.routines.clone();
    routines::blocking(move || routines::delete(&host, &id)).await
}

#[tauri::command]
async fn preview_routine(
    host: HostState<'_>,
    request: routines::RoutineSpec,
) -> Result<routines::Preview, String> {
    routines::preview(host.routines.clone(), request).await
}

#[tauri::command]
async fn set_routine_paused(host: HostState<'_>, id: String, paused: bool) -> Result<(), String> {
    let host = host.routines.clone();
    routines::blocking(move || routines::pause(&host, &id, paused)).await
}

#[tauri::command]
async fn test_routine(host: HostState<'_>, id: String) -> Result<(), String> {
    let host = host.routines.clone();
    routines::blocking(move || routines::test(&host, &id)).await
}

#[tauri::command]
async fn list_notice_channels(
    host: HostState<'_>,
) -> Result<Vec<routines::notices::NoticeChannel>, String> {
    let host = host.routines.clone();
    routines::blocking(move || routines::notices::channels(&host)).await
}

#[tauri::command]
async fn send_test_notice(host: HostState<'_>, app_id: AppId) -> Result<String, String> {
    let host = host.routines.clone();
    routines::blocking(move || routines::notices::test(&host, app_id)).await
}

#[tauri::command]
async fn get_push_status(
    host: HostState<'_>,
    app_id: AppId,
) -> Result<routines::notices::PushStatus, String> {
    let host = host.routines.clone();
    routines::blocking(move || routines::notices::push_status(&host, app_id)).await
}

#[tauri::command]
async fn add_push_device(
    host: HostState<'_>,
    app_id: AppId,
    name: String,
    subscription: routines::notices::PushSubscription,
) -> Result<routines::notices::PushStatus, String> {
    let host = host.routines.clone();
    routines::blocking(move || routines::notices::add_push(&host, app_id, name, subscription)).await
}

#[tauri::command]
async fn remove_push_device(
    host: HostState<'_>,
    app_id: AppId,
    id: String,
) -> Result<routines::notices::PushStatus, String> {
    let host = host.routines.clone();
    routines::blocking(move || routines::notices::remove_push(&host, app_id, id)).await
}

#[tauri::command]
async fn list_routine_approvals(host: HostState<'_>) -> Result<Vec<routines::Pending>, String> {
    let host = host.routines.clone();
    routines::blocking(move || routines::approvals(&host)).await
}

#[tauri::command]
async fn resolve_routine_approval(
    host: HostState<'_>,
    run_id: RunId,
    approved: bool,
) -> Result<(), String> {
    let host = host.routines.clone();
    routines::blocking(move || routines::resolve(&host, run_id, approved)).await
}

#[tauri::command]
async fn attach_chat_artifact(
    host: HostState<'_>,
    thread_id: String,
    artifact_id: app_host_kernel::ids::ArtifactId,
    title: String,
) -> Result<AttachChatArtifactResult, String> {
    chat_threads::attach_artifact(&host.chat, thread_id, artifact_id, title).await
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
    mcp_export::lifecycle::upsert_profile(
        &host.kernel,
        &host.config,
        &host.mcp_export_transition,
        profile,
    )
    .await
}

#[tauri::command]
async fn list_mcp_shareable_capabilities(
    host: HostState<'_>,
) -> Result<Vec<config::McpExportedCapability>, String> {
    with_kernel_blocking(host.kernel.clone(), |kernel| {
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
    mcp_export::lifecycle::set_enabled(
        &host.kernel,
        &host.config,
        &host.mcp_export_transition,
        host.permission_memory.clone(),
        profile_id,
        enabled,
    )
    .await
}

#[tauri::command]
async fn delete_mcp_export_profile(host: HostState<'_>, profile_id: String) -> Result<(), String> {
    mcp_export::lifecycle::delete_profile(
        &host.kernel,
        &host.config,
        &host.mcp_export_transition,
        profile_id,
    )
    .await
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
) -> Result<portable::PortableExportResult, CommandError> {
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
    provider_settings::update_host_config(&host.chat, patch).await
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
    let manifest = with_kernel_blocking(host.kernel.clone(), move |kernel| {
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
    let manifest = with_kernel_blocking(host.kernel.clone(), move |kernel| {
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

#[tauri::command]
async fn get_chat_prompt_preview(
    host: HostState<'_>,
    candidate_config: Option<app_host_kernel::JsonObject>,
    thread_id: Option<String>,
) -> Result<ChatPromptPreview, String> {
    chat_threads::prompt_preview(&host.chat, candidate_config, thread_id).await
}

#[tauri::command]
async fn list_chat_profiles(
    host: HostState<'_>,
) -> Result<Vec<crate::chat_store::ChatProfileView>, String> {
    with_kernel_blocking(host.kernel.clone(), |kernel| {
        Ok(chat_app::list_available_profiles(kernel))
    })
    .await
}

#[tauri::command]
async fn list_chat_model_profiles(
    host: HostState<'_>,
) -> Result<Vec<crate::chat_model_profiles::ChatModelProfileView>, String> {
    chat_threads::list_model_profiles(&host.chat).await
}

#[tauri::command]
async fn list_chat_agent_engines(
    host: HostState<'_>,
) -> Result<Vec<crate::chat_store::ChatAgentEngineView>, String> {
    with_kernel_blocking(host.kernel.clone(), |kernel| {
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
    chat_threads::set_agent_engine(&host.chat, thread_id, app_id).await
}

#[tauri::command]
async fn set_chat_model_profile(
    host: HostState<'_>,
    thread_id: String,
    profile_ref: Option<String>,
) -> Result<crate::chat_store::ChatThread, String> {
    chat_threads::set_model_profile(&host.chat, thread_id, profile_ref).await
}

#[tauri::command]
async fn set_chat_thread_profile(
    host: HostState<'_>,
    thread_id: String,
    app_id: String,
    profile_name: String,
) -> Result<crate::chat_store::ChatThread, String> {
    chat_threads::set_assistant_profile(&host.chat, thread_id, app_id, profile_name).await
}

#[tauri::command]
async fn remove_chat_contribution(
    host: HostState<'_>,
    thread_id: String,
    source_app_id: String,
    kind: crate::chat_store::ChatContributionKind,
    item_id: String,
) -> Result<crate::chat_store::ChatThread, String> {
    chat_threads::remove_contribution(&host.chat, thread_id, source_app_id, kind, item_id).await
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
    provider_settings::upsert_connector(&host.chat, connector, acknowledge_data_egress).await
}

#[tauri::command]
async fn delete_connector_config(host: HostState<'_>, connector_id: String) -> Result<(), String> {
    provider_settings::delete_connector(&host.chat, connector_id).await
}

#[tauri::command]
async fn put_secret(
    host: HostState<'_>,
    owner: AppId,
    secret_name: String,
    value: String,
) -> Result<(), String> {
    let _transition_guard = host.managed_app_transition.lock().await;
    app_lifecycle::require_secret_owner(&host.lifecycle, &owner).await?;
    let config = host.config.clone();
    provider_settings::with_provider_change(
        host.chat.clone(),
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
/// before anyone types one.
#[tauri::command]
fn check_credential_store(host: HostState<'_>) -> Result<Option<String>, String> {
    let config = host
        .config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?;
    Ok(config.require_credential_store().err())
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

#[tauri::command]
async fn remove_file_resource(host: HostState<'_>, resource_id: ResourceId) -> Result<(), String> {
    let _transition_guard = host.file_resource_transition.lock().await;
    host.file_resources
        .lock()
        .map_err(|_| "file resource registry lock poisoned".to_string())?
        .begin_removal(&resource_id)?;
    let resource_id_for_kernel = resource_id.clone();
    with_kernel_blocking(host.kernel.clone(), move |kernel| {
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
        grants::issue_grant_phased(
            &host.kernel,
            &host.identities.store,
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
    grants::grant_artifact_access(&host.kernel, holder, target).await
}

#[tauri::command]
async fn clear_secret(
    host: HostState<'_>,
    owner: AppId,
    secret_name: String,
) -> Result<(), String> {
    let _transition_guard = host.managed_app_transition.lock().await;
    app_lifecycle::require_secret_owner(&host.lifecycle, &owner).await?;
    let config = host.config.clone();
    provider_settings::with_provider_change(
        host.chat.clone(),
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
    config::validate_base_url(&base_url)?;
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
    with_kernel_now(&host.kernel, |kernel| {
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
    with_kernel_blocking(host.kernel.clone(), move |kernel| {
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
    with_kernel_blocking(host.kernel.clone(), move |kernel| {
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
    with_kernel_now(&host.kernel, |kernel| {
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
            .map(|GrantStatusView { grant, status }| GrantView {
                holder_display_name: display_names
                    .get(&grant.holder)
                    .cloned()
                    .unwrap_or_else(|| grant.holder.as_str().to_string()),
                grant,
                status,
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
    with_kernel_now(&host.kernel, |kernel| Ok(kernel.records().to_vec()))
}

#[tauri::command]
async fn artifact_retention(host: HostState<'_>) -> Result<BTreeMap<String, u32>, String> {
    with_kernel_blocking(host.kernel.clone(), |kernel| {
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
    let files = host.surface_files.clone();
    with_kernel_blocking(host.kernel.clone(), move |kernel| {
        kernel
            .apply_artifact_retention(Some((kind, days)))
            .map_err(|e| e.to_string())?;
        collect_artifact_files(&files, kernel);
        Ok(())
    })
    .await
}

#[tauri::command]
async fn purge_artifact(host: HostState<'_>, artifact_id: ArtifactId) -> Result<Artifact, String> {
    let files = host.surface_files.clone();
    with_kernel_blocking(host.kernel.clone(), move |kernel| {
        let purged = kernel
            .purge_artifact(&artifact_id)
            .map_err(|error| error.to_string())?;
        collect_artifact_files(&files, kernel);
        Ok(purged)
    })
    .await
}

/// A failure only delays this to the next change or start.
fn collect_artifact_files(files: &surface_files::SurfaceFiles, kernel: &Kernel) {
    if let Err(error) = files.app_files.collect(kernel) {
        eprintln!("could not delete the files of removed artifacts: {error}");
    }
}

/// One file an app created, for a preview or a download.
#[tauri::command]
async fn get_artifact_file(
    host: HostState<'_>,
    artifact_id: ArtifactId,
    sha256: String,
) -> Result<app_files::ArtifactFileContent, String> {
    let artifact = with_kernel_blocking(host.kernel.clone(), move |kernel| {
        kernel
            .artifact(&artifact_id)
            .cloned()
            .map_err(|error| error.to_string())
    })
    .await?;
    let files = host.surface_files.clone();
    tauri::async_runtime::spawn_blocking(move || files.app_files.read(&artifact, &sha256))
        .await
        .map_err(|error| format!("file task failed: {error}"))?
}

#[tauri::command]
fn list_artifacts(host: HostState<'_>) -> Result<Vec<Artifact>, CommandError> {
    with_kernel_now(&host.kernel, |kernel| {
        Ok(kernel.artifacts().cloned().collect())
    })
}

/// A sandboxed app surface reads only ITS OWN artifacts. Scoped by
/// kernel-written provenance (`produced_by`), which apps cannot forge — the
/// bridge never hands a surface another app's artifacts.
#[tauri::command]
fn list_app_artifacts(host: HostState<'_>, app_id: AppId) -> Result<Vec<Artifact>, CommandError> {
    with_kernel_now(&host.kernel, |kernel| {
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
    with_kernel_now(&host.kernel, |kernel| {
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
    with_kernel_now(&host.kernel, |kernel| {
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
    with_kernel_now(&host.kernel, |kernel| {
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
    grants::request_app_grants(&host.kernel, &host.identities.store, app_id).await
}

#[tauri::command]
async fn request_manifest_grant(
    host: HostState<'_>,
    app_id: AppId,
    request: GrantRequest,
) -> Result<(), String> {
    grants::request_manifest_grant(&host.kernel, &host.identities.store, app_id, request).await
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
    grants::issue_grant_phased(&host.kernel, &host.identities.store, holder, request).await
}

#[tauri::command]
async fn issue_editor_grant(
    host: HostState<'_>,
    request: GrantEditorRequest,
) -> Result<(), String> {
    grants::issue_editor_grant(
        &host.kernel,
        &host.identities.store,
        &host.file_resources,
        request,
    )
    .await
}

#[tauri::command]
async fn replace_grant(
    host: HostState<'_>,
    grant_id: GrantId,
    request: GrantEditorRequest,
) -> Result<(), String> {
    grants::replace_grant(
        &host.kernel,
        &host.identities.store,
        &host.file_resources,
        host.permission_memory.clone(),
        grant_id,
        request,
    )
    .await
}

#[tauri::command]
async fn submit_permission_proposal(
    host: HostState<'_>,
    artifact_id: ArtifactId,
) -> Result<PermissionProposalSubmission, String> {
    grants::submit_permission_proposal(&host.kernel, &host.identities.store, artifact_id).await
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
    let servers = host
        .config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?
        .list_mcp_servers();
    servers
        .into_iter()
        .map(|server| {
            Ok(McpServerStatusView {
                connected: host.mcp_connections.is_active(&server.id)?,
                access: host
                    .kernel
                    .try_lock()
                    .ok()
                    .and_then(|kernel| mcp::tool_access(&kernel, &server.id)),
                sign_in: host.mcp_sign_ins.status(&server.id, &server.transport),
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
    let leaving = host.mcp_sign_ins.leaving(&server.id);
    let mut config = host
        .config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?;
    let previous = config.mcp_server(&server.id);
    let saved = config.upsert_mcp_server(server)?;
    drop(config);
    // A different command or address is a different server: whatever another
    // app could do with the old one is not offered for it.
    if previous.is_some_and(|previous| previous.transport != saved.transport) {
        if let Some(leaving) = leaving {
            host.mcp_sign_ins.forget(leaving);
        }
        mcp::remembered_access::forget(host.paths.root(), &saved.id)?;
    }
    Ok(saved)
}

#[tauri::command]
fn delete_mcp_server(host: HostState<'_>, server_id: String) -> Result<(), String> {
    let _reservation = host.mcp_connections.reserve(&server_id)?;
    let leaving = host.mcp_sign_ins.leaving(&server_id);
    host.config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?
        .delete_mcp_server(&server_id)?;
    if let Some(leaving) = leaving {
        host.mcp_sign_ins.forget(leaving);
    }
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

/// Find out where to sign in. The page opens only when the owner asks for it.
/// Allowed while the server is connected: its tools then use the new sign-in.
#[tauri::command]
async fn start_mcp_sign_in(
    host: HostState<'_>,
    server_id: String,
) -> Result<McpSignInRequest, String> {
    let sign_ins = host.mcp_sign_ins.clone();
    tauri::async_runtime::spawn_blocking(move || sign_ins.start(&server_id))
        .await
        .map_err(|error| format!("MCP sign-in task failed: {error}"))?
}

#[tauri::command]
fn cancel_mcp_sign_in(host: HostState<'_>, server_id: String) {
    host.mcp_sign_ins.cancel(&server_id);
}

/// Returns whether the provider confirmed that the access is over.
#[tauri::command]
async fn sign_out_mcp_server(host: HostState<'_>, server_id: String) -> Result<bool, String> {
    let reservation = host.mcp_connections.reserve(&server_id)?;
    let sign_ins = host.mcp_sign_ins.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _reservation = reservation;
        sign_ins.sign_out(&server_id)
    })
    .await
    .map_err(|error| format!("MCP sign-out task failed: {error}"))?
}

/// What the owner enters at a provider to get a client ID for Kestral.
#[tauri::command]
fn get_mcp_sign_in_return_address(host: HostState<'_>) -> String {
    host.mcp_sign_ins.return_address()
}

#[tauri::command]
async fn connect_mcp_server(
    host: HostState<'_>,
    server_id: String,
    allow_unsafe_stdio: bool,
) -> Result<(), CommandError> {
    mcp::lifecycle::connect(
        host.kernel.clone(),
        host.config.clone(),
        host.mcp_connections.clone(),
        host.mcp_sign_ins.clone(),
        host.paths.root().to_path_buf(),
        server_id,
        allow_unsafe_stdio,
    )
    .await
}

#[tauri::command]
fn cancel_mcp_connect(host: HostState<'_>, server_id: String) -> Result<(), String> {
    host.mcp_connections.cancel_connect(&server_id)
}

#[tauri::command]
async fn disconnect_mcp_server(host: HostState<'_>, server_id: String) -> Result<(), String> {
    mcp::lifecycle::disconnect(
        host.kernel.clone(),
        host.mcp_connections.clone(),
        host.surface_ui.clone(),
        host.paths.root().to_path_buf(),
        server_id,
    )
    .await
}

#[tauri::command]
async fn open_surface(
    host: HostState<'_>,
    app_id: AppId,
    surface: SurfaceName,
) -> Result<SurfaceBinding, String> {
    with_kernel_blocking(host.kernel.clone(), move |kernel| {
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
    let files = host.surface_files.clone();
    with_kernel_blocking(host.kernel.clone(), move |kernel| {
        kernel.close_surface(&binding);
        files.release(&binding);
        Ok(())
    })
    .await
}

// -- App manager (install / inspect / lifecycle) ------------------------------

/// The full manager list: bundled apps (read-only) plus every managed app.
#[tauri::command]
fn list_installed_apps(host: HostState<'_>) -> Result<Vec<AppStatusView>, CommandError> {
    app_lifecycle::status_views_now(&host.lifecycle)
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
    app_lifecycle::install_app(&host.lifecycle, staged_id, package_digest).await
}

/// Enable or disable a managed app. Enabling may prompt for grants.
#[tauri::command]
async fn set_app_enabled(
    host: HostState<'_>,
    app_id: String,
    enabled: bool,
) -> Result<Vec<AppStatusView>, String> {
    app_lifecycle::set_app_enabled(&host.lifecycle, app_id, enabled).await
}

/// Uninstall a managed app, purging secrets / app data per the user's choice.
#[tauri::command]
async fn uninstall_app(
    host: HostState<'_>,
    app_id: String,
    purge_secrets: bool,
    purge_data: bool,
) -> Result<Vec<AppStatusView>, String> {
    app_lifecycle::uninstall_app(&host.lifecycle, app_id, purge_secrets, purge_data).await
}

#[tauri::command]
fn plan_managed_app_transition(
    host: HostState<'_>,
    request: ManagedAppTransitionRequest,
) -> Result<ManagedAppTransitionPlan, CommandError> {
    app_lifecycle::plan_transition(&host.lifecycle, request)
}

#[tauri::command]
async fn apply_managed_app_transition(
    host: HostState<'_>,
    transition_id: String,
) -> Result<Vec<AppStatusView>, String> {
    app_lifecycle::apply_transition(&host.lifecycle, transition_id).await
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
fn put_chat_import_part(
    host: HostState<'_>,
    part: chat_import::ChatImportPart,
) -> Result<(), String> {
    host.chat
        .chat_imports
        .append(part, std::time::Instant::now())
}

#[tauri::command]
async fn finish_chat_import(
    host: HostState<'_>,
    request: chat_import::ChatImportRequest,
) -> Result<chat_import::ChatImportResult, String> {
    chat_import::finish(&host.chat, request).await
}

#[tauri::command]
fn list_chat_imports(host: HostState<'_>) -> Result<Vec<chat_import::ChatImportView>, String> {
    host.chat.store().map(|store| chat_import::list(&store))
}

/// Delete the chats of one import, except those continued since.
#[tauri::command]
async fn undo_chat_import(
    host: HostState<'_>,
    import_id: String,
) -> Result<chat_import::ChatImportUndone, String> {
    chat_import::undo(&host.chat, import_id).await
}

#[tauri::command]
async fn search_chats(
    host: HostState<'_>,
    search: chat_search::ChatSearch,
) -> Result<chat_search::ChatSearchPage, String> {
    let store = host.chat_store.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let store = store
            .lock()
            .map_err(|_| "chat store lock poisoned".to_string())?;
        chat_search::search(store.threads(), &search)
    })
    .await
    .map_err(|error| format!("the search stopped: {error}"))?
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
    chat_threads::create_thread(&host.chat, agent_engine).await
}

#[tauri::command]
async fn list_identities(host: HostState<'_>) -> Result<Vec<identities::IdentityView>, String> {
    identities::list_views(&host.identities).await
}

#[tauri::command]
async fn get_thread_identity(
    host: HostState<'_>,
    thread_id: String,
) -> Result<identities::ThreadIdentityView, String> {
    identities::thread_view(&host.chat, &thread_id).await
}

#[tauri::command]
async fn create_identity(
    host: HostState<'_>,
    request: identities::IdentitySpec,
) -> Result<(), String> {
    identities::create(host.identities.clone(), request)
        .await
        .map(|_| ())
}

#[tauri::command]
async fn update_identity(
    host: HostState<'_>,
    id: String,
    request: identities::IdentitySpec,
) -> Result<(), String> {
    identities::update(host.identities.clone(), id, request)
        .await
        .map(|_| ())
}

#[tauri::command]
async fn delete_identity(host: HostState<'_>, id: String) -> Result<(), String> {
    identities::delete(host.identities.clone(), host.routines.clone(), id).await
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
        Some(identities::get(&host.identities.store, &identity_id)?.id)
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
    chat_threads::delete_thread(&host.chat, thread_id).await
}

/// Upload one part of an image for the message being written.
#[tauri::command]
async fn put_chat_image_part(
    host: HostState<'_>,
    thread_id: String,
    upload_id: String,
    part: chat_attachments::ChatImagePart,
) -> Result<chat_attachments::ChatImageUpload, String> {
    chat_attachments::put_image_part(&host.chat, thread_id, upload_id, part).await
}

#[tauri::command]
fn cancel_chat_image_upload(host: HostState<'_>, upload_id: String) {
    chat_attachments::cancel_upload(&host.chat, &upload_id);
}

#[tauri::command]
async fn remove_chat_attachment(
    host: HostState<'_>,
    thread_id: String,
    sha256: String,
) -> Result<ChatThread, String> {
    chat_attachments::remove(&host.chat, thread_id, sha256).await
}

#[tauri::command]
async fn restore_chat_attachments(
    host: HostState<'_>,
    thread_id: String,
    message_id: String,
) -> Result<ChatThread, String> {
    chat_attachments::restore(&host.chat, thread_id, message_id).await
}

#[tauri::command]
async fn get_chat_attachment(
    host: HostState<'_>,
    thread_id: String,
    sha256: String,
) -> Result<chat_attachments::ChatAttachmentContent, String> {
    chat_attachments::read(&host.chat, thread_id, sha256).await
}

/// Hand over one part of a document. Returns the bytes received so far.
#[tauri::command]
fn put_chat_document_part(
    host: HostState<'_>,
    thread_id: String,
    upload_id: String,
    part: chat_documents::ChatDocumentPart,
) -> Result<usize, String> {
    chat_documents::put_part(&host.chat, &thread_id, &upload_id, &part)
}

/// Let the app that reads documents add a complete upload to the draft.
#[tauri::command]
async fn add_chat_document(
    host: HostState<'_>,
    thread_id: String,
    upload_id: String,
) -> Result<ChatThread, String> {
    chat_documents::add(&host.chat, thread_id, upload_id).await
}

#[tauri::command]
fn get_chat_document_progress(
    host: HostState<'_>,
    upload_id: String,
) -> Option<chat_documents::ChatDocumentProgress> {
    host.surface_files.documents.progress(&upload_id)
}

#[tauri::command]
fn cancel_chat_document(host: HostState<'_>, upload_id: String) {
    host.surface_files.documents.cancel(&upload_id);
}

#[tauri::command]
async fn get_chat_document_app(
    host: HostState<'_>,
    thread_id: String,
    name: String,
) -> Result<Option<chat_documents::ChatDocumentApp>, String> {
    chat_documents::app_for(&host.chat, &thread_id, &name).await
}

/// How much of the conversation the next request of a thread carries.
#[tauri::command]
async fn get_chat_context(
    host: HostState<'_>,
    thread_id: String,
) -> Result<chat_runtime::long_chats::ChatContextView, String> {
    chat_runtime::long_chats::view(&host.chat, thread_id).await
}

/// Every configured model provider with who pays for it.
fn usage_profiles(host: &Host) -> Result<Vec<usage::UsageProfile>, String> {
    let config = host
        .config
        .lock()
        .map_err(|_| "config lock poisoned".to_string())?;
    config
        .list_connector_configs()
        .iter()
        .map(|connector| {
            let profile = config.llm_profile(&connector.id)?;
            Ok(usage::UsageProfile {
                billing: usage::Billing::of(profile.kind, profile.egress_zone),
                id: profile.connector_id,
            })
        })
        .collect()
}

#[tauri::command]
fn get_usage(host: HostState<'_>, range: usage::UsageRange) -> Result<usage::UsageReport, String> {
    usage::report(&host.usage, usage_profiles(&host)?, range, usage::now().1)
}

#[tauri::command]
fn get_usage_export(
    host: HostState<'_>,
    from: chrono::NaiveDate,
    to: chrono::NaiveDate,
) -> Result<String, String> {
    Ok(usage::csv(&host.usage.records(from, to)?))
}

#[tauri::command]
fn clear_usage(host: HostState<'_>) -> Result<(), String> {
    host.usage.clear()
}

#[tauri::command]
fn set_usage_budget(
    host: HostState<'_>,
    profile: String,
    budget: Option<usage::UsageBudget>,
) -> Result<(), String> {
    host.usage.set_budget(&profile, budget)
}

#[tauri::command]
fn allow_usage_over_budget(host: HostState<'_>, profile: String) -> Result<(), String> {
    host.usage.allow_over_budget(&profile, usage::now().1)
}

#[tauri::command]
async fn change_chat_history(
    host: HostState<'_>,
    thread_id: String,
    change: chat_runtime::long_chats::ChatHistoryChange,
) -> Result<ChatThread, String> {
    chat_runtime::long_chats::change(&host.chat, thread_id, change).await
}

#[tauri::command]
async fn get_chat_image_input(
    host: HostState<'_>,
    thread_id: String,
) -> Result<model_facts::ChatImageInput, String> {
    model_facts::image_input(&host.chat, thread_id).await
}

/// Called by the desktop shell when the owner presses Dictate, right before it
/// opens the microphone. Browser clients ask their own browser instead.
#[tauri::command]
fn arm_microphone_capture(host: HostState<'_>) {
    host.microphone.arm(std::time::Instant::now());
}

#[tauri::command]
async fn transcribe_chat_audio(
    host: HostState<'_>,
    provider: AppId,
    request_id: String,
    recording: dictation::Recording,
) -> Result<String, String> {
    let host = host.dictation.clone();
    tauri::async_runtime::spawn_blocking(move || {
        dictation::transcribe(&host, provider, request_id, recording)
    })
    .await
    .map_err(|error| format!("Transcription task failed: {error}"))?
}

#[tauri::command]
async fn cancel_chat_audio(host: HostState<'_>, request_id: String) -> Result<(), String> {
    let owner = host.dictation.clone();
    with_kernel_blocking(host.kernel.clone(), move |kernel| {
        owner.cancel(kernel, &request_id)
    })
    .await
}

#[tauri::command]
async fn synthesize_chat_speech(
    host: HostState<'_>,
    provider: AppId,
    request_id: String,
    part: read_aloud::SpeechPart,
) -> Result<read_aloud::SpeechAudio, String> {
    let calls = host.read_aloud.clone();
    tauri::async_runtime::spawn_blocking(move || {
        read_aloud::synthesize(&calls, provider, request_id, part)
    })
    .await
    .map_err(|error| format!("Reading aloud failed: {error}"))?
}

#[tauri::command]
async fn cancel_chat_speech(host: HostState<'_>, request_id: String) -> Result<(), String> {
    let calls = host.read_aloud.clone();
    with_kernel_blocking(host.kernel.clone(), move |kernel| {
        calls.cancel(kernel, &request_id)
    })
    .await
}

#[tauri::command]
async fn cancel_chat_message(host: HostState<'_>, thread_id: String) -> Result<(), String> {
    let run_ids = host.chat_operations.cancel(&thread_id)?;
    with_kernel_blocking(host.kernel.clone(), move |kernel| {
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
        host.chat.clone(),
        thread_id,
        message,
        request_id,
        on_event,
    )
    .await
}

async fn submit_action_inner(
    host: Arc<Host>,
    binding: SurfaceBinding,
    intent: ActionIntent,
    progress: app_host_kernel::ProgressReporter,
) -> Result<SurfaceActionOutcome, String> {
    surface_actions::submit(
        host.kernel.clone(),
        host.config.clone(),
        binding,
        intent,
        progress,
    )
    .await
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
    with_kernel_blocking(host.kernel.clone(), move |kernel| {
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
    with_kernel_blocking(host.kernel.clone(), move |kernel| {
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
    with_kernel_blocking(host.kernel.clone(), move |kernel| {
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

/// The registered files and folders the app behind an open surface may use.
#[tauri::command]
fn list_surface_file_resources(
    host: HostState<'_>,
    binding: SurfaceBinding,
) -> Result<Vec<file_resources::SurfaceFileResource>, CommandError> {
    let registry = host
        .file_resources
        .lock()
        .map_err(|_| "file resource registry lock poisoned".to_string())?;
    with_kernel_now(&host.kernel, |kernel| {
        kernel
            .require_open_surface(&binding)
            .map_err(|error| error.to_string())?;
        Ok(surface_files::resources_for(
            kernel,
            &registry,
            &binding.app_id,
        ))
    })
}

/// Collect one part of a file for a later action of the same surface.
#[tauri::command]
async fn put_surface_file_part(
    host: HostState<'_>,
    binding: SurfaceBinding,
    part: surface_files::SurfaceFilePart,
) -> Result<surface_files::SurfaceFileStatus, String> {
    let open = binding.clone();
    with_kernel_blocking(host.kernel.clone(), move |kernel| {
        kernel
            .require_open_surface(&open)
            .map_err(|error| error.to_string())
    })
    .await?;
    let host = host.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let status = host.surface_files.append(&binding, &part)?;
        surface_files::release_if_closed(&host.surface_files, &host.kernel, &binding)?;
        Ok(status)
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Read one registered file completely, as one File Broker action of the
/// surface, and hold it for a later action. The surface gets its size and
/// SHA-256, never its content.
#[tauri::command]
async fn read_surface_file(
    host: HostState<'_>,
    binding: SurfaceBinding,
    request: surface_files::SurfaceFileRequest,
) -> Result<SurfaceActionOutcome, String> {
    let host = host.inner().clone();
    let outcome = submit_action_inner(
        host.clone(),
        binding.clone(),
        surface_files::read_intent(&request),
        app_host_kernel::ProgressReporter::default(),
    )
    .await?;
    tauri::async_runtime::spawn_blocking(move || {
        surface_files::keep_read(&host.surface_files, &host.kernel, &binding, outcome)
    })
    .await
    .map_err(|error| error.to_string())?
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
    let memory = host.permission_memory.clone();
    with_kernel_blocking(host.kernel.clone(), move |kernel| {
        memory.revoke(kernel, &grant_id)
    })
    .await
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
            host.permission_memory
                .remember_answers([(prompt, approved)]);
        }
    }
    Ok(resolution)
}

/// Permission requests that were denied because nobody answered in time.
#[tauri::command]
fn list_timed_out_requests(host: HostState<'_>) -> Vec<chrome::ChromeRequest> {
    host.pending.timed_out()
}

/// The complete input of an action awaiting approval, for a dialog whose
/// preview had to be cut. `None` once the request was answered or expired.
#[tauri::command]
fn get_approval_input(host: HostState<'_>, request_id: u64) -> Option<String> {
    host.pending
        .input(request_id)
        .map(|input| approval_facts::pretty(&input))
}

/// What an app's stored entry contains now, for a dialog that decides about
/// access to it. For the owner only: no app command, Run or event carries it.
#[tauri::command]
async fn get_app_data_entry(
    host: HostState<'_>,
    resource_id: String,
) -> Result<managed_data::StoredEntry, String> {
    let store = host.managed_data.clone();
    tokio::task::spawn_blocking(move || {
        // An approval must not wait for an app's own data operation.
        store
            .try_lock()
            .map_or(managed_data::StoredEntry::Unavailable, |store| {
                store.describe_entry(&resource_id)
            })
    })
    .await
    .map_err(|error| format!("app data worker failed: {error}"))
}

#[tauri::command]
fn dismiss_timed_out_request(host: HostState<'_>, request_id: u64) {
    host.pending.dismiss_timed_out(request_id);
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
            host.permission_memory
                .remember_answers(prompt.grants.into_iter().zip(grant_approvals));
        }
    }
    Ok(resolution)
}

#[tauri::command]
async fn start_llm_oauth(host: HostState<'_>, connector_id: String) -> Result<String, String> {
    provider_settings::start_oauth_login(host.chat.clone(), host.oauth.clone(), connector_id)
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
    let usage = Arc::new(usage::UsageStore::open(paths.root())?);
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
    let surface_files = app_manager.surface_files();
    let kernel_invoker =
        agent_worker::KernelInvokerClient::spawn(kernel.clone(), Some(config.clone()));
    kernel_invoker.use_file_resources(file_resources.clone());
    let permission_memory = Arc::new(startup_grants::PermissionMemory::open(
        paths.root().join("declined-permissions.json"),
    )?);
    let mcp_connections = Arc::new(McpConnections::default());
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
    let files = stored_files::StoredFiles::new(paths.root());
    if let Err(error) = files.collect(|| Ok(chat_store.attached_files())) {
        eprintln!("could not delete unused stored files: {error}");
    }
    let chat_store = Arc::new(Mutex::new(chat_store));
    surface_files.app_files.connect(
        chat_store.clone(),
        files.clone(),
        stored_files::StoredFiles::of_artifacts(paths.root()),
    );
    collect_artifact_files(
        &surface_files,
        &*kernel
            .lock()
            .map_err(|_| "kernel lock poisoned".to_string())?,
    );
    let identity_store = Arc::new(Mutex::new(identities));
    let chat_operations = Arc::<chat_operations::ChatOperations>::default();
    let app_manager = Arc::new(Mutex::new(app_manager));
    let managed_app_transition = Arc::new(tokio::sync::Mutex::new(()));
    let identities = Arc::new(identities::IdentityHost {
        kernel: kernel.clone(),
        config: config.clone(),
        kernel_invoker: kernel_invoker.clone(),
        store: identity_store.clone(),
        permission_memory: permission_memory.clone(),
        managed_app_transition: managed_app_transition.clone(),
    });
    let approval_sources = approval_facts::ApprovalSources::default();
    approval_sources.attach(file_resources.clone());
    let routines = Arc::new(routines::RoutineHost {
        store: Mutex::new(routines::Store::open(paths.root())?),
        chrome,
        kernel: kernel.clone(),
        kernel_invoker: kernel_invoker.clone(),
        config: config.clone(),
        identities: identity_store.clone(),
        permission_memory: permission_memory.clone(),
        approval_sources,
        notice_calls: owner_calls::OwnerCalls::new(kernel.clone(), routines::notices::holder(), 8),
    });
    Ok(Arc::new(Host {
        chat: Arc::new(chat_runtime::ChatHost {
            kernel: kernel.clone(),
            kernel_invoker: kernel_invoker.clone(),
            config: config.clone(),
            chat_store: chat_store.clone(),
            chat_operations: chat_operations.clone(),
            file_resources: file_resources.clone(),
            identities: identity_store,
            files,
            image_uploads: Default::default(),
            chat_imports: Default::default(),
            known_models: Default::default(),
            app_files: surface_files.clone(),
            usage: usage.clone(),
        }),
        routines: routines.clone(),
        dictation: Arc::new(owner_calls::OwnerCalls::new(
            kernel.clone(),
            chat_app::chat_app_id(),
            1,
        )),
        read_aloud: Arc::new(owner_calls::OwnerCalls::new(
            kernel.clone(),
            chat_app::chat_app_id(),
            read_aloud::MAX_PARTS,
        )),
        lifecycle: Arc::new(app_lifecycle::LifecycleHost {
            kernel: kernel.clone(),
            kernel_invoker,
            config: config.clone(),
            app_manager: app_manager.clone(),
            surface_ui: surface_ui.clone(),
            identities: identities.clone(),
            routines,
            mcp_connections: mcp_connections.clone(),
            permission_memory: permission_memory.clone(),
            managed_app_transition: managed_app_transition.clone(),
        }),
        identities,
        kernel,
        mcp_sign_ins: Arc::new(mcp::sign_in::McpSignIns::new(config.clone())),
        config,
        usage,
        chat_store,
        chat_operations,
        microphone: Arc::default(),
        pending,
        oauth: Arc::new(PendingOAuthSessions::default()),
        notices,
        profiles,
        file_resources,
        startup: Startup::default(),
        file_resource_watcher: Mutex::new(None),
        mcp_export_transition: tauri::async_runtime::Mutex::new(()),
        mcp_connections,
        permission_memory,
        mcp_gateway: Mutex::new(None),
        mcp_audit: Arc::new(AuditLog::new(Some(paths.mcp_audit_path().to_path_buf()))),
        surface_ui,
        surface_server: Mutex::new(None),
        surface_files,
        surface_state: Arc::new(Mutex::new(surface_state::SurfaceStateStore::new(
            surface_state::data_root(paths.app_records_root()),
        ))),
        managed_data: Arc::new(Mutex::new(managed_data::ManagedDataStore::new(
            managed_data::data_root(paths.app_records_root()),
        ))),
        app_manager,
        managed_app_transition,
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

    let window = tauri::WebviewWindowBuilder::from_config(app, config)
        .map_err(|error| format!("build main window configuration failed: {error}"))?
        .on_download(downloads::handler(app))
        .build()
        .map_err(|error| format!("create main window failed: {error}"))?;
    #[cfg(any(target_os = "linux", windows))]
    microphone::guard(&window, app.state::<Arc<Host>>().microphone.clone())
        .map_err(|error| format!("attach microphone permission handler failed: {error}"))?;
    #[cfg(not(any(target_os = "linux", windows)))]
    let _ = window;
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
            list_notice_channels,
            send_test_notice,
            get_push_status,
            add_push_device,
            remove_push_device,
            list_routine_approvals,
            update_routine,
            delete_routine,
            preview_routine,
            resolve_routine_approval,
            attach_chat_artifact,
            clear_secret,
            start_mcp_sign_in,
            cancel_mcp_sign_in,
            sign_out_mcp_server,
            get_mcp_sign_in_return_address,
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
            arm_microphone_capture,
            transcribe_chat_audio,
            put_chat_image_part,
            cancel_chat_image_upload,
            remove_chat_attachment,
            restore_chat_attachments,
            get_chat_attachment,
            get_chat_image_input,
            get_chat_context,
            change_chat_history,
            get_usage,
            get_usage_export,
            clear_usage,
            set_usage_budget,
            allow_usage_over_budget,
            put_chat_document_part,
            add_chat_document,
            get_chat_document_progress,
            cancel_chat_document,
            get_chat_document_app,
            cancel_chat_audio,
            synthesize_chat_speech,
            cancel_chat_speech,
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
            search_chats,
            put_chat_import_part,
            finish_chat_import,
            list_chat_imports,
            undo_chat_import,
            list_connector_configs,
            list_grants,
            list_mcp_servers,
            list_mcp_export_profiles,
            ledger_records,
            list_artifacts,
            purge_artifact,
            get_artifact_file,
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
            list_surface_file_resources,
            put_surface_file_part,
            read_surface_file,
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
            get_approval_input,
            get_app_data_entry,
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
