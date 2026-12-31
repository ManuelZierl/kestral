// Generated from the Rust commands and types. Do not edit: run
// `cargo test -p host --lib write_typescript_contract -- --ignored`.

import type { JsonObject, JsonValue } from "./api";

export type HostStateScope = "apps" | "artifacts" | "chat" | "config" | "grants" | "mcp-export" | "profiles" | "publisher-trust" | "records" | "routines" | "system-reset";

export interface HostCommands {
  add_chat_document: {
    args: { threadId: string; uploadId: string };
    result: ChatThread;
    refreshes: ["chat"];
  };
  add_push_device: {
    args: { appId: string; name: string; subscription: PushSubscription };
    result: PushStatus;
    refreshes: ["records", "routines"];
  };
  allow_usage_over_budget: {
    args: { profile: string };
    result: void;
  };
  app_surface_events: {
    args: { appId: string };
    result: AppEventEnvelope[];
  };
  apply_managed_app_transition: {
    args: { transitionId: string };
    result: AppStatusView[];
    refreshes: ["apps", "artifacts", "chat", "config", "grants", "records"];
  };
  arm_microphone_capture: {
    args: {};
    result: void;
  };
  artifact_retention: {
    args: {};
    result: Record<string, number>;
  };
  attach_chat_artifact: {
    args: { threadId: string; artifactId: string; title: string };
    result: AttachChatArtifactResult;
    refreshes: ["chat"];
  };
  available_capabilities_for: {
    args: { appId: string };
    result: CapabilityUseView[];
  };
  bind_thread_identity: {
    args: { threadId: string; identityId: string };
    result: void;
    refreshes: ["apps", "chat", "config", "grants", "records"];
  };
  bootstrap_startup_apps: {
    args: {};
    result: void;
    refreshes: ["apps", "artifacts", "chat", "config", "grants", "records"];
  };
  cancel_chat_audio: {
    args: { requestId: string };
    result: void;
    refreshes: ["artifacts", "records"];
  };
  cancel_chat_document: {
    args: { uploadId: string };
    result: void;
  };
  cancel_chat_image_upload: {
    args: { uploadId: string };
    result: void;
  };
  cancel_chat_message: {
    args: { threadId: string };
    result: void;
    refreshes: ["artifacts", "chat", "records"];
  };
  cancel_chat_speech: {
    args: { requestId: string };
    result: void;
    refreshes: ["artifacts", "records"];
  };
  cancel_llm_oauth: {
    args: { sessionId: string };
    result: void;
  };
  cancel_mcp_connect: {
    args: { serverId: string };
    result: void;
  };
  cancel_mcp_sign_in: {
    args: { serverId: string };
    result: void;
  };
  cancel_surface_action: {
    args: { binding: SurfaceBinding; runId: string };
    result: void;
    refreshes: ["artifacts", "records"];
  };
  cancel_system_reset: {
    args: {};
    result: void;
    refreshes: ["system-reset"];
  };
  change_chat_history: {
    args: { threadId: string; change: ChatHistoryChange };
    result: ChatThread;
    refreshes: ["chat"];
  };
  check_credential_store: {
    args: {};
    result: string | null;
  };
  clear_mcp_http_auth_secret: {
    args: { serverId: string };
    result: void;
    refreshes: ["config"];
  };
  clear_secret: {
    args: { owner: string; secretName: string };
    result: void;
    refreshes: ["config"];
  };
  clear_usage: {
    args: {};
    result: void;
  };
  close_surface: {
    args: { binding: SurfaceBinding };
    result: void;
  };
  compare_and_update_app_config: {
    args: { appId: string; expectedConfig: JsonObject; config: JsonObject };
    result: CompareAppConfigResult;
    refreshes: ["config"];
  };
  connect_mcp_server: {
    args: { serverId: string; allowUnsafeStdio: boolean };
    result: void;
    refreshes: ["apps", "artifacts", "chat", "config", "grants", "records"];
  };
  create_chat_thread: {
    args: { agentEngine?: string | null };
    result: ChatThread;
    refreshes: ["chat"];
  };
  create_identity: {
    args: { request: IdentitySpec };
    result: void;
    refreshes: ["apps", "chat", "config", "grants", "records"];
  };
  create_kestral_profile: {
    args: { request: CreateKestralProfileRequest };
    result: ProfileView;
    refreshes: ["profiles"];
  };
  create_routine: {
    args: { request: RoutineSpec };
    result: void;
    refreshes: ["apps", "grants", "records", "routines"];
  };
  delete_chat_thread: {
    args: { threadId: string };
    result: void;
    refreshes: ["chat"];
  };
  delete_connector_config: {
    args: { connectorId: string };
    result: void;
    refreshes: ["config"];
  };
  delete_identity: {
    args: { id: string };
    result: void;
    refreshes: ["apps", "chat", "config", "grants", "records"];
  };
  delete_kestral_profile: {
    args: { profileId: string };
    result: void;
    refreshes: ["profiles"];
  };
  delete_mcp_export_profile: {
    args: { profileId: string };
    result: void;
    refreshes: ["mcp-export"];
  };
  delete_mcp_server: {
    args: { serverId: string };
    result: void;
    refreshes: ["config"];
  };
  delete_routine: {
    args: { id: string };
    result: void;
    refreshes: ["records", "routines"];
  };
  disconnect_mcp_server: {
    args: { serverId: string };
    result: void;
    refreshes: ["apps", "artifacts", "chat", "config", "grants", "records"];
  };
  discover_connector_models_draft: {
    args: { kind: ConnectorKind; baseUrl: string; defaultModel?: string | null; apiKeySecretName?: string | null };
    result: ModelListResult;
  };
  dismiss_system_reset_notice: {
    args: {};
    result: void;
    refreshes: ["system-reset"];
  };
  dismiss_timed_out_request: {
    args: { requestId: number };
    result: void;
  };
  drain_event_inbox: {
    args: { binding: SurfaceBinding };
    result: AppEventEnvelope[];
  };
  event_inbox_status: {
    args: { binding: SurfaceBinding };
    result: EventInboxStatus;
  };
  export_portable_profile: {
    args: { destination: string; replaceExisting?: boolean | null };
    result: PortableExportResult;
  };
  finish_chat_import: {
    args: { request: ChatImportRequest };
    result: ChatImportResult;
    refreshes: ["chat"];
  };
  get_active_kestral_profile: {
    args: {};
    result: ProfileView;
  };
  get_app_config: {
    args: { appId: string };
    result: JsonObject;
  };
  get_app_data_entry: {
    args: { resourceId: string };
    result: StoredEntry;
  };
  get_approval_input: {
    args: { requestId: number };
    result: string | null;
  };
  get_artifact_file: {
    args: { artifactId: string; sha256: string };
    result: ArtifactFileContent;
  };
  get_chat_attachment: {
    args: { threadId: string; sha256: string };
    result: ChatAttachmentContent;
  };
  get_chat_context: {
    args: { threadId: string };
    result: ChatContextView;
  };
  get_chat_document_app: {
    args: { threadId: string; name: string };
    result: ChatDocumentApp | null;
  };
  get_chat_document_progress: {
    args: { uploadId: string };
    result: ChatDocumentProgress | null;
  };
  get_chat_image_input: {
    args: { threadId: string };
    result: ChatImageInput;
  };
  get_chat_prompt_preview: {
    args: { candidateConfig?: JsonObject | null; threadId?: string | null };
    result: ChatPromptPreview;
  };
  get_chat_request_status: {
    args: { threadId: string; requestId: string };
    result: ChatRequestStatus;
  };
  get_chat_thread: {
    args: { threadId: string };
    result: ChatThread;
  };
  get_config_storage_info: {
    args: {};
    result: ConfigStorageInfo;
  };
  get_host_config: {
    args: {};
    result: HostConfig;
  };
  get_mcp_sign_in_return_address: {
    args: {};
    result: string;
  };
  get_portable_recovery_status: {
    args: {};
    result: RecoveryStatus | null;
  };
  get_push_status: {
    args: { appId: string };
    result: PushStatus;
  };
  get_surface_state: {
    args: { binding: SurfaceBinding; key: string };
    result: SurfaceStateEntry;
  };
  get_surface_ui: {
    args: { appId: string; surface: string; remote: boolean };
    result: SurfaceUiView | null;
  };
  get_system_reset_status: {
    args: {};
    result: SystemResetStatus;
  };
  get_thread_identity: {
    args: { threadId: string };
    result: ThreadIdentityView;
  };
  get_usage: {
    args: { range: UsageRange };
    result: UsageReport;
  };
  get_usage_export: {
    args: { from: string; to: string };
    result: string;
  };
  grant_artifact_access: {
    args: { holder: string; target: ArtifactAccessTarget };
    result: void;
    refreshes: ["grants", "records"];
  };
  grant_file_resource_access: {
    args: { holder: string; resourceId: string; operations: FileResourceGrantOperation[] };
    result: void;
    refreshes: ["config", "grants"];
  };
  has_mcp_export_token: {
    args: { profileId: string };
    result: boolean;
  };
  has_mcp_http_auth_secret: {
    args: { serverId: string };
    result: boolean;
  };
  has_secret: {
    args: { owner: string; secretName: string };
    result: boolean;
  };
  import_portable_profile: {
    args: { archivePath: string; target: PortableImportTarget };
    result: PortableImportResult;
    refreshes: ["profiles"];
  };
  inspect_git_package: {
    args: { gitUrl: string };
    result: PackageInspection;
  };
  inspect_package: {
    args: { packageDir: string };
    result: PackageInspection;
  };
  install_app: {
    args: { stagedId: string; packageDigest: string };
    result: AppStatusView[];
    refreshes: ["apps", "artifacts", "chat", "config", "grants", "records"];
  };
  issue_editor_grant: {
    args: { request: GrantEditorRequest };
    result: void;
    refreshes: ["grants", "records"];
  };
  ledger_records: {
    args: {};
    result: LedgerRecord[];
  };
  list_app_artifacts: {
    args: { appId: string };
    result: Artifact[];
  };
  list_apps: {
    args: {};
    result: InstalledAppView[];
  };
  list_artifacts: {
    args: {};
    result: Artifact[];
  };
  list_chat_agent_engines: {
    args: {};
    result: ChatAgentEngineView[];
  };
  list_chat_imports: {
    args: {};
    result: ChatImportView[];
  };
  list_chat_model_profiles: {
    args: {};
    result: ChatModelProfileView[];
  };
  list_chat_profiles: {
    args: {};
    result: ChatProfileView[];
  };
  list_chat_threads: {
    args: {};
    result: ChatThreadSummary[];
  };
  list_connector_configs: {
    args: {};
    result: ConnectorConfigView[];
  };
  list_file_resources: {
    args: {};
    result: FileResourceView[];
  };
  list_grants: {
    args: {};
    result: GrantView[];
  };
  list_identities: {
    args: {};
    result: IdentityView[];
  };
  list_installed_apps: {
    args: {};
    result: AppStatusView[];
  };
  list_kestral_profiles: {
    args: {};
    result: ProfileView[];
  };
  list_managed_app_revisions: {
    args: { appId: string };
    result: AppRevision[];
  };
  list_mcp_export_profiles: {
    args: {};
    result: McpExportProfileView[];
  };
  list_mcp_servers: {
    args: {};
    result: McpServerStatusView[];
  };
  list_mcp_shareable_capabilities: {
    args: {};
    result: McpExportedCapability[];
  };
  list_notice_channels: {
    args: {};
    result: NoticeChannel[];
  };
  list_package_permission_requests: {
    args: {};
    result: PackagePermissionRequest[];
  };
  list_publisher_trust: {
    args: {};
    result: TrustRecord[];
  };
  list_routine_approvals: {
    args: {};
    result: Pending[];
  };
  list_routines: {
    args: {};
    result: Routine[];
  };
  list_surface_file_resources: {
    args: { binding: SurfaceBinding };
    result: SurfaceFileResource[];
  };
  list_timed_out_requests: {
    args: {};
    result: ChromeRequest[];
  };
  list_trusted_file_resources: {
    args: {};
    result: TrustedFileResourceView[];
  };
  list_trusted_notices: {
    args: {};
    result: TrustedNoticeRecord[];
  };
  managed_data_request: {
    args: { binding: SurfaceBinding; request: ManagedDataCommand };
    result: JsonValue;
  };
  mcp_export_recent_activity: {
    args: {};
    result: JsonValue[];
  };
  mcp_gateway_status: {
    args: {};
    result: McpGatewayStatus;
  };
  open_surface: {
    args: { appId: string; surface: string };
    result: SurfaceBinding;
  };
  plan_managed_app_transition: {
    args: { request: ManagedAppTransitionRequest };
    result: ManagedAppTransitionPlan;
  };
  preview_routine: {
    args: { request: RoutineSpec };
    result: Preview;
  };
  purge_artifact: {
    args: { artifactId: string };
    result: Artifact;
    refreshes: ["artifacts"];
  };
  put_chat_document_part: {
    args: { threadId: string; uploadId: string; part: ChatDocumentPart };
    result: number;
  };
  put_chat_image_part: {
    args: { threadId: string; uploadId: string; part: ChatImagePart };
    result: ChatImageUpload;
    refreshes: ["chat"];
  };
  put_chat_import_part: {
    args: { part: ChatImportPart };
    result: void;
  };
  put_mcp_http_auth_secret: {
    args: { serverId: string; value: string };
    result: void;
    refreshes: ["config"];
  };
  put_secret: {
    args: { owner: string; secretName: string; value: string };
    result: void;
    refreshes: ["config"];
  };
  put_surface_file_part: {
    args: { binding: SurfaceBinding; part: SurfaceFilePart };
    result: SurfaceFileStatus;
  };
  put_surface_state: {
    args: { binding: SurfaceBinding; key: string; expectedRevision: number; value?: JsonObject | null };
    result: SurfaceStateEntry;
  };
  read_surface_file: {
    args: { binding: SurfaceBinding; request: SurfaceFileRequest };
    result: SurfaceActionOutcome;
    refreshes: ["artifacts", "records"];
  };
  register_file_resource: {
    args: { path: string };
    result: TrustedFileResourceView;
    refreshes: ["config", "grants"];
  };
  remove_chat_attachment: {
    args: { threadId: string; sha256: string };
    result: ChatThread;
    refreshes: ["chat"];
  };
  remove_chat_contribution: {
    args: { threadId: string; sourceAppId: string; kind: ChatContributionKind; itemId: string };
    result: ChatThread;
    refreshes: ["chat"];
  };
  remove_file_resource: {
    args: { resourceId: string };
    result: void;
    refreshes: ["config", "grants"];
  };
  remove_push_device: {
    args: { appId: string; id: string };
    result: PushStatus;
    refreshes: ["records", "routines"];
  };
  rename_chat_thread: {
    args: { threadId: string; title: string };
    result: ChatThread;
    refreshes: ["chat"];
  };
  replace_grant: {
    args: { grantId: string; request: GrantEditorRequest };
    result: void;
    refreshes: ["grants", "records"];
  };
  request_app_grants: {
    args: { appId: string };
    result: void;
    refreshes: ["grants", "records"];
  };
  request_manifest_grant: {
    args: { appId: string; request: GrantRequest };
    result: void;
    refreshes: ["grants", "records"];
  };
  request_package_permission: {
    args: { appId: string; holder: string; request: GrantRequest };
    result: void;
    refreshes: ["grants", "records"];
  };
  request_system_reset: {
    args: { confirmation: string };
    result: SystemResetRequestResult;
    refreshes: ["system-reset"];
  };
  resolve_approval: {
    args: { requestId: number; approved: boolean };
    result: Resolution;
  };
  resolve_install_approval: {
    args: { requestId: number; eventApproved?: boolean | null; grantApprovals: boolean[] };
    result: Resolution;
  };
  resolve_llm_oauth_prompt: {
    args: { sessionId: string; promptId: string; value?: string | null; cancelled: boolean };
    result: void;
  };
  resolve_routine_approval: {
    args: { runId: string; approved: boolean };
    result: void;
    refreshes: ["artifacts", "records", "routines"];
  };
  restore_chat_attachments: {
    args: { threadId: string; messageId: string };
    result: ChatThread;
    refreshes: ["chat"];
  };
  revoke_grant: {
    args: { grantId: string };
    result: void;
    refreshes: ["grants", "records"];
  };
  revoke_mcp_export_token: {
    args: { profileId: string };
    result: void;
    refreshes: ["mcp-export"];
  };
  revoke_publisher_key: {
    args: { request: RevokeKeyRequest };
    result: TrustRecord[];
    refreshes: ["publisher-trust"];
  };
  rotate_mcp_export_token: {
    args: { profileId: string };
    result: string;
    refreshes: ["mcp-export"];
  };
  search_chats: {
    args: { search: ChatSearch };
    result: ChatSearchPage;
  };
  send_chat_message: {
    args: { threadId: string; message: string; requestId: string };
    result: SendChatMessageResult;
    progress: ChatStreamEvent;
    refreshes: ["artifacts", "chat", "grants", "records"];
  };
  send_test_notice: {
    args: { appId: string };
    result: string;
    refreshes: ["records", "routines"];
  };
  set_app_enabled: {
    args: { appId: string; enabled: boolean };
    result: AppStatusView[];
    refreshes: ["apps", "artifacts", "chat", "config", "grants", "records"];
  };
  set_artifact_retention: {
    args: { kind: string; days?: number | null };
    result: void;
    refreshes: ["artifacts"];
  };
  set_chat_agent_engine: {
    args: { threadId: string; appId?: string | null };
    result: ChatThread;
    refreshes: ["chat"];
  };
  set_chat_model_profile: {
    args: { threadId: string; profileRef?: string | null };
    result: ChatThread;
    refreshes: ["chat"];
  };
  set_chat_thread_profile: {
    args: { threadId: string; appId: string; profileName: string };
    result: ChatThread;
    refreshes: ["chat"];
  };
  set_file_resource_watch: {
    args: { resourceId: string; enabled: boolean };
    result: TrustedFileResourceView;
    refreshes: ["config", "grants"];
  };
  set_mcp_export_enabled: {
    args: { profileId: string; enabled: boolean };
    result: void;
    refreshes: ["mcp-export"];
  };
  set_routine_paused: {
    args: { id: string; paused: boolean };
    result: void;
    refreshes: ["routines"];
  };
  set_usage_budget: {
    args: { profile: string; budget?: UsageBudget | null };
    result: void;
  };
  sign_out_mcp_server: {
    args: { serverId: string };
    result: boolean;
    refreshes: ["config"];
  };
  start_llm_oauth: {
    args: { connectorId: string };
    result: string;
  };
  start_mcp_gateway: {
    args: {};
    result: McpGatewayStatus;
    refreshes: ["mcp-export"];
  };
  start_mcp_sign_in: {
    args: { serverId: string };
    result: McpSignInRequest;
  };
  stop_mcp_gateway: {
    args: {};
    result: void;
    refreshes: ["mcp-export"];
  };
  submit_action: {
    args: { binding: SurfaceBinding; intent: ActionIntent };
    result: SurfaceActionOutcome;
    refreshes: ["artifacts", "records"];
  };
  submit_action_with_progress: {
    args: { binding: SurfaceBinding; intent: ActionIntent };
    result: SurfaceActionOutcome;
    progress: JsonValue;
    refreshes: ["artifacts", "records"];
  };
  submit_permission_proposal: {
    args: { artifactId: string };
    result: PermissionProposalSubmission;
    refreshes: ["grants", "records"];
  };
  synthesize_chat_speech: {
    args: { provider: string; requestId: string; part: SpeechPart };
    result: SpeechAudio;
    refreshes: ["artifacts", "records"];
  };
  test_connector_config: {
    args: { connectorId: string };
    result: ConnectionTestResult;
  };
  test_routine: {
    args: { id: string };
    result: void;
    refreshes: ["artifacts", "records", "routines"];
  };
  transcribe_chat_audio: {
    args: { provider: string; requestId: string; recording: Recording };
    result: string;
    refreshes: ["artifacts", "records"];
  };
  trust_publisher_key: {
    args: { request: TrustKeyRequest };
    result: TrustRecord[];
    refreshes: ["publisher-trust"];
  };
  undo_chat_import: {
    args: { importId: string };
    result: ChatImportUndone;
    refreshes: ["chat"];
  };
  uninstall_app: {
    args: { appId: string; purgeSecrets: boolean; purgeData: boolean };
    result: AppStatusView[];
    refreshes: ["apps", "artifacts", "chat", "config", "grants", "records"];
  };
  update_app_config: {
    args: { appId: string; config: JsonObject };
    result: JsonObject;
    refreshes: ["config"];
  };
  update_host_config: {
    args: { patch: JsonObject };
    result: HostConfig;
    refreshes: ["config"];
  };
  update_identity: {
    args: { id: string; request: IdentitySpec };
    result: void;
    refreshes: ["apps", "chat", "config", "grants", "records"];
  };
  update_routine: {
    args: { id: string; request: RoutineSpec };
    result: void;
    refreshes: ["apps", "grants", "records", "routines"];
  };
  upsert_connector_config: {
    args: { connector: ConnectorConfigView; acknowledgeDataEgress: boolean };
    result: ConnectorConfigView;
    refreshes: ["config"];
  };
  upsert_mcp_export_profile: {
    args: { profile: McpExportProfileView };
    result: McpExportProfileView;
    refreshes: ["mcp-export"];
  };
  upsert_mcp_server: {
    args: { server: McpServerConfigView };
    result: McpServerConfigView;
    refreshes: ["config"];
  };
  validate_extension_context: {
    args: { targetApp: string; extensionPoint: string; context: JsonObject };
    result: void;
  };
}

export interface HostEvents {
  "host-download:event": HostDownloadEvent;
  "host-state:changed": HostStateChanged;
  "trusted-chrome:notice": TrustedNoticeRecord;
  "trusted-chrome:oauth": OAuthPublicEvent;
  "trusted-chrome:request": ChromeRequest;
  "trusted-chrome:request-expired": number;
  "trusted-chrome:request-resolved": ResolvedRequest;
}

export interface ActionIntent {
  capability: CapabilityRef;
  input: JsonObject;
  data_scope: DataScope;
  goal: string;
}

export interface AgentDeclaration {
  name: string;
  description: string;
  instructions: string;
  capability_bindings: CapabilityRef[];
}

export interface AppConfigEntry {
  settings: JsonObject;
}

export type AppDataChangeKind =
  | "created"
  | "updated"
  | "deleted"
  | "completed"
  | "availability-changed";

export type AppDataKind =
  | "none"
  | "versioned"
  | "host-managed";

export interface AppDataSummary {
  kind: AppDataKind;
  format_version: number | null;
  migration_protocol_version: number | null;
  transitions: AppDataTransition[];
  contract_version: number | null;
  total_bytes: number | null;
  batch_operations: number | null;
  collections: ManagedDataCollectionSummary[];
  documents: ManagedDocumentCollectionSummary[];
  proposals: ManagedDataProposalSummary[];
}

export interface AppDataTransition {
  from: number;
  to: number;
  destructive: boolean;
}

export type AppEventEnvelope =
  | { kind: "run-event"; topic: string; run_id: string; actor: string; capability: CapabilityRef | null; artifact_id: string | null; terminal_state: RunTerminalState | null }
  | { kind: "app-data-changed"; provider_app_id: string; resource_ref: string; revision: number; change_kind: AppDataChangeKind };

export type AppExtensionCompatibility =
  | "exact"
  | "target-missing"
  | "point-missing"
  | "contract-mismatch";

export interface AppExtensionContributionView {
  target_app: string;
  extension_point: string;
  contract_version: number;
  surface: string;
  compatibility: AppExtensionCompatibility;
  target_contract_version: number | null;
}

export type AppIconView =
  | { kind: "asset"; media_type: string; data_base64: string }
  | { kind: "kestral"; name: KestralIconName };

export interface AppManifest {
  app_id: string;
  version: string;
  display_name: string;
  description: string;
  capabilities: CapabilityDeclaration[];
  surfaces: SurfaceDeclaration[];
  agents: AgentDeclaration[];
  skills: SkillDeclaration[];
  assistant_profiles: AssistantProfileDeclaration[];
  automations: AutomationDeclaration[];
  connectors: ConnectorDeclaration[];
  config_declarations: ConfigDeclaration[];
  artifact_types: ArtifactTypeDeclaration[];
  extension_points: ExtensionPointDeclaration[];
  extension_contributions: ExtensionContribution[];
  grant_requests: GrantRequest[];
  event_subscriptions: string[];
}

export interface AppRevision {
  revision_id: string;
  version: string;
  display_name: string;
  description: string;
  backend_kind: string;
  publisher: string | null;
  signature_verdict: string;
  signature_key_id: string | null;
  min_host_version: string;
  installed_at: string;
  payload_dir: string;
  package_digest: string;
}

export type AppStatus =
  | "active"
  | "disabled"
  | "failed";

export interface AppStatusView {
  id: string;
  display_name: string;
  version: string;
  description: string;
  bundled: boolean;
  enabled: boolean;
  status: AppStatus;
  unsandboxed: boolean;
  status_detail: string | null;
  backend_kind: string;
  signature: string;
  publisher: string | null;
  missing_permissions: number;
  surfaces: AppSurfaceInfo[];
  min_host_version: string | null;
  installed_at: string | null;
  revisions: AppRevision[];
  active_revision_id: string | null;
  extension_contributions: AppExtensionContributionView[];
  removable: boolean;
}

export interface AppSurfaceInfo {
  name: string;
  kind: string;
  title: string;
  has_custom_ui: boolean;
}

export interface AppThemeColor {
  name: string;
  title: string;
  description: string;
  light: string;
  dark: string;
}

export interface ApprovalFacts {
  file_write?: FileWriteFacts;
  file_read?: FileReadFacts;
  binary?: BinaryFacts[];
  outline?: InputOutline;
  model_request?: ModelRequestFacts;
}

export interface Artifact {
  artifact_id: string;
  artifact_type: string;
  title: string;
  content: JsonValue;
  purge?: ArtifactPurge;
  provenance: Provenance;
  data_class?: ArtifactDataClass;
  derived_from?: string[];
}

export type ArtifactAccessTarget =
  | { kind: "artifact"; artifact_id: string }
  | { kind: "all-artifacts" };

export type ArtifactDataClass =
  | "local-only"
  | "standard";

export interface ArtifactFileContent {
  name: string;
  mime_type: string;
  content_base64: string;
}

export type ArtifactPurge =
  | { version: "1"; at: string; content_sha256: string };

export interface ArtifactTypeDeclaration {
  name: string;
  description: string;
  json_schema: JsonObject;
}

export interface AssistantProfileDeclaration {
  profile_name: string;
  title: string;
  description: string;
  instruction_skill_refs: string[];
  suggested_capability_refs: CapabilityRef[];
  suggested_agent_engine_contract: string | null;
  starter_prompts: string[];
}

export interface AttachChatArtifactResult {
  thread: ChatThread;
  contribution: ChatContribution;
}

export interface AutomationDeclaration {
  name: string;
  description: string;
  trigger: string;
}

export type BackendAuthorityMode =
  | "sandboxed"
  | "unsandboxed";

export type Billing =
  | "per-use"
  | "subscription"
  | "local";

export interface BinaryFacts {
  field: string;
  media_type: string | null;
  bytes: number;
}

export interface Budget {
  max_runs: number;
  window_seconds: number;
  max_concurrent: number;
  max_children: number;
  max_failures: number;
}

export type BudgetPeriod =
  | "day"
  | "month";

export type BudgetUnit =
  | "dollars"
  | "tokens";

export interface CapabilityApprovalPrompt {
  app_id: string;
  app_display_name: string;
  capability: CapabilityRef;
  capability_description: string;
  effect: CapabilityEffect;
  input_summary: string;
  input_summary_truncated: boolean;
  data_scope: DataScope;
  grant_id: string;
  run_id: string;
  goal: string;
}

export interface CapabilityAuthorizationView {
  data_scope: DataScope;
  condition: GrantCondition;
}

export interface CapabilityDeclaration {
  name: string;
  description: string;
  input_schema: JsonObject;
  effect: CapabilityEffect;
  output_schema?: JsonObject;
  output_data_class?: ArtifactDataClass;
  projection?: boolean;
}

export type CapabilityEffect =
  | "unspecified"
  | "read-only"
  | "local-write"
  | "external-write"
  | "destructive";

export interface CapabilityRef {
  provider: string;
  capability: string;
}

export interface CapabilitySummary {
  name: string;
  description: string;
  effect: string;
}

export interface CapabilityUseView {
  provider_app_id: string;
  provider_display_name: string;
  capability: string;
  description: string;
  input_schema: JsonObject;
  authorizations: CapabilityAuthorizationView[];
}

export interface ChatAgentEngineReceipt {
  app_id: string;
  version: string;
  contract: string;
}

export interface ChatAgentEngineState {
  status: string;
  fallback_reason: string | null;
}

export interface ChatAgentEngineView {
  app_id: string;
  display_name: string;
  version: string;
  contract: string;
  features: string[];
  available: boolean;
  availability_reason: string | null;
}

export type ChatAttachment =
  | { kind: "image"; sha256: string; name: string; mime_type: string; byte_length: number; width: number; height: number }
  | { kind: "document"; sha256: string; name: string; byte_length: number; app_id: string; app_name: string; document_id: string; size: number; unit: string; preview: ChatDocumentPassage[]; unread: ChatDocumentGap[]; unread_omitted: number }
  | { kind: "file"; sha256: string; name: string; byte_length: number };

export interface ChatAttachmentContent {
  mime_type: string;
  content_base64: string;
}

export interface ChatCompositionReceipt {
  system_prompt_digest: string;
  assistant_profile_ref: string;
  assistant_profile_digest: string;
  enabled_skill_digests: string[];
  context_block_digests: string[];
  attachment_refs: string[];
  available_capability_refs: string[];
  provider_profile_ref: string;
  model_profile: ChatModelProfileReceipt | null;
  agent_engine_ref: string | null;
  agent_engine_version: string | null;
  agent_engine_features: string[];
  assistant_capability_refs: string[];
  created_at: string;
  system_prompt: string;
  layers: ChatPromptReceiptLayer[];
  injected_context: ChatInjectedContextReceipt | null;
  recalls?: ChatRecallReceipt[];
  history?: ChatHistoryReceipt;
}

export interface ChatContextView {
  model: string;
  mode: LongChats;
  context_window: number;
  reply_tokens: number;
  other_tokens: number;
  history_tokens: number;
  messages: number;
  history: ChatHistoryReceipt | null;
  billing: Billing | null;
  budget: UsageBudgetView | null;
  usage: UsageSums;
}

export interface ChatContribution {
  source_app_id: string;
  source_app_version: string;
  source_contract: number;
  item_id: string;
  revision: number;
  digest: string;
  completeness: ChatContributionCompleteness;
  lifecycle: ChatContributionLifecycle;
  kind: ChatContributionKind;
  title: string;
  body: JsonValue;
  created_at: string;
  updated_at: string;
}

export type ChatContributionCompleteness =
  | "complete"
  | "truncated"
  | "unavailable";

export type ChatContributionKind =
  | "text-snapshot"
  | "artifact-ref"
  | "resource-ref"
  | "draft-proposal";

export type ChatContributionLifecycle =
  | "draft"
  | "accepted"
  | "removed"
  | "stale"
  | "failed";

export interface ChatDocumentApp {
  app_id: string;
  name: string;
  allowed: boolean;
}

export interface ChatDocumentGap {
  location: string;
  reason: string;
}

export interface ChatDocumentPart {
  name: string;
  offsetBytes: number;
  totalBytes: number;
  contentBase64: string;
}

export interface ChatDocumentPassage {
  location: string;
  text: string;
}

export interface ChatDocumentProgress {
  done: number;
  total: number;
  unit: string;
}

export type ChatHistoryChange =
  | { kind: "set-mode"; mode?: LongChats | null }
  | { kind: "pin"; message_id: string }
  | { kind: "unpin"; message_id: string }
  | { kind: "delete-summary" };

export interface ChatHistoryReceipt {
  first_message_id: string;
  sent: number;
  pinned: string[];
  summarized: number;
  summary_digest: string | null;
  left_out: number;
}

export interface ChatHistoryState {
  mode: LongChats | null;
  pinned: string[];
  summary: ChatHistorySummary | null;
  problem: string | null;
}

export interface ChatHistorySummary {
  text: string;
  through_message_id: string;
  messages: number;
  model: string;
  run_id: string;
  created_at: string;
}

export interface ChatImageInput {
  model: string;
  image_input: ImageInput;
}

export interface ChatImagePart {
  name: string;
  offsetBytes: number;
  totalBytes: number;
  contentBase64: string;
}

export interface ChatImageUpload {
  received_bytes: number;
  thread: ChatThread | null;
}

export interface ChatImportOmissions {
  other_versions: number;
  tool_steps: number;
  other: number;
}

export interface ChatImportOrigin {
  import_id: string;
  source: ChatImportSource;
  source_id: string;
  file_name: string;
  imported_at: string;
  message_count: number;
  last_message_id: string;
  omitted: ChatImportOmissions;
}

export interface ChatImportPart {
  import_id: string;
  index: number;
  text: string;
}

export interface ChatImportRequest {
  import_id: string;
  source: ChatImportSource;
  file_name: string;
  identity_id?: string | null;
}

export interface ChatImportResult {
  added: number;
  already_there: number;
}

export type ChatImportSource =
  | "chatgpt"
  | "claude";

export interface ChatImportUndone {
  deleted: number;
  kept: number;
}

export interface ChatImportView {
  import_id: string;
  source: ChatImportSource;
  file_name: string;
  imported_at: string;
  chats: ImportedChatView[];
}

export interface ChatInjectedContext {
  source_app_id: string;
  source_app_version: string;
  source_app_content_hash: string;
  source_run_id: string;
  item_id: string;
  revision: number;
  content_digest: string;
  content: string;
  created_at: string;
  updated_at: string;
}

export interface ChatInjectedContextEntryReceipt {
  source_app_id: string;
  source_app_name: string;
  source_app_version: string;
  item_id: string;
  revision: number;
  source_run_id: string;
  grant_id: string;
  content_digest: string;
}

export interface ChatInjectedContextReceipt {
  message_digest: string;
  entries: ChatInjectedContextEntryReceipt[];
  exact_message: string | null;
}

export interface ChatInjectedContextTombstone {
  source_app_id: string;
  item_id: string;
  revision: number;
}

export interface ChatMessage {
  id: string;
  role: ChatMessageRole;
  text: string;
  reasoning: string | null;
  run_id: string | null;
  artifact_ids: string[];
  attachments?: ChatAttachment[];
  status: ChatMessageStatus | null;
  client_request_id: string | null;
  created_at: string;
  completed_at: string | null;
  imported?: ChatMessageOrigin;
}

export interface ChatMessageOrigin {
  source_id: string;
  attachments: string[];
}

export type ChatMessageRole =
  | "user"
  | "assistant"
  | "system"
  | "tool-status";

export type ChatMessageStatus =
  | "pending"
  | "completed"
  | "interrupted"
  | "failed"
  | "cancelled";

export interface ChatModelProfilePrompt {
  layer_ids: string[];
  custom_texts: string[];
}

export interface ChatModelProfileReceipt {
  source_app_id: string;
  source_app_version: string;
  profile_id: string;
  profile_digest: string;
  title: string;
  connector_id: string;
  model: string;
  reasoning: string | null;
  temperature: number | null;
  max_output_tokens: number | null;
  tool_refs: string[];
  prompt: ChatModelProfilePrompt | null;
}

export interface ChatModelProfileView {
  source_app_id: string;
  source_app_version: string;
  profile_id: string;
  profile_digest: string;
  title: string;
  connector_id: string;
  model: string;
  reasoning: string | null;
  temperature: number | null;
  max_output_tokens: number | null;
  tool_refs: string[];
  prompt: ChatModelProfilePrompt | null;
  source_app_name: string;
  description: string;
  effective_tool_refs: string[];
  unavailable_tool_refs: string[];
  available: boolean;
  availability_reason: string | null;
}

export interface ChatProfileReceipt {
  app_id: string;
  profile_name: string;
  version: string;
  digest: string;
  reviewed_skill_digests: string[];
  capability_refs: string[];
  engine_contract: string | null;
  status: string;
}

export interface ChatProfileView {
  app_id: string;
  profile_name: string;
  version: string;
  digest: string;
  reviewed_skill_digests: string[];
  capability_refs: string[];
  engine_contract: string | null;
  status: string;
  app_display_name: string;
  title: string;
  description: string;
  suggested_capability_refs: string[];
  suggested_agent_engine_contract: string | null;
  availability: string;
  availability_reason: string | null;
}

export interface ChatPromptAppInventoryView {
  app_id: string;
  display_name: string;
  version: string;
}

export interface ChatPromptConnectionDetailsView {
  connector_id: string;
  profile_id: string;
}

export type ChatPromptLayerKind =
  | "protocol"
  | "assistant-instructions"
  | "skill"
  | "runtime-context";

export interface ChatPromptLayerView {
  id: string;
  kind: ChatPromptLayerKind;
  title: string;
  source: string | null;
  content: string;
  editable: boolean;
  included: boolean;
}

export interface ChatPromptPreview {
  system_prompt: string;
  digest: string;
  layers: ChatPromptLayerView[];
  available_skills: ChatPromptSkillView[];
  runtime: ChatPromptRuntimeView;
}

export interface ChatPromptReceiptLayer {
  id: string;
  kind: string;
  title: string;
  source: string | null;
  content: string;
}

export interface ChatPromptRuntimeView {
  host_version: string;
  mode: string;
  model_id: string | null;
  connector_kind: string | null;
  app_inventory: ChatPromptAppInventoryView[] | null;
  connection_details: ChatPromptConnectionDetailsView | null;
}

export type ChatPromptSkillStatus =
  | "disabled"
  | "enabled"
  | "review-required";

export interface ChatPromptSkillView {
  app_id: string;
  app_display_name: string;
  app_version: string;
  skill_name: string;
  description: string;
  instructions: string;
  content_hash: string;
  status: ChatPromptSkillStatus;
  status_reason: string | null;
}

export type ChatRecallOutcome =
  | { kind: "used"; memories: ChatRecalledMemory[] }
  | { kind: "skipped"; reason: string }
  | { kind: "not-allowed" }
  | { kind: "timed-out" }
  | { kind: "failed"; reason: string };

export interface ChatRecallReceipt {
  app_id: string;
  app_name: string;
  namespace: string | null;
  run_id: string | null;
  outcome: ChatRecallOutcome;
  documents?: boolean;
}

export interface ChatRecalledMemory {
  text: string;
  source: string;
}

export type ChatRequestStatus =
  | { state: "running"; text: string; reasoning: string; working_app: string | null; summarizing: boolean }
  | { state: "completed" }
  | { state: "interrupted" }
  | { state: "unknown" };

export interface ChatSearch {
  query: string;
  from?: string | null;
  until?: string | null;
  identity: ChatSearchIdentity;
  after?: ChatSearchPosition | null;
}

export type ChatSearchIdentity =
  | { kind: "any" }
  | { kind: "none" }
  | { kind: "only"; identity_id: string };

export interface ChatSearchMatch {
  thread_id: string;
  role: ChatMessageRole;
  position: ChatSearchPosition;
  snippet: ChatSnippetPart[];
}

export interface ChatSearchPage {
  matches: ChatSearchMatch[];
  next: ChatSearchPosition | null;
}

export interface ChatSearchPosition {
  created_at: string;
  message_id: string;
}

export interface ChatSnippetPart {
  text: string;
  matched: boolean;
}

export interface ChatStreamEvent {
  kind: ChatStreamEventKind;
  content: string;
  reasoning: string;
}

export type ChatStreamEventKind =
  | "llm-stream-start"
  | "llm-stream-delta"
  | "app-call"
  | "summarizing";

export interface ChatThread {
  id: string;
  resource_id: string;
  revision: number;
  title: string;
  created_at: string;
  updated_at: string;
  identity_id: string | null;
  imported?: ChatImportOrigin;
  history?: ChatHistoryState;
  messages: ChatMessage[];
  prompt_receipts: Record<string, ChatCompositionReceipt>;
  contributions: ChatContribution[];
  draft_attachments?: ChatAttachment[];
  injected_contexts: ChatInjectedContext[];
  injected_context_tombstones: ChatInjectedContextTombstone[];
  assistant_profile_ref: string | null;
  assistant_profile_receipt: ChatProfileReceipt | null;
  model_profile_ref: string | null;
  model_profile_receipt: ChatModelProfileReceipt | null;
  chat_agent_engine_ref: string | null;
  chat_agent_engine_receipt: ChatAgentEngineReceipt | null;
  chat_agent_engine_state: ChatAgentEngineState | null;
}

export interface ChatThreadSummary {
  id: string;
  title: string;
  created_at: string;
  updated_at: string;
  message_count: number;
  identity_id: string | null;
}

export type ChromeNotice =
  | { kind: "routine-status"; routine_name: string; message: string; run_id: string | null }
  | { kind: "grant-use"; app_id: string; capability: CapabilityRef; grant_id: string; run_id: string }
  | { kind: "lease-conflict"; resource: string; holding_run: string; requesting_run: string };

export type ChromeRequest =
  | { kind: "grant-issuance"; request_id: number; expires_at: string; prompt: GrantIssuancePrompt }
  | { kind: "capability-approval"; request_id: number; expires_at: string; prompt: CapabilityApprovalPrompt; facts: ApprovalFacts }
  | { kind: "event-subscription"; request_id: number; expires_at: string; prompt: EventSubscriptionPrompt }
  | { kind: "install-approval"; request_id: number; expires_at: string; prompt: InstallApprovalPrompt };

export interface CommandError {
  code: CommandErrorCode;
  message: string;
  retryable: boolean;
}

export type CommandErrorCode =
  | "command_failed"
  | "export_file_exists"
  | "kernel_busy"
  | "mcp_authentication_failed"
  | "mcp_isolated_start_failed"
  | "mcp_sign_in_required"
  | "mcp_sandbox_unavailable"
  | "origin_not_allowed"
  | "pairing_code_rejected";

export type CompareAppConfigResult =
  | { kind: "updated"; config: JsonObject }
  | { kind: "conflict"; current: JsonObject };

export interface ConfigDeclaration {
  name: string;
  title: string;
  description: string;
  json_schema: JsonObject;
  default: JsonValue | null;
}

export interface ConfigStorageInfo {
  config_path: string;
  secrets_path: string;
  chat_store_path: string;
  file_resource_registry_path: string;
  profile_registry_path: string;
}

export interface ConfigSummary {
  name: string;
  title: string;
  description: string;
}

export interface ConnectionTestResult {
  ok: boolean;
  message: string;
}

export interface ConnectorConfig {
  kind: ConnectorKind;
  base_url: string;
  default_model: string;
  default_variant: ModelVariant | null;
  default_text_verbosity: TextVerbosity | null;
  secret_refs: Record<string, string>;
}

export interface ConnectorConfigView {
  id: string;
  kind: ConnectorKind;
  base_url: string;
  default_model: string;
  default_variant: ModelVariant | null;
  default_text_verbosity: TextVerbosity | null;
  secret_refs: Record<string, string>;
}

export interface ConnectorDeclaration {
  name: string;
  description: string;
  secret_names: string[];
  secret_prefixes?: string[];
  config_schema: JsonObject | null;
}

export type ConnectorKind =
  | "ollama"
  | "open-ai-compatible"
  | "openai"
  | "anthropic"
  | "anthropic-oauth"
  | "openai-codex"
  | "github-copilot"
  | "openrouter"
  | "google"
  | "mistral"
  | "amazon-bedrock";

export interface CreateKestralProfileRequest {
  display_name: string;
  slug: string;
}

export type DataScope =
  | { kind: "none" }
  | { kind: "all-resources" }
  | { kind: "resources"; resource_ids: string[] };

export type DenialReason =
  | "no-grant"
  | "expired"
  | "revoked"
  | "data-egress-blocked";

export interface Entry {
  at: string;
  run_id: string | null;
  message: string;
}

export interface EventInboxStatus {
  queued_events: number;
  dropped_events: number;
}

export interface EventSubscriptionPrompt {
  app_id: string;
  app_display_name: string;
  topics: string[];
}

export interface ExtensionContribution {
  target_app: string;
  extension_point: string;
  contract_version: number;
  surface: string;
}

export interface ExtensionContributionSummary {
  target_app: string;
  extension_point: string;
  contract_version: number;
  surface: string;
}

export interface ExtensionPointDeclaration {
  name: string;
  contract_version: number;
  context_schema: JsonObject;
}

export interface FileReadFacts {
  resource_name: string;
  relative_path: string;
  total_bytes: number | null;
  limit_bytes: number;
}

export type FileResourceGrantOperation =
  | "list"
  | "read"
  | "create-or-replace"
  | "delete"
  | "read-range";

export type FileResourceKind =
  | "file"
  | "directory";

export type FileResourceStatus =
  | "active"
  | "removing"
  | "missing";

export interface FileResourceView {
  resource_id: string;
  display_name: string;
  kind: FileResourceKind;
  created_at: string;
  status: FileResourceStatus;
  watch_enabled: boolean;
}

export interface FileWriteFacts {
  resource_name: string | null;
  relative_path: string;
  replaces_existing: boolean | null;
  bytes: number;
  text: string | null;
  text_truncated: boolean;
}

export type GrantCondition =
  | "silent"
  | "notify"
  | "requires-approval";

export type GrantDuration =
  | { kind: "non-expiring" }
  | { kind: "expires-after"; seconds: number };

export interface GrantEditorRequest {
  holder: string;
  scope: GrantScope;
  data_scope: DataScope;
  condition: GrantCondition;
  duration: GrantDuration;
  reason: string;
  allow_all_provider_scope: boolean;
  acknowledge_less_interactive_mcp?: boolean;
}

export interface GrantIssuancePrompt {
  app_id: string;
  app_display_name: string;
  scope: GrantScope;
  data_scope: DataScope;
  condition: GrantCondition;
  duration: GrantDuration;
  reason: string;
}

export type GrantOrigin =
  | "manifest-requested"
  | "user-added"
  | "mcp-export"
  | "system-bundled";

export interface GrantRequest {
  scope: GrantScope;
  data_scope: DataScope;
  condition: GrantCondition;
  reason: string;
  duration: GrantDuration;
}

export interface GrantRequestSummary {
  holder?: string;
  scope_label: string;
  data_scope_label: string;
  condition: string;
  reason: string;
  duration_label: string;
}

export type GrantScope =
  | { kind: "exact-capability"; provider: string; capability: string }
  | { kind: "all-provider-capabilities"; provider: string };

export type GrantStatus =
  | "active"
  | "revoked"
  | "expired";

export interface GrantView {
  grant_id: string;
  holder: string;
  scope: GrantScope;
  data_scope: DataScope;
  condition: GrantCondition;
  origin: GrantOrigin;
  issued_at: string;
  expires_at: string | null;
  holder_display_name: string;
  status: GrantStatus;
}

export interface HostConfig {
  version: number;
  host: HostDefaults;
  apps: Record<string, AppConfigEntry>;
  connectors: Record<string, ConnectorConfig>;
  mcp_servers: Record<string, McpServerConfig>;
  mcp_exports: Record<string, McpExportProfile>;
  mcp_export_transitions: Record<string, boolean>;
  mcp_gateway: McpGatewaySettings;
}

export interface HostDefaults {
  default_llm_provider: string;
  default_llm_profile: string | null;
  cloud_llm_egress_accepted_profiles: string[];
  app_data_backup_retention: number;
}

export type HostDownloadEvent =
  | { kind: "requested"; file_name: string; directory: string }
  | { kind: "finished"; file_name: string; directory: string; success: boolean }
  | { kind: "failed"; file_name: string; error: string };

export interface HostStateChanged {
  scopes: string[];
}

export interface IdentitySpec {
  display_name: string;
  agent_app_id: string;
  profile_id: string;
  instructions: string;
  skills: string[];
}

export interface IdentityView {
  id: string;
  display_name: string;
  agent_app_id: string;
  profile_id: string;
  instructions: string;
  skills: string[];
  zone: string;
  model_access: ModelAccess;
}

export type ImageInput =
  | "supported"
  | "unsupported"
  | "unknown";

export interface ImportedChatView {
  source_id: string;
  message_count: number;
  last_message_id: string;
  continued: boolean;
}

export type Initiator =
  | { kind: "surface-action"; app_id: string; surface: string }
  | { kind: "app"; app_id: string; reason: string }
  | { kind: "run"; app_id: string; parent_run_id: string }
  | { kind: "delegated-run"; app_id: string; parent_run_id: string; delegated_by: string };

export interface InputOutline {
  text: string;
  truncated: boolean;
}

export interface InstallApprovalPrompt {
  app_id: string;
  app_display_name: string;
  event: EventSubscriptionPrompt | null;
  grants: GrantIssuancePrompt[];
}

export interface InstalledAppView {
  manifest: AppManifest;
  content_hash: string;
  installed_at: string;
  icon: AppIconView | null;
  theme_colors: AppThemeColor[];
}

export type InvocationResult =
  | { kind: "completed"; result: JsonValue; artifacts: Artifact[] }
  | { kind: "refused"; reason: RefusalReason }
  | { kind: "failed"; error: string };

export type KestralIconName =
  | "activity"
  | "app-grid"
  | "artifact-box"
  | "book-open"
  | "chat-bubble"
  | "check-square"
  | "pencil-ruler"
  | "settings";

export type LedgerEvent =
  | { kind: "run-started"; run_id: string; initiator: Initiator; goal: string }
  | { kind: "capability-invoked"; run_id: string; capability: CapabilityRef; grant_id: string; input_sha256: string; data_scope: DataScope }
  | { kind: "capability-completed"; run_id: string; capability: CapabilityRef; grant_id: string; result_sha256: string; data_scope: DataScope }
  | { kind: "capability-failed"; run_id: string; capability: CapabilityRef; grant_id: string; error: string; data_scope: DataScope }
  | { kind: "invocation-refused"; run_id: string; capability: CapabilityRef; reason: DenialReason; data_scope: DataScope }
  | { kind: "invocation-cancelled"; run_id: string; capability: CapabilityRef; data_scope: DataScope }
  | { kind: "approval-requested"; run_id: string; capability: CapabilityRef; grant_id: string; data_scope: DataScope }
  | { kind: "approval-granted"; run_id: string; capability: CapabilityRef; grant_id: string; data_scope: DataScope }
  | { kind: "approval-denied"; run_id: string; capability: CapabilityRef; grant_id: string; data_scope: DataScope }
  | { kind: "approval-expired"; run_id: string; capability: CapabilityRef; grant_id: string; data_scope: DataScope }
  | { kind: "artifact-produced"; run_id: string; artifact_id: string; artifact_type: string }
  | { kind: "run-ended"; run_id: string; terminal_state: RunTerminalState };

export interface LedgerRecord {
  sequence: number;
  recorded_at: string;
  event: LedgerEvent;
}

export type LongChats =
  | "newest"
  | "summary"
  | "everything";

export interface ManagedAppDataTransition {
  source_format_version: number | null;
  target_format_version: number;
  destructive: boolean;
  reverse_migration: boolean;
}

export interface ManagedAppExtensionWarning {
  contributor_app_id: string;
  extension_point: string;
  surface: string;
  contribution_contract_version: number;
  current_target_contract_version: number;
  target_contract_version: number | null;
}

export type ManagedAppOperation =
  | "install"
  | "update"
  | "reinstall"
  | "version-conflict"
  | "downgrade"
  | "revert";

export interface ManagedAppPermissionDiff<T> {
  unchanged: T[];
  added: T[];
  widened: T[];
  removed: T[];
}

export type ManagedAppPublisherContinuity =
  | "same"
  | "changed"
  | "new"
  | "unknown";

export interface ManagedAppTransitionPlan {
  transition_id: string;
  app_id: string;
  operation: ManagedAppOperation;
  current_revision_id: string | null;
  target_revision_id: string;
  target_version: string;
  diff: ManagedAppUpdateDiff;
  requires_explicit_approval: boolean;
  data_rollback_supported: boolean;
  data_rollback_caveat: string | null;
  data_transition: ManagedAppDataTransition | null;
  staged_id: string | null;
  package_digest: string | null;
  revision_id: string | null;
}

export interface ManagedAppTransitionRequest {
  operation: ManagedAppOperation;
  staged_id?: string | null;
  package_digest?: string | null;
  app_id?: string | null;
  revision_id?: string | null;
  acknowledge_downgrade: boolean;
  acknowledge_revert_data_caveat: boolean;
}

export interface ManagedAppUpdateDiff {
  version_relation: ManagedAppVersionRelation;
  display_name_changed: boolean;
  description_changed: boolean;
  backend_kind_changed: boolean;
  current_backend_authority_mode: BackendAuthorityMode | null;
  target_backend_authority_mode: BackendAuthorityMode | null;
  current_data: AppDataSummary | null;
  target_data: AppDataSummary;
  publisher_key_continuity: ManagedAppPublisherContinuity;
  capabilities_added: string[];
  capabilities_removed: string[];
  surfaces_added: string[];
  surfaces_removed: string[];
  permissions: ManagedAppPermissionDiff<GrantRequestSummary>;
  consumer_permissions: ManagedAppPermissionDiff<GrantRequestSummary>;
  extension_warnings: ManagedAppExtensionWarning[];
}

export type ManagedAppVersionRelation =
  | "same"
  | "higher"
  | "lower";

export interface ManagedDataCollectionSummary {
  name: string;
  schema: JsonObject;
  operations: ManagedDataOperation[];
  records: number;
  record_bytes: number;
  query_results: number;
  indexes: string[];
  unique_indexes: string[];
}

export type ManagedDataCommand =
  | ManagedDataRequest
  | { contractVersion: number; request: ManagedDataRequest }
  | { contractVersion: number; request: ManagedDataV2Request };

export type ManagedDataMutation =
  | { kind: "create"; collection: string; value: JsonObject }
  | { kind: "replace"; collection: string; id: string; expectedRevision: number; value: JsonObject }
  | { kind: "delete"; collection: string; id: string; expectedRevision: number };

export type ManagedDataOperation =
  | "get"
  | "list"
  | "create"
  | "replace"
  | "delete"
  | "transaction";

export interface ManagedDataProposalSummary {
  capability: string;
  artifact_type: string;
  title: string;
  description: string;
  target_kind: ManagedDataProposalTargetKind;
  collection: string;
  max_payload_bytes: number;
  payload_schema: JsonObject;
}

export type ManagedDataProposalTargetKind =
  | "collection"
  | "record"
  | "document";

export interface ManagedDataQuery {
  index?: string | null;
  equals?: JsonValue | null;
  after?: string | null;
  limit?: number | null;
}

export type ManagedDataRequest =
  | { kind: "get"; collection: string; id: string }
  | { kind: "list"; collection: string; query?: ManagedDataQuery | null }
  | { kind: "create"; collection: string; value: JsonObject }
  | { kind: "replace"; collection: string; id: string; expectedRevision: number; value: JsonObject }
  | { kind: "delete"; collection: string; id: string; expectedRevision: number }
  | { kind: "transaction"; operations: ManagedDataMutation[] };

export type ManagedDataV2DocumentOperation =
  | { kind: "create"; stageId: string; collection: string; metadata: JsonObject; contentLength: number; contentSha256: string }
  | { kind: "replace"; stageId: string; collection: string; id: string; expectedRevision: number; metadata: JsonObject; contentLength: number; contentSha256: string }
  | { kind: "update-metadata"; collection: string; id: string; expectedRevision: number; metadata: JsonObject }
  | { kind: "delete"; collection: string; id: string; expectedRevision: number };

export type ManagedDataV2Read =
  | { kind: "record-get"; collection: string; id: string }
  | { kind: "record-list"; collection: string; query?: ManagedDataQuery | null }
  | { kind: "document-get"; collection: string; id: string }
  | { kind: "document-list"; collection: string; after?: string | null; limit?: number | null }
  | { kind: "document-content"; collection: string; id: string; offset: number; length: number };

export type ManagedDataV2Request =
  | { kind: "read-snapshot"; expectedGeneration?: number | null; reads: ManagedDataV2Read[] }
  | { kind: "get"; collection: string; id: string; expectedGeneration?: number | null }
  | { kind: "list"; collection: string; query?: ManagedDataQuery | null; expectedGeneration?: number | null }
  | { kind: "get-document"; collection: string; id: string; offset: number; length: number; expectedGeneration?: number | null }
  | { kind: "list-documents"; collection: string; after?: string | null; limit?: number | null; expectedGeneration?: number | null }
  | { kind: "create"; mutationId: string; expectedGeneration: number; collection: string; value: JsonObject }
  | { kind: "replace"; mutationId: string; expectedGeneration: number; collection: string; id: string; expectedRevision: number; value: JsonObject }
  | { kind: "delete"; mutationId: string; expectedGeneration: number; collection: string; id: string; expectedRevision: number }
  | { kind: "begin-batch"; mutationId: string; expectedGeneration: number; operations: ManagedDataMutation[]; documents: ManagedDataV2DocumentOperation[] }
  | { kind: "append-batch-operations"; mutationId: string; batchId: string; operations: ManagedDataMutation[] }
  | { kind: "append-document-chunk"; mutationId: string; batchId: string; documentId: string; chunkIndex: number; contentBase64: string }
  | { kind: "commit-batch"; mutationId: string; batchId: string }
  | { kind: "abort-batch"; mutationId: string; batchId: string };

export interface ManagedDocumentCollectionSummary {
  name: string;
  metadata_schema: JsonObject;
  operations: ManagedDocumentOperation[];
  documents: number;
  metadata_bytes: number;
  content_bytes: number;
}

export type ManagedDocumentOperation =
  | "get"
  | "list"
  | "create"
  | "replace"
  | "update-metadata"
  | "delete";

export type McpExportInteraction =
  | "requires-approval"
  | "notify"
  | "silent";

export interface McpExportProfile {
  display_name: string;
  enabled: boolean;
  capabilities: McpExportedCapability[];
  interaction: McpExportInteraction;
  expires_after_seconds: number | null;
  rate_limit_per_minute: number;
  expose_results: boolean;
  expose_artifacts: boolean;
}

export interface McpExportProfileView {
  id: string;
  display_name: string;
  enabled: boolean;
  capabilities: McpExportedCapability[];
  interaction: McpExportInteraction;
  expires_after_seconds: number | null;
  rate_limit_per_minute: number;
  expose_results: boolean;
  expose_artifacts: boolean;
}

export interface McpExportedCapability {
  provider: string;
  capability: string;
}

export interface McpGatewaySettings {
  enabled: boolean;
  bind_address: string;
  allowed_origins: string[];
  oauth_enabled: boolean;
}

export interface McpGatewayStatus {
  running: boolean;
  local_address: string | null;
}

export type McpHttpAuthentication =
  | { kind: "none" }
  | { kind: "static-header"; header_name: string; value_prefix: string }
  | { kind: "oauth"; client_id: string | null };

export interface McpServerConfig {
  display_name: string;
  transport: McpTransportConfig;
}

export interface McpServerConfigView {
  id: string;
  display_name: string;
  transport: McpTransportConfig;
}

export interface McpServerStatusView {
  id: string;
  display_name: string;
  transport: McpTransportConfig;
  connected: boolean;
  access: McpToolAccess | null;
  sign_in: McpSignInStatus | null;
}

export interface McpSignInRequest {
  url: string;
  resource: string;
  scopes: string[];
}

export interface McpSignInStatus {
  account: McpSignedIn | null;
  waiting: boolean;
  error: string | null;
  missing_scopes: string[];
}

export interface McpSignedIn {
  issuer: string;
  scopes: string[];
}

export interface McpToolAccess {
  tools: number;
  allowed: number;
}

export type McpTransportConfig =
  | { kind: "stdio"; command: string; args: string[] }
  | { kind: "streamable-http"; url: string; authentication: McpHttpAuthentication };

export type ModelAccess =
  | "local-only"
  | "cloud-enabled"
  | "none";

export interface ModelInfo {
  id: string;
  display_name: string | null;
  variants: ModelVariant[];
  text_verbosity: TextVerbosity[];
}

export interface ModelListResult {
  models: ModelInfo[];
  message: string;
}

export interface ModelRequestFacts {
  message: string | null;
  message_truncated: boolean;
  earlier_messages: number;
  instruction_chars: number;
  other_fields: string[];
}

export type ModelVariant =
  | "minimal"
  | "low"
  | "medium"
  | "high"
  | "xhigh"
  | "max";

export interface Notice {
  id: string;
  event: NoticeEvent;
  run_id: string | null;
  app: string | null;
  at: string;
  expires_at: string;
  state: NoticeState;
}

export interface NoticeChannel {
  app_id: string;
  name: string;
  allowed: boolean;
  push: boolean;
}

export type NoticeEvent =
  | "completed"
  | "failed"
  | "approval-needed";

export type NoticeState =
  | { kind: "waiting"; next_at: string; attempts: number; problem: string | null }
  | { kind: "accepted"; at: string; detail: string }
  | { kind: "not-sent"; reason: string };

export interface Notify {
  events: NoticeEvent[];
  show_name: boolean;
}

export type OAuthPrompt =
  | { type: "text"; message: string; placeholder: string | null }
  | { type: "secret"; message: string; placeholder: string | null }
  | { type: "manual_code"; message: string; placeholder: string | null }
  | { type: "select"; message: string; options: OAuthPromptOption[] };

export interface OAuthPromptOption {
  id: string;
  label: string;
  description: string | null;
}

export type OAuthPublicEvent =
  | { kind: "auth-url"; session_id: string; url: string; instructions: string | null }
  | { kind: "device-code"; session_id: string; user_code: string; verification_uri: string; interval_seconds: number | null; expires_in_seconds: number | null }
  | { kind: "progress"; session_id: string; message: string }
  | { kind: "prompt"; session_id: string; prompt_id: string; prompt: OAuthPrompt }
  | { kind: "completed"; session_id: string }
  | { kind: "failed"; session_id: string; message: string }
  | { kind: "cancelled"; session_id: string };

export type Origin =
  | "routine"
  | "step"
  | "interrupted-step";

export interface PackageInspection {
  staged_id: string;
  package_digest: string;
  id: string;
  version: string;
  display_name: string;
  description: string;
  publisher: PublisherView | null;
  license: string | null;
  signature: SignatureState;
  signature_public_key: string | null;
  backend_kind: string;
  backend_detail: string;
  backend_authority_mode: BackendAuthorityMode | null;
  data: AppDataSummary;
  min_host_version: string;
  host_version: string;
  host_compatible: boolean;
  capabilities: CapabilitySummary[];
  grant_requests: GrantRequestSummary[];
  extension_contributions: ExtensionContributionSummary[];
  surfaces: SurfaceSummary[];
  config: ConfigSummary[];
  secrets: SecretSummary[];
  artifact_types: string[];
  event_subscriptions: string[];
  integrity_ok: boolean;
  integrity_error: string | null;
  warnings: string[];
  installable: boolean;
  blocking_error: string | null;
  already_installed: boolean;
  installed_version?: string;
  retained_data: boolean;
}

export interface PackagePermissionRequest {
  app_id: string;
  holder: string;
  request: GrantRequest;
}

export interface Pending {
  run_id: string;
  holder: string;
  effect: CapabilityEffect;
  description: string;
  routine_name: string;
  capability: CapabilityRef;
  input: JsonObject;
  data_scope: DataScope;
  expires_at: string;
  origin: Origin;
  facts: ApprovalFacts;
}

export type PermissionProposalSubmission =
  | { status: "issued"; grant_id: string; effective_condition: GrantCondition }
  | { status: "already-active"; grant_id: string; effective_condition: GrantCondition }
  | { status: "refused" };

export interface PortableApp {
  id: string;
  display_name: string;
  version: string;
  package_digest: string;
}

export interface PortableExportResult {
  path: string;
  sha256: string;
  size: number;
  files: number;
  excluded_secrets: number;
  reinstall_apps: number;
}

export interface PortableFileResource {
  resource_id: string;
  display_name: string;
  kind: string;
}

export interface PortableImportResult {
  target: string;
  restart_required: boolean;
  restart_instructions: string;
  apps: PortableApp[];
  secrets: PortableSecret[];
  file_resources: PortableFileResource[];
}

export type PortableImportTarget =
  | { kind: "preview" }
  | { kind: "fresh"; display_name: string; slug: string }
  | { kind: "overwrite-current"; confirmation: string };

export interface PortableSecret {
  owner: string;
  name: string;
}

export interface Preview {
  data_scope: DataScope | null;
  next_at: string | null;
}

export type ProfileSource =
  | "managed"
  | "custom-data-dir";

export interface ProfileView {
  profile_id: string;
  display_name: string;
  slug: string;
  root: string;
  created_at: string;
  current_runtime: boolean;
  selected_for_next_launch: boolean;
  source: ProfileSource;
  launch_args: string[];
  restart_instructions: string;
}

export interface Provenance {
  run_id: string;
  capability: CapabilityRef;
  grant_id: string;
  produced_by: string;
  recorded_at: string;
}

export interface PublisherView {
  name: string;
  homepage: string | null;
  key_id: string | null;
}

export interface PushDevice {
  id: string;
  name: string;
  added_at: string;
}

export interface PushStatus {
  public_key: string;
  devices: PushDevice[];
}

export interface PushSubscription {
  endpoint: string;
  p256dh: string;
  auth: string;
}

export interface Recording {
  audio_base64: string;
  mime_type: string;
  language: string;
}

export interface RecoveryStatus {
  version: number;
  imported_at: string;
  apps: PortableApp[];
  secrets: PortableSecret[];
  file_resources: PortableFileResource[];
}

export type RefusalReason =
  | "no-grant"
  | "grant-expired"
  | "grant-revoked"
  | "approval-denied"
  | "approval-expired"
  | "cancelled"
  | "data-egress-blocked";

export type Resolution =
  | "recorded"
  | "already-allowed"
  | "already-refused"
  | "expired";

export interface ResolvedRequest {
  request_id: number;
  approved: boolean;
}

export interface RevokeKeyRequest {
  key_id: string;
  scope: TrustScope;
}

export interface Routine {
  id: string;
  spec: RoutineSpec;
  paused: boolean;
  pause_reason: string | null;
  history: Entry[];
  next_at: string | null;
  active: string[];
  starts: string[];
  failures: number;
  notices?: Notice[];
}

export interface RoutineSpec {
  name: string;
  identity_id: string | null;
  capability: CapabilityRef;
  input: JsonObject;
  data_scope: DataScope;
  trigger: Trigger;
  budget: Budget;
  approval_ttl_seconds: number;
  notify?: Notify | null;
}

export type RunTerminalState =
  | "completed"
  | "failed"
  | "cancelled"
  | "refused"
  | "interrupted";

export interface SecretSummary {
  connector: string;
  name: string;
  description: string;
}

export interface SendChatMessageResult {
  thread: ChatThread;
}

export type SignatureState =
  | { kind: "unsigned" }
  | { kind: "valid-unknown-key"; key_id: string }
  | { kind: "trusted"; key_id: string; scope: TrustScope }
  | { kind: "invalid"; reason: string }
  | { kind: "revoked"; key_id: string; scope: TrustScope };

export interface SkillDeclaration {
  name: string;
  description: string;
  instructions: string;
}

export interface SpeechAudio {
  mime_type: string;
  audio_base64: string;
}

export interface SpeechPart {
  text: string;
  sample: string;
}

export type StoredEntry =
  | { state: "found"; fields: StoredField[]; omitted: number; content_bytes: number | null }
  | { state: "missing" }
  | { state: "unavailable" };

export interface StoredField {
  name: string;
  value: string;
  truncated: boolean;
}

export interface StreamedReply {
  text: string;
  reasoning: string;
  working_app: string | null;
  summarizing: boolean;
}

export interface SurfaceActionOutcome {
  run_id: string;
  result: InvocationResult;
}

export interface SurfaceBinding {
  app_id: string;
  surface: string;
  instance_id: string;
}

export interface SurfaceDeclaration {
  name: string;
  kind: SurfaceKind;
  title: string;
  description: string;
  intents: CapabilityRef[];
}

export interface SurfaceFilePart {
  offsetBytes: number;
  totalBytes: number;
  contentBase64: string;
}

export interface SurfaceFileRequest {
  resourceId: string;
  relativePath?: string | null;
  maxBytes: number;
  goal: string;
}

export interface SurfaceFileResource {
  resource_id: string;
  display_name: string;
  kind: FileResourceKind;
  status: FileResourceStatus;
  operations: FileResourceGrantOperation[];
}

export interface SurfaceFileStatus {
  received_bytes: number;
  total_bytes: number;
  sha256: string | null;
}

export type SurfaceKind =
  | "panel"
  | "card"
  | "form"
  | "picker"
  | "dashboard";

export interface SurfaceStateEntry {
  revision: number;
  value: JsonObject | null;
}

export interface SurfaceSummary {
  name: string;
  kind: string;
  title: string;
  has_custom_ui: boolean;
}

export interface SurfaceUiView {
  protocol_version: number;
  document_url: string;
}

export interface SystemResetRequestResult {
  restart_required: boolean;
}

export interface SystemResetStatus {
  pending_since: string | null;
  completed_at: string | null;
}

export type TextVerbosity =
  | "low"
  | "medium"
  | "high";

export interface ThreadIdentityView {
  identity_id: string | null;
  display_name: string | null;
  model_access: ModelAccess;
}

export type Trigger =
  | { kind: "interval"; seconds: number }
  | { kind: "cron"; expression: string }
  | { kind: "event"; topic: string; resource_ref: string | null; change_kinds: AppDataChangeKind[] | null };

export interface TrustKeyRequest {
  key_id: string;
  public_key: string;
  scope: TrustScope;
}

export interface TrustRecord {
  key_id: string;
  public_key: string;
  scope: TrustScope;
  status: TrustStatus;
}

export type TrustScope =
  | { kind: "app-id"; app_id: string }
  | { kind: "namespace-prefix"; namespace_prefix: string };

export type TrustStatus =
  | "trusted"
  | "revoked";

export interface TrustedFileResourceView {
  resource_id: string;
  display_name: string;
  kind: FileResourceKind;
  created_at: string;
  status: FileResourceStatus;
  watch_enabled: boolean;
  canonical_path: string;
}

export interface TrustedNoticeRecord {
  sequence: number;
  recorded_at: string;
  acknowledged_at: string | null;
  notice: ChromeNotice;
}

export interface UsageBudget {
  period: BudgetPeriod;
  unit: BudgetUnit;
  amount: number;
  stops: boolean;
}

export interface UsageBudgetView {
  profile: string;
  budget: UsageBudget;
  used: number;
  uncounted: number;
  allowed: boolean;
}

export interface UsageProfile {
  id: string;
  billing: Billing;
}

export type UsageRange =
  | "today"
  | "week"
  | "month"
  | "this-month"
  | "year";

export interface UsageReport {
  from: string;
  to: string;
  rows: UsageRow[];
  profiles: UsageProfile[];
  budgets: UsageBudgetView[];
}

export interface UsageRow {
  day: string;
  profile: string;
  model: string;
  billing: Billing;
  app: string;
  requests: number;
  not_completed: number;
  input: number;
  output: number;
  cache_read: number;
  cache_write: number;
  cost: number;
  without_tokens: number;
  without_cost: number;
  total_ms: number;
}

export interface UsageSums {
  requests: number;
  not_completed: number;
  input: number;
  output: number;
  cache_read: number;
  cache_write: number;
  cost: number;
  without_tokens: number;
  without_cost: number;
  total_ms: number;
}
