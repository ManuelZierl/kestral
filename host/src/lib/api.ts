// Typed views of the kernel's wire shapes (serde-serialized) plus thin
// invoke wrappers. The frontend talks to the kernel only through these
// commands — surfaces emit intents, they never execute.

import {
  invokeChatWithProgress,
  invokeHost as invoke,
  invokeHostWithProgress,
  isRemoteTransport,
  resolveHostResourceUrl,
} from "$lib/hostTransport";
import type {
  ChatAttachment,
  ArtifactFileContent,
  ChatAttachmentContent,
  ChatDocumentApp,
  ChatDocumentPart,
  ChatDocumentProgress,
  ChatSearch,
  ChatSearchPage,
  SpeechAudio,
  ChatImageInput,
  ChatImagePart,
  ChatImageUpload,
  ChatRecallReceipt,
  FileReadFacts,
  GrantEditorRequest,
  ManagedAppTransitionRequest,
  ManagedDataCommand,
  ManagedDataV2Request,
  SurfaceFilePart,
  SurfaceFileRequest,
  SurfaceFileResource,
  SurfaceFileStatus,
  ChatImportOmissions,
  ChatImportOrigin,
  ChatImportPart,
  ChatImportRequest,
  ChatImportResult,
  ChatImportSource,
  ChatImportUndone,
  ChatImportView,
  ChatContextView,
  ChatHistoryChange,
  ChatHistoryReceipt,
  ChatHistoryState,
  LongChats,
  Billing,
  UsageBudget,
  UsageBudgetView,
  UsageRange,
  UsageReport,
  UsageRow,
  UsageSums,
  ChatMessageOrigin,
  McpSignInRequest,
  McpSignInStatus,
} from "./hostContract";

// Bundled app adapters may use the same typed host transport without
// duplicating the invoke boundary.
export { invoke };

// The compiler compares the types below with `hostContract.ts`, which is
// generated from Rust. New types need no copy here; re-export them like these.
export type {
  ChatAttachment,
  ChatDocumentProgress,
  SpeechAudio,
  ChatImageInput,
  ChatRecallReceipt,
  ChatSearch,
  ChatSearchIdentity,
  ChatSearchMatch,
  ChatSearchPage,
  FileReadFacts,
  GrantEditorRequest,
  ManagedAppTransitionRequest,
  ManagedDataCommand,
  ManagedDataMutation,
  ManagedDataQuery,
  ManagedDataRequest,
  ManagedDataV2DocumentOperation as ManagedDocumentOperation,
  ManagedDataV2Read,
  ManagedDataV2Request,
  SurfaceFilePart,
  SurfaceFileRequest,
  SurfaceFileResource,
  SurfaceFileStatus,
  ChatImportOmissions,
  ChatImportOrigin,
  ChatImportPart,
  ChatImportRequest,
  ChatImportResult,
  ChatImportSource,
  ChatImportUndone,
  ChatImportView,
  ChatContextView,
  ChatHistoryChange,
  ChatHistoryReceipt,
  ChatHistoryState,
  LongChats,
  Billing,
  UsageBudget,
  UsageBudgetView,
  UsageRange,
  UsageReport,
  UsageRow,
  UsageSums,
  ChatMessageOrigin,
  McpSignInRequest,
  McpSignInStatus,
} from "./hostContract";

export type JsonValue =
  | null
  | boolean
  | number
  | string
  | JsonValue[]
  | { [key: string]: JsonValue };
export type JsonObject = { [key: string]: JsonValue };

export type CompareAppConfigResult =
  | { kind: "updated"; config: JsonObject }
  | { kind: "conflict"; current: JsonObject };

export interface CapabilityRef {
  provider: string;
  capability: string;
}

export type ResourceId = string;

export type DataScope =
  | { kind: "none" }
  | { kind: "all-resources" }
  | { kind: "resources"; resource_ids: ResourceId[] };

export type CapabilityEffect =
  | "unspecified"
  | "read-only"
  | "local-write"
  | "external-write"
  | "destructive";

export interface CapabilityDeclaration {
  name: string;
  description: string;
  input_schema: JsonObject;
  output_schema?: JsonObject;
  effect: CapabilityEffect;
  output_data_class?: ArtifactDataClass;
  projection?: boolean;
}

export type ArtifactDataClass = "local-only" | "standard";

export interface SurfaceDeclaration {
  name: string;
  kind: "panel" | "card" | "form" | "picker" | "dashboard";
  title: string;
  description: string;
  intents: CapabilityRef[];
}

export type GrantCondition = "silent" | "notify" | "requires-approval";

export type GrantScope =
  | { kind: "exact-capability"; provider: string; capability: string }
  | { kind: "all-provider-capabilities"; provider: string };

export type GrantDuration =
  | { kind: "non-expiring" }
  | { kind: "expires-after"; seconds: number };

export type DenialReason = "no-grant" | "expired" | "revoked" | "data-egress-blocked";

export interface Grant {
  grant_id: string;
  holder: string;
  scope: GrantScope;
  data_scope: DataScope;
  condition: GrantCondition;
  issued_at: string;
  expires_at: string | null;
}

export type GrantStatus = "active" | "revoked" | "expired";
export type GrantOrigin = "manifest-requested" | "user-added" | "mcp-export" | "system-bundled";

export interface GrantView extends Grant {
  holder_display_name: string;
  status: GrantStatus;
  origin: GrantOrigin;
}

export interface CapabilityUseView {
  provider_app_id: string;
  provider_display_name: string;
  capability: string;
  description: string;
  input_schema: JsonObject;
  authorizations: CapabilityAuthorizationView[];
}

export interface CapabilityAuthorizationView {
  data_scope: DataScope;
  condition: GrantCondition;
}

export interface GrantRequest {
  scope: GrantScope;
  data_scope: DataScope;
  condition: GrantCondition;
  reason: string;
  duration: GrantDuration;
}

export type PermissionProposalSubmission =
  | { status: "issued"; grant_id: string; effective_condition: GrantCondition }
  | { status: "already-active"; grant_id: string; effective_condition: GrantCondition }
  | { status: "refused" };

export interface AgentDeclaration {
  name: string;
  description: string;
  instructions: string;
  capability_bindings: CapabilityRef[];
}

export interface SkillDeclaration {
  name: string;
  description: string;
  instructions: string;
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

export interface AutomationDeclaration {
  name: string;
  description: string;
  trigger: string;
}

export interface ConnectorDeclaration {
  name: string;
  description: string;
  secret_names: string[];
  secret_prefixes?: string[];
  config_schema: JsonObject | null;
}

export interface ConfigDeclaration {
  name: string;
  title: string;
  description: string;
  json_schema: JsonObject;
  default: JsonValue | null;
}

export interface ArtifactTypeDeclaration {
  name: string;
  description: string;
  json_schema: JsonObject;
}

export interface ExtensionPointDeclaration {
  name: string;
  contract_version: number;
  context_schema: JsonObject;
}

export interface ExtensionContribution {
  target_app: string;
  extension_point: string;
  contract_version: number;
  surface: string;
}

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

export interface AppConfigEntry {
  settings: JsonObject;
}

export interface ChatPromptLayerView {
  id: string;
  kind: "protocol" | "assistant-instructions" | "skill" | "runtime-context";
  title: string;
  source: string | null;
  content: string;
  editable: boolean;
  included: boolean;
}

export type ChatPromptSkillStatus = "disabled" | "enabled" | "review-required";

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

export interface ChatPromptRuntimeView {
  host_version: string;
  mode: string;
  model_id: string | null;
  connector_kind: string | null;
  app_inventory: { app_id: string; display_name: string; version: string }[] | null;
  connection_details: { connector_id: string; profile_id: string } | null;
}

export interface ChatPromptPreview {
  system_prompt: string;
  digest: string;
  layers: ChatPromptLayerView[];
  available_skills: ChatPromptSkillView[];
  runtime: ChatPromptRuntimeView;
}

export interface HostDefaults {
  default_llm_provider: string;
  default_llm_profile: string | null;
  cloud_llm_egress_accepted_profiles: string[];
  app_data_backup_retention: number;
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

// MCP is an adapter protocol, not the internal ontology: these shapes exist
// only to configure which servers the host may connect on request.
export type McpTransportConfig =
  | { kind: "stdio"; command: string; args: string[] }
  | { kind: "streamable-http"; url: string; authentication: McpHttpAuthentication };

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

export type McpExportInteraction = "requires-approval" | "notify" | "silent";
export interface McpExportedCapability { provider: string; capability: string; }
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
export interface McpExportProfileView extends McpExportProfile { id: string; }
export interface McpGatewaySettings {
  enabled: boolean;
  bind_address: string;
  allowed_origins: string[];
  oauth_enabled: boolean;
}
export interface McpGatewayStatus { running: boolean; local_address: string | null; }
/// One recorded MCP-gateway audit event. `event` is the event kind (e.g.
/// "tool-called", "auth-failed"); the remaining fields are present depending
/// on the kind.
export interface McpExportActivity {
  at: string;
  event: string;
  profile?: string;
  tool?: string;
  outcome?: string | null;
  reason?: string | null;
  remote?: string;
}

export interface McpServerStatusView extends McpServerConfigView {
  connected: boolean;
  /** For a connected server: how many of its tools its app may still use. */
  access?: { tools: number; allowed: number } | null;
  /** Only for a server the owner signs in to. */
  sign_in?: McpSignInStatus | null;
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

export interface ConnectorConfig {
  kind: ConnectorKind;
  base_url: string;
  default_model: string;
  default_variant: ModelVariant | null;
  default_text_verbosity: TextVerbosity | null;
  secret_refs: Record<string, string>;
}

export type ModelVariant = "minimal" | "low" | "medium" | "high" | "xhigh" | "max";
export type TextVerbosity = "low" | "medium" | "high";

export interface ConnectorConfigView extends ConnectorConfig {
  id: string;
}

export interface ConnectionTestResult {
  ok: boolean;
  message: string;
}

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

export interface ConfigStorageInfo {
  config_path: string;
  secrets_path: string;
  chat_store_path: string;
  file_resource_registry_path: string;
  profile_registry_path: string;
}

export interface SystemResetRequestResult {
  restart_required: boolean;
}

export type KestralProfileSource = "managed" | "custom-data-dir";

export interface KestralProfileView {
  profile_id: string;
  display_name: string;
  slug: string;
  root: string;
  created_at: string;
  current_runtime: boolean;
  selected_for_next_launch: boolean;
  source: KestralProfileSource;
  launch_args: string[];
  restart_instructions: string;
}

export interface CreateKestralProfileRequest {
  display_name: string;
  slug: string;
}

export interface PortableAppRecovery {
  id: string;
  display_name: string;
  version: string;
  package_digest: string;
}

export interface PortableSecretRecovery {
  owner: string;
  name: string;
}

export interface PortableFileResourceRecovery {
  resource_id: string;
  display_name: string;
  kind: string;
}

export type PortableImportTarget =
  | { kind: "preview" }
  | { kind: "fresh"; display_name: string; slug: string }
  | { kind: "overwrite-current"; confirmation: string };

export interface PortableExportResult {
  path: string;
  sha256: string;
  size: number;
  files: number;
  excluded_secrets: number;
  reinstall_apps: number;
}

export interface PortableImportResult {
  target: string;
  restart_required: boolean;
  restart_instructions: string;
  apps: PortableAppRecovery[];
  secrets: PortableSecretRecovery[];
  file_resources: PortableFileResourceRecovery[];
}

export interface PortableRecoveryStatus {
  version: number;
  imported_at: string;
  apps: PortableAppRecovery[];
  secrets: PortableSecretRecovery[];
  file_resources: PortableFileResourceRecovery[];
}

export type FileResourceKind = "file" | "directory";
export type FileResourceStatus = "active" | "removing" | "missing";
export type FileEntryKind = "file" | "directory" | "symlink" | "other";
export type FileResourceGrantOperation = "list" | "read" | "read-range" | "create-or-replace" | "delete";

export interface FileResourceView {
  resource_id: string;
  display_name: string;
  kind: FileResourceKind;
  created_at: string;
  status: FileResourceStatus;
  watch_enabled: boolean;
}

export interface TrustedFileResourceView extends FileResourceView {
  canonical_path: string;
}

export interface FileEntryView {
  path: string;
  display_name: string;
  kind: FileEntryKind;
  size_bytes: number | null;
  modified_at: string | null;
}

export interface FileListView {
  resource_id: string;
  resource_kind: FileResourceKind;
  entries: FileEntryView[];
}

export interface FileReadView {
  resource_id: string;
  path: string;
  bytes_read: number;
  total_bytes: number;
  truncated: boolean;
  sha256: string;
  content_base64: string;
}

export interface FileWriteView {
  resource_id: string;
  path: string;
  bytes_written: number;
  replaced: boolean;
  sha256: string;
}

export interface FileDeleteView {
  resource_id: string;
  path: string;
  deleted: boolean;
}

export interface InstalledApp {
  manifest: AppManifest;
  content_hash: string;
  installed_at: string;
  icon?: AppIcon | null;
  theme_colors?: AppThemeColor[];
}

export interface AppThemeColor {
  name: string;
  title: string;
  description: string;
  light: string;
  dark: string;
}

export type KestralIconName =
  | "activity"
  | "app-grid"
  | "artifact-box"
  | "book-open"
  | "chat-bubble"
  | "check-square"
  | "pencil-ruler"
  | "settings";

export type AppIcon =
  | { kind: "asset"; media_type: string; data_base64: string }
  | { kind: "kestral"; name: KestralIconName };

/** What the shell can draw. Packages cannot request the clock; it marks Routines. */
export type ShellIcon = AppIcon | { kind: "kestral"; name: "clock" };

export interface ManagedAppRevisionView {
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

export interface Provenance {
  run_id: string;
  capability: CapabilityRef;
  grant_id: string;
  produced_by: string;
  recorded_at: string;
}

export interface Artifact {
  purge?: { version: "1"; at: string; content_sha256: string };
  data_class?: ArtifactDataClass;
  derived_from?: string[];
  artifact_id: string;
  artifact_type: string;
  title: string;
  content: JsonValue;
  provenance: Provenance;
}

export type ArtifactAccessTarget =
  | { kind: "artifact"; artifact_id: string }
  | { kind: "all-artifacts" };

export type Initiator =
  | { kind: "surface-action"; app_id: string; surface: string }
  | { kind: "app"; app_id: string; reason: string }
  | { kind: "run"; app_id: string; parent_run_id: string }
  | { kind: "delegated-run"; app_id: string; parent_run_id: string; delegated_by: string };

export type RunTerminalState = "completed" | "failed" | "cancelled" | "refused" | "interrupted";

// Mirrors the kernel's closed LedgerEvent enum, variant for variant.
export type LedgerEvent =
  | { kind: "run-started"; run_id: string; initiator: Initiator; goal: string }
  | {
      kind: "capability-invoked";
      run_id: string;
      capability: CapabilityRef;
      grant_id: string;
      input_sha256: string;
      data_scope: DataScope;
    }
  | {
      kind: "capability-completed";
      run_id: string;
      capability: CapabilityRef;
      grant_id: string;
      result_sha256: string;
      data_scope: DataScope;
    }
  | {
      kind: "capability-failed";
      run_id: string;
      capability: CapabilityRef;
      grant_id: string;
      error: string;
      data_scope: DataScope;
    }
  | {
      kind: "invocation-refused";
      run_id: string;
      capability: CapabilityRef;
      reason: DenialReason;
      data_scope: DataScope;
    }
  | {
      kind: "invocation-cancelled";
      run_id: string;
      capability: CapabilityRef;
      data_scope: DataScope;
    }
  | {
      kind: "approval-requested";
      run_id: string;
      capability: CapabilityRef;
      grant_id: string;
      data_scope: DataScope;
    }
  | {
      kind: "approval-granted";
      run_id: string;
      capability: CapabilityRef;
      grant_id: string;
      data_scope: DataScope;
    }
  | {
      kind: "approval-denied";
      run_id: string;
      capability: CapabilityRef;
      grant_id: string;
      data_scope: DataScope;
    }
  | {
      kind: "approval-expired";
      run_id: string;
      capability: CapabilityRef;
      grant_id: string;
      data_scope: DataScope;
    }
  | {
      kind: "artifact-produced";
      run_id: string;
      artifact_id: string;
      artifact_type: string;
    }
  | { kind: "run-ended"; run_id: string; terminal_state: RunTerminalState };

export interface LedgerRecord {
  sequence: number;
  recorded_at: string;
  event: LedgerEvent;
}

export interface SurfaceBinding {
  app_id: string;
  surface: string;
  instance_id: string;
}

export interface SurfaceStateEntry {
  revision: number;
  value: JsonObject | null;
}

export interface ManagedDataRecord {
  id: string;
  revision: number;
  created_at: string;
  updated_at: string;
  value: JsonObject;
}

export type ManagedDataV2ReadResult =
  | { kind: "record-get"; record: ManagedDataV2Record | null }
  | { kind: "record-list"; records: ManagedDataV2Record[]; nextAfter: string | null }
  | { kind: "document-get"; document: ManagedDocumentRecord | null }
  | { kind: "document-list"; documents: ManagedDocumentRecord[]; nextAfter: string | null }
  | {
      kind: "document-content";
      document: ManagedDocumentRecord;
      offset: number;
      contentBase64: string;
      contentLength: number;
    };

export interface ManagedDataV2Record {
  id: string;
  revision: number;
  createdAt: string;
  updatedAt: string;
  value: JsonObject;
}

export interface ManagedDocumentRecord {
  id: string;
  revision: number;
  createdAt: string;
  updatedAt: string;
  metadata: JsonObject;
  contentSha256: string;
  contentLength: number;
}

export interface ManagedDataV2ReadSnapshotResult {
  generation: number;
  results: ManagedDataV2ReadResult[];
}

export interface ManagedDataV2BatchBeginResult {
  batchId: string;
  generation: number;
  documents: Array<{ stageId: string; documentId: string }>;
}

export interface EventInboxStatus {
  queued_events: number;
  dropped_events: number;
}

// Minimized metadata for subscribed events and the app's own run history.
export type AppDataChangeKind = "created" | "updated" | "deleted" | "completed" | "availability-changed";

export type AppEventView =
  | {
      kind: "run-event";
      topic: string;
      run_id: string;
      actor: string;
      capability: CapabilityRef | null;
      artifact_id: string | null;
      terminal_state: RunTerminalState | null;
    }
  | {
      kind: "app-data-changed";
      provider_app_id: string;
      resource_ref: string;
      revision: number;
      change_kind: AppDataChangeKind;
    };

// A host-owned isolated document route for one custom app surface.
export interface SurfaceUiBundle {
  protocol_version: number;
  document_url: string;
}

export interface ActionIntent {
  capability: CapabilityRef;
  input: JsonObject;
  data_scope: DataScope;
  goal: string;
}

export type RefusalReason =
  | "no-grant"
  | "grant-expired"
  | "grant-revoked"
  | "approval-denied"
  | "approval-expired"
  | "cancelled"
  | "data-egress-blocked";

export type InvocationResult =
  | { kind: "completed"; result: JsonValue; artifacts: Artifact[] }
  | { kind: "refused"; reason: RefusalReason }
  | { kind: "failed"; error: string };

export interface SurfaceActionOutcome {
  run_id: string;
  result: InvocationResult;
}

// Trusted-chrome event payloads (emitted by the shell's ShellChrome).
export interface GrantIssuancePrompt {
  app_id: string;
  app_display_name: string;
  scope: GrantScope;
  data_scope: DataScope;
  condition: GrantCondition;
  duration: GrantDuration;
  reason: string;
}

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

export interface EventSubscriptionPrompt {
  app_id: string;
  app_display_name: string;
  topics: string[];
}

// One app's entire install request, presented as a single checklist so the
// user grants (or denies) all of it in one decision.
export interface InstallApprovalPrompt {
  app_id: string;
  app_display_name: string;
  event: EventSubscriptionPrompt | null;
  grants: GrantIssuancePrompt[];
}

export interface ApprovalFacts {
  file_write?: {
    /** `null` when the host could not look it up. */
    resource_name: string | null;
    relative_path: string;
    replaces_existing: boolean | null;
    bytes: number;
    text: string | null;
    text_truncated: boolean;
  };
  file_read?: FileReadFacts;
  binary?: Array<{ field: string; media_type: string | null; bytes: number }>;
  /** The input with binary data replaced by its size. */
  outline?: { text: string; truncated: boolean };
  model_request?: {
    message: string | null;
    message_truncated: boolean;
    earlier_messages: number;
    instruction_chars: number;
    /** Names of input fields the summary does not describe. */
    other_fields: string[];
  };
}

export type ChromeRequest =
  | { kind: "grant-issuance"; request_id: number; expires_at: string; prompt: GrantIssuancePrompt }
  | {
      kind: "capability-approval";
      request_id: number;
      expires_at: string;
      prompt: CapabilityApprovalPrompt;
      /** What the host itself knows about the input. */
      facts?: ApprovalFacts;
    }
  | {
      kind: "event-subscription";
      request_id: number;
      expires_at: string;
      prompt: EventSubscriptionPrompt;
    }
  | {
      kind: "install-approval";
      request_id: number;
      expires_at: string;
      prompt: InstallApprovalPrompt;
    };

export type LlmOAuthPrompt =
  | { type: "text"; message: string; placeholder: string | null }
  | { type: "secret"; message: string; placeholder: string | null }
  | { type: "manual_code"; message: string; placeholder: string | null }
  | {
      type: "select";
      message: string;
      options: Array<{ id: string; label: string; description: string | null }>;
    };

export type LlmOAuthEvent =
  | { kind: "auth-url"; session_id: string; url: string; instructions: string | null }
  | {
      kind: "device-code";
      session_id: string;
      user_code: string;
      verification_uri: string;
      interval_seconds: number | null;
      expires_in_seconds: number | null;
    }
  | { kind: "progress"; session_id: string; message: string }
  | {
      kind: "prompt";
      session_id: string;
      prompt_id: string;
      prompt: LlmOAuthPrompt;
    }
  | { kind: "completed"; session_id: string }
  | { kind: "failed"; session_id: string; message: string }
  | { kind: "cancelled"; session_id: string };

export type ChromeNotice =
  | {
      kind: "grant-use";
      app_id: string;
      capability: CapabilityRef;
      grant_id: string;
      run_id: string;
    }
  | {
      kind: "lease-conflict";
      resource: string;
      holding_run: string;
      requesting_run: string;
    }
  | {
      kind: "routine-status";
      routine_name: string;
      message: string;
      run_id: string | null;
    };

export interface TrustedNoticeRecord {
  sequence: number;
  recorded_at: string;
  acknowledged_at: string | null;
  notice: ChromeNotice;
}

// -- App manager (install / lifecycle) ---------------------------------------

export interface AppSurfaceInfo {
  name: string;
  kind: string;
  title: string;
  has_custom_ui: boolean;
}

export type BackendAuthorityMode = "sandboxed" | "unsandboxed";

export interface AppStatusView {
  id: string;
  display_name: string;
  version: string;
  description: string;
  bundled: boolean;
  enabled: boolean;
  status: "active" | "disabled" | "failed";
  /** The app's native code runs with the full access of the user account. */
  unsandboxed: boolean;
  status_detail: string | null;
  backend_kind: string;
  signature: string;
  publisher: string | null;
  missing_permissions: number;
  surfaces: AppSurfaceInfo[];
  min_host_version: string | null;
  installed_at: string | null;
  revisions: ManagedAppRevisionView[];
  active_revision_id?: string | null;
  extension_contributions: AppExtensionContributionView[];
  removable: boolean;
}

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

export type ManagedAppOperation =
  | "install"
  | "update"
  | "reinstall"
  | "version-conflict"
  | "downgrade"
  | "revert";

export type ManagedAppVersionRelation = "same" | "higher" | "lower";
export type ManagedAppPublisherContinuity = "same" | "changed" | "new" | "unknown";

export interface ManagedAppPermissionDiff<T> {
  unchanged: T[];
  added: T[];
  widened: T[];
  removed: T[];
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

export interface ManagedAppExtensionWarning {
  contributor_app_id: string;
  extension_point: string;
  surface: string;
  contribution_contract_version: number;
  current_target_contract_version: number;
  target_contract_version: number | null;
}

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

export interface ManagedAppDataTransition {
  source_format_version: number | null;
  target_format_version: number;
  destructive: boolean;
  reverse_migration: boolean;
}

export type SignatureStatus =
  | { kind: "unsigned" }
  | { kind: "valid-unknown-key"; key_id: string }
  | { kind: "trusted"; key_id: string; scope: TrustScope }
  | { kind: "invalid"; reason: string }
  | { kind: "revoked"; key_id: string; scope: TrustScope };

export interface CapabilitySummary {
  name: string;
  description: string;
  effect: string;
}
export interface GrantRequestSummary {
  /** The other app that would be allowed to use this one. */
  holder?: string;
  scope_label: string;
  data_scope_label: string;
  condition: string;
  reason: string;
  duration_label: string;
}
export interface InspectionSurfaceSummary {
  name: string;
  kind: string;
  title: string;
  has_custom_ui: boolean;
}
export interface ConfigSummary {
  name: string;
  title: string;
  description: string;
}
export interface SecretSummary {
  connector: string;
  name: string;
  description: string;
}
export interface PublisherView {
  name: string;
  homepage: string | null;
  key_id: string | null;
}

export type TrustScope =
  | { kind: "app-id"; app_id: string }
  | { kind: "namespace-prefix"; namespace_prefix: string };

export type TrustStatus = "trusted" | "revoked";

export interface TrustRecord {
  key_id: string;
  public_key: string;
  scope: TrustScope;
  status: TrustStatus;
}

export interface TrustKeyRequest {
  key_id: string;
  public_key: string;
  scope: TrustScope;
}

export interface RevokeKeyRequest {
  key_id: string;
  scope: TrustScope;
}

export interface PackageInspection {
  staged_id: string;
  package_digest: string;
  id: string;
  version: string;
  display_name: string;
  description: string;
  publisher: PublisherView | null;
  license: string | null;
  signature: SignatureStatus;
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
  surfaces: InspectionSurfaceSummary[];
  config: ConfigSummary[];
  secrets: SecretSummary[];
  artifact_types: string[];
  event_subscriptions: string[];
  integrity_ok: boolean;
  integrity_error: string | null;
  warnings: string[];
  installable: boolean;
  blocking_error: string | null;
  /** Exactly these files are the installed version. */
  already_installed?: boolean;
  /** The version the app manager holds, also while the app is disabled. */
  installed_version?: string;
  /** Data of an earlier install is still here. */
  retained_data?: boolean;
}

export interface AppDataTransitionSummary {
  from: number;
  to: number;
  destructive: boolean;
}

export interface AppDataSummary {
  kind: "none" | "versioned" | "host-managed";
  format_version: number | null;
  migration_protocol_version: number | null;
  transitions: AppDataTransitionSummary[];
  contract_version: number | null;
  total_bytes: number | null;
  batch_operations: number | null;
  collections: ManagedDataCollectionSummary[];
  documents: ManagedDocumentCollectionSummary[];
  proposals: ManagedDataProposalSummary[];
}

export interface ManagedDataCollectionSummary {
  name: string;
  schema: JsonObject;
  operations: ("get" | "list" | "create" | "replace" | "delete" | "transaction")[];
  records: number;
  record_bytes: number;
  query_results: number;
  indexes: string[];
  unique_indexes: string[];
}

export interface ManagedDocumentCollectionSummary {
  name: string;
  metadata_schema: JsonObject;
  operations: ("get" | "list" | "create" | "replace" | "update-metadata" | "delete")[];
  documents: number;
  metadata_bytes: number;
  content_bytes: number;
}

export interface ManagedDataProposalSummary {
  capability: string;
  artifact_type: string;
  title: string;
  description: string;
  target_kind: "collection" | "record" | "document";
  collection: string;
  max_payload_bytes: number;
  payload_schema: JsonObject;
}

export interface ExtensionContributionSummary {
  target_app: string;
  extension_point: string;
  contract_version: number;
  surface: string;
}

export type ChatMessageRole = "user" | "assistant" | "system" | "tool-status";
export type ChatMessageStatus = "pending" | "completed" | "interrupted" | "failed" | "cancelled";

export interface ChatMessageView {
  id: string;
  role: ChatMessageRole;
  text: string;
  /** Provider-supplied reasoning, when exposed by the selected model. */
  reasoning?: string | null;
  run_id: string | null;
  artifact_ids: string[];
  attachments?: ChatAttachment[];
  status: ChatMessageStatus | null;
  /** Client idempotency key; present on user messages sent by this UI. */
  client_request_id?: string | null;
  /** Host-stamped RFC 3339 creation time. */
  created_at: string;
  /**
   * Host-stamped RFC 3339 time at which the full text became available. Null
   * only while a message is still pending.
   */
  completed_at: string | null;
  /** Set for a message written in another assistant. */
  imported?: ChatMessageOrigin;
}

export interface ChatThread {
  id: string;
  resource_id: string;
  revision: number;
  title: string;
  created_at: string;
  updated_at: string;
  /** Set for a thread taken over from another assistant. */
  imported?: ChatImportOrigin;
  /** Left out while the owner changed nothing and no summary exists. */
  history?: ChatHistoryState;
  messages: ChatMessageView[];
  prompt_receipts?: Record<string, ChatCompositionReceipt>;
  contributions?: ChatContribution[];
  /** Attached to the message being written. */
  draft_attachments?: ChatAttachment[];
  injected_contexts: ChatInjectedContext[];
  injected_context_tombstones?: { source_app_id: string; item_id: string; revision: number }[];
  assistant_profile_ref?: string | null;
  assistant_profile_receipt?: ChatProfileReceipt | null;
  model_profile_ref?: string | null;
  model_profile_receipt?: ChatModelProfileReceipt | null;
  chat_agent_engine_ref?: string | null;
  chat_agent_engine_receipt?: ChatAgentEngineReceipt | null;
  chat_agent_engine_state?: { status: string; fallback_reason?: string | null } | null;
  identity_id?: string | null;
}

export interface IdentitySpec {
  display_name: string;
  agent_app_id: string;
  profile_id: string;
  instructions: string;
  skills: string[];
}

/** Where a principal's model requests can go, derived by the host from live grants. */
export type ModelAccess = "local-only" | "cloud-enabled" | "none";

export interface Identity extends IdentitySpec {
  id: string;
  /** Zone of the pinned model when the owner approved the identity. */
  zone: string;
  model_access: ModelAccess;
}

/** The principal that the next message in a thread runs as. */
export interface ThreadIdentity {
  /** Null while the thread runs as Chat. */
  identity_id: string | null;
  /** Null when the bound identity was deleted. */
  display_name: string | null;
  model_access: ModelAccess;
}

export interface ChatThreadRef {
  resource_id: string;
  thread_id: string;
  title: string;
  revision: number;
  created_at: string;
  updated_at: string;
}

export interface ChatPublicMessageView {
  message_id: string;
  thread_resource_id: string;
  sequence: number;
  role: "user" | "assistant";
  status: ChatMessageStatus;
  text: string;
  artifact_refs: string[];
  run_ref: string | null;
  created_at: string;
  completed_at: string | null;
}

export interface ChatContextBlock {
  source_app_id: string;
  source_app_version: string;
  contract: number;
  item_id: string;
  title: string;
  snapshot_revision: number;
  completeness: "complete" | "truncated";
  content_kind: "text-snapshot" | "artifact-ref" | "resource-ref" | "app-state";
  content_digest: string;
  content: JsonValue;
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
  layers: { id: string; kind: string; title: string; source: string | null; content: string }[];
  injected_context: ChatInjectedContextReceipt | null;
  history?: ChatHistoryReceipt;
  recalls?: ChatRecallReceipt[];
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

export interface ChatInjectedContextReceipt {
  message_digest: string;
  entries: {
    source_app_id: string;
    source_app_name: string;
    source_app_version: string;
    item_id: string;
    revision: number;
    source_run_id: string;
    grant_id: string;
    content_digest: string;
  }[];
  exact_message: string | null;
}

export type ChatContributionKind = "text-snapshot" | "artifact-ref" | "resource-ref" | "draft-proposal";
export type ChatContributionCompleteness = "complete" | "truncated" | "unavailable";
export type ChatContributionLifecycle = "draft" | "accepted" | "removed" | "stale" | "failed";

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

export interface AttachChatArtifactResult {
  thread: ChatThread;
  contribution: ChatContribution;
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

export interface ChatProfileView extends ChatProfileReceipt {
  app_display_name: string;
  title: string;
  description: string;
  suggested_capability_refs: string[];
  suggested_agent_engine_contract: string | null;
  availability: string;
  availability_reason: string | null;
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
  prompt?: ChatModelProfilePrompt | null;
}

export interface ChatModelProfilePrompt {
  layer_ids: string[];
  custom_texts: string[];
}

export interface ChatModelProfileView extends ChatModelProfileReceipt {
  source_app_name: string;
  description: string;
  effective_tool_refs: string[];
  unavailable_tool_refs: string[];
  available: boolean;
  availability_reason: string | null;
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

export interface ChatAgentEngineReceipt {
  app_id: string;
  version: string;
  contract: string;
}

export interface ChatThreadSummary {
  id: string;
  title: string;
  created_at: string;
  updated_at: string;
  message_count: number;
  identity_id?: string | null;
}

// What the chat app answers for one message (chat_app.rs::ChatReply).
export interface SendChatMessageResult {
  thread: ChatThread;
}

export interface ChatStreamEvent {
  /** `app-call`: the model waits for the app whose ID is the content. */
  kind: "llm-stream-start" | "llm-stream-delta" | "app-call" | "summarizing";
  content: string;
  reasoning: string;
}

export const bootstrapStartupApps = () => invoke<void>("bootstrap_startup_apps");
export const getActiveKestralProfile = () => invoke<KestralProfileView>("get_active_kestral_profile");
export const listKestralProfiles = () => invoke<KestralProfileView[]>("list_kestral_profiles");
export const createKestralProfile = (request: CreateKestralProfileRequest) =>
  invoke<KestralProfileView>("create_kestral_profile", { request });
export const deleteKestralProfile = (profileId: string) =>
  invoke<void>("delete_kestral_profile", { profileId });
export const exportPortableProfile = (destination: string, replaceExisting = false) =>
  invoke<PortableExportResult>("export_portable_profile", { destination, replaceExisting });
export const importPortableProfile = (archivePath: string, target: PortableImportTarget) =>
  invoke<PortableImportResult>("import_portable_profile", { archivePath, target });
export const getPortableRecoveryStatus = () =>
  invoke<PortableRecoveryStatus | null>("get_portable_recovery_status");
export const putChatImportPart = (part: ChatImportPart) => invoke<void>("put_chat_import_part", { part });
export const finishChatImport = (request: ChatImportRequest) => invoke<ChatImportResult>("finish_chat_import", { request });
export const listChatImports = () => invoke<ChatImportView[]>("list_chat_imports");
export const undoChatImport = (importId: string) => invoke<ChatImportUndone>("undo_chat_import", { importId });
export const searchChats = (search: ChatSearch) => invoke<ChatSearchPage>("search_chats", { search });
export const listChatThreads = () => invoke<ChatThreadSummary[]>("list_chat_threads");
export const listIdentities = () => invoke<Identity[]>("list_identities");
export const getThreadIdentity = (threadId: string) =>
  invoke<ThreadIdentity>("get_thread_identity", { threadId });
export const createIdentity = (request: IdentitySpec) =>
  invoke<void>("create_identity", { request });
export const updateIdentity = (id: string, request: IdentitySpec) =>
  invoke<void>("update_identity", { id, request });
export const deleteIdentity = (id: string) => invoke<void>("delete_identity", { id });
export const bindThreadIdentity = (threadId: string, identityId: string) =>
  invoke<void>("bind_thread_identity", { threadId, identityId });
export const getChatThread = (threadId: string) => invoke<ChatThread>("get_chat_thread", { threadId });
export const getChatPromptPreview = (candidateConfig?: JsonObject, threadId?: string) =>
  (candidateConfig
    ? invoke<ChatPromptPreview>("get_chat_prompt_preview", { candidateConfig, threadId })
    : invoke<ChatPromptPreview>("get_chat_prompt_preview", { threadId }));
export const listChatProfiles = () => invoke<ChatProfileView[]>("list_chat_profiles");
export const listChatModelProfiles = () =>
  invoke<ChatModelProfileView[]>("list_chat_model_profiles");
export const listChatAgentEngines = () => invoke<ChatAgentEngineView[]>("list_chat_agent_engines");
export const setChatModelProfile = (threadId: string, profileRef: string | null) =>
  invoke<ChatThread>("set_chat_model_profile", { threadId, profileRef });
export const setChatThreadProfile = (threadId: string, appId: string, profileName: string) =>
  invoke<ChatThread>("set_chat_thread_profile", { threadId, appId, profileName });
export const setChatAgentEngine = (threadId: string, appId: string | null) =>
  invoke<ChatThread>("set_chat_agent_engine", { threadId, appId });
export const removeChatContribution = (
  threadId: string,
  sourceAppId: string,
  kind: ChatContributionKind,
  itemId: string,
) => invoke<ChatThread>("remove_chat_contribution", { threadId, sourceAppId, kind, itemId });
export const attachChatArtifact = (threadId: string, artifactId: string, title: string) =>
  invoke<AttachChatArtifactResult>("attach_chat_artifact", { threadId, artifactId, title });
export const createChatThread = (agentEngine: string | null = null) =>
  invoke<ChatThread>("create_chat_thread", { agentEngine });
export const renameChatThread = (threadId: string, title: string) =>
  invoke<ChatThread>("rename_chat_thread", { threadId, title });
export const deleteChatThread = (threadId: string) =>
  invoke<void>("delete_chat_thread", { threadId });
export const sendChatMessage = (
  threadId: string,
  message: string,
  requestId: string,
  onStream: (event: ChatStreamEvent) => void,
) => invokeChatWithProgress<SendChatMessageResult, ChatStreamEvent>(
  requestId,
  { threadId, message },
  onStream,
);
export type ChatRequestStatus =
  | { state: "running"; text: string; reasoning: string; working_app: string | null; summarizing: boolean }
  | { state: "completed" }
  | { state: "interrupted" }
  | { state: "unknown" };
/// Reads what the host knows about a send. Never starts or repeats one.
export const getChatRequestStatus = (threadId: string, requestId: string) =>
  invoke<ChatRequestStatus>("get_chat_request_status", { threadId, requestId });
export const putChatImagePart = (threadId: string, uploadId: string, part: ChatImagePart) =>
  invoke<ChatImageUpload>("put_chat_image_part", { threadId, uploadId, part });
export const cancelChatImageUpload = (uploadId: string) =>
  invoke<void>("cancel_chat_image_upload", { uploadId });
export const removeChatAttachment = (threadId: string, sha256: string) =>
  invoke<ChatThread>("remove_chat_attachment", { threadId, sha256 });
export const restoreChatAttachments = (threadId: string, messageId: string) =>
  invoke<ChatThread>("restore_chat_attachments", { threadId, messageId });
export const getChatAttachment = (threadId: string, sha256: string) =>
  invoke<ChatAttachmentContent>("get_chat_attachment", { threadId, sha256 });
export const putChatDocumentPart = (threadId: string, uploadId: string, part: ChatDocumentPart) =>
  invoke<number>("put_chat_document_part", { threadId, uploadId, part });
/** Resolves once an app has read the whole document. */
export const addChatDocument = (threadId: string, uploadId: string) =>
  invoke<ChatThread>("add_chat_document", { threadId, uploadId });
export const getChatDocumentProgress = (uploadId: string) =>
  invoke<ChatDocumentProgress | null>("get_chat_document_progress", { uploadId });
export const cancelChatDocument = (uploadId: string) =>
  invoke<void>("cancel_chat_document", { uploadId });
/** The app that a file with this name would go to. */
export const getChatDocumentApp = (threadId: string, name: string) =>
  invoke<ChatDocumentApp | null>("get_chat_document_app", { threadId, name });
export const getChatContext = (threadId: string) =>
  invoke<ChatContextView>("get_chat_context", { threadId });
export const changeChatHistory = (threadId: string, change: ChatHistoryChange) =>
  invoke<ChatThread>("change_chat_history", { threadId, change });
export const getUsage = (range: UsageRange) => invoke<UsageReport>("get_usage", { range });
export const exportUsage = (from: string, to: string) => invoke<string>("get_usage_export", { from, to });
export const clearUsage = () => invoke<void>("clear_usage");
/** Null removes the budget. */
export const setUsageBudget = (profile: string, budget: UsageBudget | null) =>
  invoke<void>("set_usage_budget", { profile, budget });
export const allowUsageOverBudget = (profile: string) =>
  invoke<void>("allow_usage_over_budget", { profile });
export const getChatImageInput = (threadId: string) =>
  invoke<ChatImageInput>("get_chat_image_input", { threadId });
export const transcribeChatAudio = (provider: string, requestId: string, recording: {
  audio_base64: string; mime_type: string; language: string;
}) => invoke<string>("transcribe_chat_audio", { provider, requestId, recording });
export const cancelChatAudio = (requestId: string) => invoke<void>("cancel_chat_audio", { requestId });
export const synthesizeChatSpeech = (provider: string, requestId: string, part: { text: string; sample: string }) =>
  invoke<SpeechAudio>("synthesize_chat_speech", { provider, requestId, part });
export const cancelChatSpeech = (requestId: string) => invoke<void>("cancel_chat_speech", { requestId });
export const cancelChatMessage = (threadId: string) =>
  invoke<void>("cancel_chat_message", { threadId });
export const listApps = () => invoke<InstalledApp[]>("list_apps");
export const listInstalledApps = () => invoke<AppStatusView[]>("list_installed_apps");
export const inspectPackage = (packageDir: string) =>
  invoke<PackageInspection>("inspect_package", { packageDir });
export const inspectGitPackage = (gitUrl: string) =>
  invoke<PackageInspection>("inspect_git_package", { gitUrl });
export const listManagedAppRevisions = (appId: string) =>
  invoke<ManagedAppRevisionView[]>("list_managed_app_revisions", { appId });
export const planManagedAppTransition = (request: ManagedAppTransitionRequest) =>
  invoke<ManagedAppTransitionPlan>("plan_managed_app_transition", { request });
export const applyManagedAppTransition = (plan: ManagedAppTransitionPlan) =>
  invoke<AppStatusView[]>("apply_managed_app_transition", { transitionId: plan.transition_id });
export const installApp = (stagedId: string, packageDigest: string) =>
  invoke<AppStatusView[]>("install_app", { stagedId, packageDigest });
export const setAppEnabled = (appId: string, enabled: boolean) =>
  invoke<AppStatusView[]>("set_app_enabled", { appId, enabled });
export const uninstallApp = (appId: string, purgeSecrets: boolean, purgeData: boolean) =>
  invoke<AppStatusView[]>("uninstall_app", { appId, purgeSecrets, purgeData });
export const listPublisherTrust = () => invoke<TrustRecord[]>("list_publisher_trust");
export const trustPublisherKey = (request: TrustKeyRequest) =>
  invoke<TrustRecord[]>("trust_publisher_key", { request });
export const revokePublisherKey = (request: RevokeKeyRequest) =>
  invoke<TrustRecord[]>("revoke_publisher_key", { request });
export const getHostConfig = () => invoke<HostConfig>("get_host_config");
export const getConfigStorageInfo = () => invoke<ConfigStorageInfo>("get_config_storage_info");
export interface SystemResetStatus {
  pending_since: string | null;
  completed_at: string | null;
}

export const getSystemResetStatus = () => invoke<SystemResetStatus>("get_system_reset_status");

export const cancelSystemReset = () => invoke<void>("cancel_system_reset");

export const dismissSystemResetNotice = () => invoke<void>("dismiss_system_reset_notice");

export const requestSystemReset = (confirmation: string) =>
  invoke<SystemResetRequestResult>("request_system_reset", { confirmation });
export const updateHostConfig = (patch: JsonObject) =>
  invoke<HostConfig>("update_host_config", { patch });
export const getAppConfig = (appId: string) =>
  invoke<JsonObject>("get_app_config", { appId });
export const updateAppConfig = (appId: string, config: JsonObject) =>
  invoke<JsonObject>("update_app_config", { appId, config });
export const compareAndUpdateAppConfig = (
  appId: string,
  expectedConfig: JsonObject,
  config: JsonObject,
) => invoke<CompareAppConfigResult>("compare_and_update_app_config", { appId, expectedConfig, config });
export const listConnectorConfigs = () =>
  invoke<ConnectorConfigView[]>("list_connector_configs");
export const upsertConnectorConfig = (
  connector: ConnectorConfigView,
  acknowledgeDataEgress = false,
) => invoke<ConnectorConfigView>("upsert_connector_config", { connector, acknowledgeDataEgress });
export const deleteConnectorConfig = (connectorId: string) =>
  invoke<void>("delete_connector_config", { connectorId });
export const putSecret = (owner: string, secretName: string, value: string) =>
  invoke<void>("put_secret", { owner, secretName, value });
export const clearSecret = (owner: string, secretName: string) =>
  invoke<void>("clear_secret", { owner, secretName });
/** A reason when keys cannot be stored on the host, otherwise null. */
export const checkCredentialStore = () => invoke<string | null>("check_credential_store");

export const hasSecret = (owner: string, secretName: string) =>
  invoke<boolean>("has_secret", { owner, secretName });
export const listFileResources = () => invoke<FileResourceView[]>("list_file_resources");
export const listTrustedFileResources = () =>
  invoke<TrustedFileResourceView[]>("list_trusted_file_resources");
export const registerFileResource = (path: string) =>
  invoke<TrustedFileResourceView>("register_file_resource", { path });
export const removeFileResource = (resourceId: string) =>
  invoke<void>("remove_file_resource", { resourceId });
export const grantFileResourceAccess = (
  holder: string,
  resourceId: string,
  operations: FileResourceGrantOperation[],
) => invoke<void>("grant_file_resource_access", { holder, resourceId, operations });
export const setFileResourceWatch = (resourceId: string, enabled: boolean) =>
  invoke<TrustedFileResourceView>("set_file_resource_watch", { resourceId, enabled });
export const testConnectorConfig = (connectorId: string) =>
  invoke<ConnectionTestResult>("test_connector_config", { connectorId });
export const startLlmOAuth = (connectorId: string) =>
  invoke<string>("start_llm_oauth", { connectorId });
export const resolveLlmOAuthPrompt = (
  sessionId: string,
  promptId: string,
  value: string | null,
  cancelled: boolean,
) => invoke<void>("resolve_llm_oauth_prompt", { sessionId, promptId, value, cancelled });
export const cancelLlmOAuth = (sessionId: string) =>
  invoke<void>("cancel_llm_oauth", { sessionId });
export const listMcpServers = () => invoke<McpServerStatusView[]>("list_mcp_servers");
export const upsertMcpServer = (server: McpServerConfigView) =>
  invoke<McpServerConfigView>("upsert_mcp_server", { server });
export const deleteMcpServer = (serverId: string) =>
  invoke<void>("delete_mcp_server", { serverId });
export const putMcpHttpAuthSecret = (serverId: string, value: string) =>
  invoke<void>("put_mcp_http_auth_secret", { serverId, value });
export const clearMcpHttpAuthSecret = (serverId: string) =>
  invoke<void>("clear_mcp_http_auth_secret", { serverId });
export const hasMcpHttpAuthSecret = (serverId: string) =>
  invoke<boolean>("has_mcp_http_auth_secret", { serverId });
export const connectMcpServer = (serverId: string, allowUnsafeStdio = false) =>
  invoke<void>("connect_mcp_server", { serverId, allowUnsafeStdio });
export const startMcpSignIn = (serverId: string) =>
  invoke<McpSignInRequest>("start_mcp_sign_in", { serverId });
export const cancelMcpSignIn = (serverId: string) =>
  invoke<void>("cancel_mcp_sign_in", { serverId });
/** Whether the provider confirmed that the access is over. */
export const signOutMcpServer = (serverId: string) =>
  invoke<boolean>("sign_out_mcp_server", { serverId });
export const getMcpSignInReturnAddress = () =>
  invoke<string>("get_mcp_sign_in_return_address");
export const cancelMcpConnect = (serverId: string) =>
  invoke<void>("cancel_mcp_connect", { serverId });
export const disconnectMcpServer = (serverId: string) =>
  invoke<void>("disconnect_mcp_server", { serverId });
export const listMcpExportProfiles = () => invoke<McpExportProfileView[]>("list_mcp_export_profiles");
export const upsertMcpExportProfile = (profile: McpExportProfileView) =>
  invoke<McpExportProfileView>("upsert_mcp_export_profile", { profile });
export const listMcpShareableCapabilities = () =>
  invoke<McpExportedCapability[]>("list_mcp_shareable_capabilities");
export const setMcpExportEnabled = (profileId: string, enabled: boolean) =>
  invoke<void>("set_mcp_export_enabled", { profileId, enabled });
export const deleteMcpExportProfile = (profileId: string) =>
  invoke<void>("delete_mcp_export_profile", { profileId });
export const rotateMcpExportToken = (profileId: string) =>
  invoke<string>("rotate_mcp_export_token", { profileId });
export const revokeMcpExportToken = (profileId: string) =>
  invoke<void>("revoke_mcp_export_token", { profileId });
export const hasMcpExportToken = (profileId: string) =>
  invoke<boolean>("has_mcp_export_token", { profileId });
export const startMcpGateway = () => invoke<McpGatewayStatus>("start_mcp_gateway");
export const stopMcpGateway = () => invoke<void>("stop_mcp_gateway");
export const mcpGatewayStatus = () => invoke<McpGatewayStatus>("mcp_gateway_status");
// Rust declares these audit lines as open JSON, so the contract cannot check them.
export const mcpExportRecentActivity = () =>
  invoke<JsonValue[]>("mcp_export_recent_activity") as Promise<unknown> as Promise<McpExportActivity[]>;
export const discoverConnectorModelsDraft = (
  kind: ConnectorConfigView["kind"],
  baseUrl: string,
  defaultModel: string | null,
  apiKeySecretName: string | null,
) =>
  invoke<ModelListResult>("discover_connector_models_draft", {
    kind,
    baseUrl,
    defaultModel,
    apiKeySecretName,
  });
export const availableCapabilitiesFor = (appId: string) =>
  invoke<CapabilityUseView[]>("available_capabilities_for", { appId });
export const validateExtensionContext = (
  targetApp: string,
  extensionPoint: string,
  context: JsonObject,
) => invoke<void>("validate_extension_context", { targetApp, extensionPoint, context });
export const listGrants = () => invoke<GrantView[]>("list_grants");
export const ledgerRecords = () => invoke<LedgerRecord[]>("ledger_records");
export const listArtifacts = () => invoke<Artifact[]>("list_artifacts");
export const getArtifactFile = (artifactId: string, sha256: string) =>
  invoke<ArtifactFileContent>("get_artifact_file", { artifactId, sha256 });
export const purgeArtifact = (artifactId: string) => invoke<Artifact>("purge_artifact", { artifactId });
export const artifactRetention = () => invoke<Record<string, number>>("artifact_retention");
export const setArtifactRetention = (kind: string, days: number | null) =>
  invoke<void>("set_artifact_retention", { kind, days });
export const grantArtifactAccess = (holder: string, target: ArtifactAccessTarget) =>
  invoke<void>("grant_artifact_access", { holder, target });
// Sandboxed-surface data reads: scoped host-side to the app's own artifacts
// (by kernel provenance) and its own minimized events. Never all artifacts.
export const listAppArtifacts = (appId: string) =>
  invoke<Artifact[]>("list_app_artifacts", { appId });
export const appSurfaceEvents = (appId: string) =>
  invoke<AppEventView[]>("app_surface_events", { appId });
export const eventInboxStatus = (binding: SurfaceBinding) =>
  invoke<EventInboxStatus>("event_inbox_status", { binding });
export const drainEventInbox = (binding: SurfaceBinding) =>
  invoke<AppEventView[]>("drain_event_inbox", { binding });
export const getSurfaceUi = async (appId: string, surface: string) => {
  const bundle = await invoke<SurfaceUiBundle | null>("get_surface_ui", {
    appId,
    surface,
    remote: isRemoteTransport(),
  });
  return bundle === null
    ? null
    : { ...bundle, document_url: resolveHostResourceUrl(bundle.document_url) };
};
export const getSurfaceState = (binding: SurfaceBinding, key: string) =>
  invoke<SurfaceStateEntry>("get_surface_state", { binding, key });
export const putSurfaceState = (
  binding: SurfaceBinding,
  key: string,
  expectedRevision: number,
  value: JsonObject | null,
) => invoke<SurfaceStateEntry>("put_surface_state", {
  binding,
  key,
  expectedRevision,
  value,
});
/** The registered files and folders the app behind this surface may use. */
export const listSurfaceFileResources = (binding: SurfaceBinding) =>
  invoke<SurfaceFileResource[]>("list_surface_file_resources", { binding });
export const putSurfaceFilePart = (binding: SurfaceBinding, part: SurfaceFilePart) =>
  invoke<SurfaceFileStatus>("put_surface_file_part", { binding, part });
export const readSurfaceFile = (binding: SurfaceBinding, request: SurfaceFileRequest) =>
  invoke<SurfaceActionOutcome>("read_surface_file", { binding, request });
export const requestManagedData = (binding: SurfaceBinding, request: ManagedDataCommand) =>
  invoke<JsonValue>("managed_data_request", { binding, request });
export const requestManagedDataV2 = (binding: SurfaceBinding, request: ManagedDataV2Request) =>
  requestManagedData(binding, { contractVersion: 2, request });
export const openSurface = (appId: string, surface: string) =>
  invoke<SurfaceBinding>("open_surface", { appId, surface });
export const closeSurface = (binding: SurfaceBinding) =>
  invoke<void>("close_surface", { binding });
export const submitAction = (
  binding: SurfaceBinding,
  intent: ActionIntent,
  onProgress?: (event: JsonValue) => void,
) => onProgress
  ? invokeHostWithProgress<SurfaceActionOutcome, JsonValue>(
      "submit_action_with_progress",
      { binding, intent },
      onProgress,
    )
  : invoke<SurfaceActionOutcome>("submit_action", { binding, intent });
export const cancelSurfaceAction = (binding: SurfaceBinding, runId: string) =>
  invoke<void>("cancel_surface_action", { binding, runId });
export const revokeGrant = (grantId: string) =>
  invoke<void>("revoke_grant", { grantId });
export const requestAppGrants = (appId: string) =>
  invoke<void>("request_app_grants", { appId });
export const requestManifestGrant = (appId: string, request: GrantRequest) =>
  invoke<void>("request_manifest_grant", { appId, request });
export interface PackagePermissionRequest {
  /** The app whose package declares the request. */
  app_id: string;
  holder: string;
  request: GrantRequest;
}
export const listPackagePermissionRequests = () =>
  invoke<PackagePermissionRequest[]>("list_package_permission_requests");
export const requestPackagePermission = (entry: PackagePermissionRequest) =>
  invoke<void>("request_package_permission", {
    appId: entry.app_id,
    holder: entry.holder,
    request: entry.request,
  });
export const submitPermissionProposal = (artifactId: string) =>
  invoke<PermissionProposalSubmission>("submit_permission_proposal", { artifactId });
export const issueEditorGrant = (request: GrantEditorRequest) =>
  invoke<void>("issue_editor_grant", { request });
export const replaceGrant = (grantId: string, request: GrantEditorRequest) =>
  invoke<void>("replace_grant", { grantId, request });
export const listTrustedNotices = () => invoke<TrustedNoticeRecord[]>("list_trusted_notices");
/** Only "recorded" decided anything; the rest were settled before the answer arrived. */
export type ApprovalResolution = "recorded" | "already-allowed" | "already-refused" | "expired";
export const resolveApproval = (requestId: number, approved: boolean) =>
  invoke<ApprovalResolution>("resolve_approval", { requestId, approved });
/** The complete input of an action awaiting approval; `null` once it is settled. */
export const getApprovalInput = (requestId: number) =>
  invoke<string | null>("get_approval_input", { requestId });
/** What an app's stored entry contains now, read by the host for the owner. */
export type StoredEntry =
  | {
      state: "found";
      fields: { name: string; value: string; truncated: boolean }[];
      omitted: number;
      content_bytes: number | null;
    }
  | { state: "missing" }
  | { state: "unavailable" };
export const getAppDataEntry = (resourceId: string) =>
  invoke<StoredEntry>("get_app_data_entry", { resourceId });
/** Permission requests denied because nobody answered in time. */
export const listTimedOutRequests = () => invoke<ChromeRequest[]>("list_timed_out_requests");
export const dismissTimedOutRequest = (requestId: number) =>
  invoke<void>("dismiss_timed_out_request", { requestId });

export const resolveInstallApproval = (
  requestId: number,
  eventApproved: boolean | null,
  grantApprovals: boolean[],
) =>
  invoke<ApprovalResolution>("resolve_install_approval", {
    requestId,
    eventApproved,
    grantApprovals,
  });
