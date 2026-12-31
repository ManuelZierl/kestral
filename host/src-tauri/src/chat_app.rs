//! Chat — the product's face, and deliberately an ordinary app (architecture
//! acceptance criterion 1).
//!
//! Chat holds no privileged path into the kernel. It is installed through
//! the same phased kernel install as every other app, its permissions are
//! ordinary grants confirmed through trusted chrome, and every message it
//! handles becomes a run through the public action path — attribution,
//! grant checks, approvals, and ledger records included. The shell renders
//! its declared conversation surface and forwards messages; nothing more.
//!
//! The message interpreter is now LLM-driven: Chat queries the kernel for
//! grant-aware available capabilities, converts them to tool definitions,
//! and drives a tool-use loop through the LLM provider app. Every LLM call
//! and every tool call is a kernel-mediated child run.

pub(crate) mod context_budget;
mod history;
mod planning;
mod prompt;
mod selection;
mod session;
pub(crate) use history::{conversation_history, HistoryTurn, INCOMPLETE_REPLY_PREFIX};
pub use planning::{prepare_chat_message, ChatStart};
pub(crate) use planning::{
    prepare_chat_message_with_prompt_for_consumer, tool_tokens, ChatExecutionEngine,
};
use prompt::compose_prompt;
pub(crate) use prompt::current_prompt_preview_for;
pub(crate) use prompt::hash_skill;
pub use prompt::{current_prompt_preview, system_prompt};
use selection::compatible_granted_agent_engines;
pub use selection::{
    list_available_profiles, list_chat_agent_engines, new_chat_engine,
    resolve_chat_agent_engine_selection,
};
pub(crate) use selection::{resolve_engine_for, resolve_live_profile, resolve_profile_selection};
pub use session::{ChatSession, ChatStep, PreparedChatInvocation};

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use app_host_kernel::ids::{
    AppId, CapabilityName, ConfigName, ExtensionPointName, RunId, SurfaceName,
};
use app_host_kernel::invocation::{
    CapabilityOutcome, HandlerFailure, InvocationResult, RefusalReason,
};
use app_host_kernel::kernel::{Kernel, PrepareInvocation, PreparedInvocation};
use app_host_kernel::manifest::{
    seal, AppManifest, AssistantProfileDeclaration, ConfigDeclaration, ExtensionPointDeclaration,
    GrantRequest, SealedManifest,
};
use app_host_kernel::primitives::artifact::Artifact;
use app_host_kernel::primitives::capability::{
    CapabilityDeclaration, CapabilityEffect, CapabilityRef,
};
use app_host_kernel::primitives::grant::{DataScope, GrantCondition, GrantDuration, GrantScope};
use app_host_kernel::primitives::run::{Initiator, RunTerminalState};
use app_host_kernel::primitives::surface::{SurfaceDeclaration, SurfaceKind};
use app_host_kernel::JsonObject;

use crate::chat_attachments::ImageSource;
use crate::chat_runtime::{capability_label, tool_refusal_message};
use crate::chat_store::{
    AuthorizedChatInjectedContext, ChatAttachment, ChatContribution, ChatInjectedContext,
    ChatInjectedContextEntryReceipt, ChatInjectedContextReceipt, ChatInjectedContextUpdate,
    ChatMessage, ChatMessageRole, ChatMessageStatus, MAX_INJECTED_CONTEXTS_PER_SOURCE,
    MAX_INJECTED_CONTEXTS_PER_THREAD, MAX_INJECTED_CONTEXT_CHARS,
    MAX_INJECTED_CONTEXT_CHARS_PER_SOURCE, MAX_INJECTED_CONTEXT_CHARS_PER_THREAD,
};
use crate::llm_client::{
    ChatImage, ChatMessage as LlmChatMessage, LlmResponse, ToolCall, ToolCallFunction,
    ToolDefinition,
};
use crate::stored_files::StoredFiles;
use crate::tool_mapping;
use std::sync::{Arc, Mutex};

pub const DEFAULT_MAX_LLM_ITERATIONS: usize = 10;
/// For a tool the model calls. The owner can stop it, and an app that does not
/// answer has a shorter limit of its own.
const TOOL_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const FALLBACK_LLM_TIMEOUT: Duration = crate::llm_client::INVOCATION_TIMEOUT;
const AGENT_RUN: &str = "agent.run";
const LLM_PROVIDER: &str = "llm-provider";
const LLM_GENERATE: &str = "llm.generate";
pub const MESSAGE_ACTIONS_CONTRACT: u32 = 6;
pub const COMPOSER_CONTEXT_CONTRACT: u32 = 1;
pub const COMPOSER_ACTIONS_CONTRACT: u32 = 1;
pub const THREAD_ACTIONS_CONTRACT: u32 = 1;
pub const THREAD_PRINCIPAL_ACTIONS_CONTRACT: u32 = 1;
pub const CHAT_INJECT_USER_CONTEXT: &str = "chat.inject_user_context";
const MAX_CUSTOM_INSTRUCTIONS_CHARS: usize = 16 * 1024;
const MAX_SKILL_CONTENT_CHARS: usize = 8 * 1024;
const MAX_TOTAL_SKILL_CONTENT_CHARS: usize = 32 * 1024;
const MAX_SYSTEM_PROMPT_CHARS: usize = 64 * 1024;
const MAX_SKILL_COUNT: usize = 32;
pub const CHAT_AGENT_ENGINE_CONTRACT: &str = "agent.run";

#[derive(Debug, Clone, Default)]
pub(crate) struct ChatModelSettings {
    pub provider_profile_ref: Option<String>,
    pub provider_egress_zone: Option<crate::config::LlmEgressZone>,
    pub model: Option<String>,
    pub reasoning: Option<String>,
    pub temperature: Option<f64>,
    pub max_output_tokens: Option<u64>,
    /// `None` preserves Chat's normal granted-tool catalog. `Some`, including
    /// an empty set, narrows that catalog to the configured profile allowlist.
    pub allowed_tool_refs: Option<BTreeSet<String>>,
    pub receipt: Option<crate::chat_model_profiles::ChatModelProfileReceipt>,
}

pub fn chat_app_id() -> AppId {
    AppId::new("chat")
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub enum ChatPromptLayerKind {
    Protocol,
    AssistantInstructions,
    Skill,
    RuntimeContext,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChatPromptLayerView {
    pub id: String,
    pub kind: ChatPromptLayerKind,
    pub title: String,
    pub source: Option<String>,
    pub content: String,
    pub editable: bool,
    pub included: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub enum ChatPromptSkillStatus {
    Disabled,
    Enabled,
    ReviewRequired,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChatPromptSkillView {
    pub app_id: String,
    pub app_display_name: String,
    pub app_version: String,
    pub skill_name: String,
    pub description: String,
    pub instructions: String,
    pub content_hash: String,
    pub status: ChatPromptSkillStatus,
    pub status_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChatPromptRuntimeView {
    pub host_version: String,
    pub mode: String,
    pub model_id: Option<String>,
    pub connector_kind: Option<String>,
    pub app_inventory: Option<Vec<ChatPromptAppInventoryView>>,
    pub connection_details: Option<ChatPromptConnectionDetailsView>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChatPromptAppInventoryView {
    pub app_id: String,
    pub display_name: String,
    pub version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChatPromptConnectionDetailsView {
    pub connector_id: String,
    pub profile_id: String,
}

#[derive(Debug, Clone)]
pub(crate) struct ChatSkillSelection {
    app_id: String,
    skill_name: String,
    content_hash: String,
}

#[derive(Debug, Clone)]
pub struct ChatPromptConfig {
    use_default_instructions: bool,
    custom_instructions: String,
    enabled_skills: Vec<ChatSkillSelection>,
    show_runtime_identity: bool,
    show_app_inventory: bool,
    show_connection_details: bool,
    record_injected_context: bool,
}

impl ChatPromptConfig {
    pub fn parse(value: &JsonObject) -> Result<Self, String> {
        let allowed = [
            "use_default_instructions",
            "custom_instructions",
            "enabled_skills",
            "show_runtime_identity",
            "show_app_inventory",
            "show_connection_details",
            "record_injected_context",
            "max_iterations",
            "show_metadata",
            "show_thinking",
            "long_chats",
            "history_tokens",
            "reply_tokens",
        ];
        for key in value.keys() {
            if !allowed.contains(&key.as_str()) {
                return Err(format!("unknown chat config field '{key}'"));
            }
        }
        let use_default_instructions = read_bool(value, "use_default_instructions", true)?;
        let custom_instructions = read_string(value, "custom_instructions", "")?;
        if custom_instructions.chars().count() > MAX_CUSTOM_INSTRUCTIONS_CHARS {
            return Err(format!(
                "custom_instructions must be at most {MAX_CUSTOM_INSTRUCTIONS_CHARS} characters"
            ));
        }
        let enabled_skills = parse_skill_selections(value.get("enabled_skills"))?;
        Ok(Self {
            use_default_instructions,
            custom_instructions,
            enabled_skills,
            show_runtime_identity: read_bool(value, "show_runtime_identity", true)?,
            show_app_inventory: read_bool(value, "show_app_inventory", false)?,
            show_connection_details: read_bool(value, "show_connection_details", false)?,
            record_injected_context: read_bool(value, "record_injected_context", false)?,
        })
    }

    pub(crate) fn records_injected_context(&self) -> bool {
        self.record_injected_context
    }

    pub(crate) fn with_profile_skills(
        mut self,
        profile_skills: Vec<ChatSkillSelection>,
    ) -> Result<Self, String> {
        for skill in profile_skills {
            if self.enabled_skills.iter().any(|existing| {
                existing.app_id == skill.app_id && existing.skill_name == skill.skill_name
            }) {
                continue;
            }
            self.enabled_skills.push(skill);
        }
        if self.enabled_skills.len() > MAX_SKILL_COUNT {
            return Err(format!(
                "selected assistant profile exceeds the {MAX_SKILL_COUNT}-skill prompt limit"
            ));
        }
        Ok(self)
    }

    pub(crate) fn with_identity_context(
        mut self,
        instructions: &str,
        skills: &[String],
    ) -> Result<Self, String> {
        let mut content = instructions.trim().to_string();
        if skills.iter().any(|skill| skill.trim().is_empty()) {
            return Err("identity skills must not be empty".into());
        }
        if !skills.is_empty() {
            if !content.is_empty() {
                content.push_str("\n\n");
            }
            content.push_str("Identity-enabled skills (prompt guidance only):\n");
            for skill in skills {
                content.push_str("- ");
                content.push_str(skill.trim());
                content.push('\n');
            }
        }
        if content.chars().count() > MAX_CUSTOM_INSTRUCTIONS_CHARS {
            return Err(format!(
                "identity instructions and skills must be at most {MAX_CUSTOM_INSTRUCTIONS_CHARS} characters"
            ));
        }
        if !content.is_empty() {
            // Chat's own Kestral-default setting must not hide them.
            self.use_default_instructions = false;
            self.custom_instructions = content;
        }
        Ok(self)
    }
}

fn parse_skill_selections(value: Option<&Value>) -> Result<Vec<ChatSkillSelection>, String> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let items = value
        .as_array()
        .ok_or_else(|| "invalid chat config field 'enabled_skills'".to_string())?;
    if items.len() > MAX_SKILL_COUNT {
        return Err(format!(
            "enabled_skills must contain at most {MAX_SKILL_COUNT} items"
        ));
    }
    let mut identities = std::collections::BTreeSet::new();
    items
        .iter()
        .map(|item| {
            let object = item
                .as_object()
                .ok_or_else(|| "enabled_skills entries must be objects".to_string())?;
            if object.len() != 3
                || !object.contains_key("app_id")
                || !object.contains_key("skill_name")
                || !object.contains_key("content_hash")
            {
                return Err(
                    "enabled_skills entries require only app_id, skill_name, and content_hash"
                        .into(),
                );
            }
            let read = |key: &str| {
                object
                    .get(key)
                    .and_then(Value::as_str)
                    .filter(|value| !value.trim().is_empty() && value.chars().count() <= 128)
                    .ok_or_else(|| format!("invalid enabled_skills.{key}"))
            };
            let app_id = read("app_id")?.to_string();
            let skill_name = read("skill_name")?.to_string();
            let content_hash = read("content_hash")?.to_string();
            if !content_hash.bytes().all(|byte| byte.is_ascii_hexdigit())
                || content_hash.len() != 64
            {
                return Err("invalid enabled_skills.content_hash".into());
            }
            if !identities.insert((app_id.clone(), skill_name.clone())) {
                return Err(format!("duplicate enabled skill '{app_id}/{skill_name}'"));
            }
            Ok(ChatSkillSelection {
                app_id,
                skill_name,
                content_hash,
            })
        })
        .collect()
}

#[derive(Debug, Clone)]
pub struct ChatPromptRuntimeInput {
    pub host_version: String,
    pub mode: String,
    pub model_id: String,
    pub connector_kind: String,
    pub connector_id: String,
    pub profile_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChatPromptPreview {
    pub system_prompt: String,
    pub digest: String,
    pub layers: Vec<ChatPromptLayerView>,
    pub available_skills: Vec<ChatPromptSkillView>,
    pub runtime: ChatPromptRuntimeView,
}

struct RuntimeViewResult {
    runtime: ChatPromptRuntimeView,
    layer_content: String,
}

fn obj(value: Value) -> JsonObject {
    match value {
        Value::Object(object) => object,
        _ => unreachable!("literals below are objects"),
    }
}

fn read_bool(config: &JsonObject, key: &str, default: bool) -> Result<bool, String> {
    match config.get(key) {
        None => Ok(default),
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(format!("invalid chat config field '{key}'")),
    }
}

fn read_string(config: &JsonObject, key: &str, default: &str) -> Result<String, String> {
    match config.get(key) {
        None => Ok(default.to_string()),
        Some(Value::String(value)) => Ok(value.clone()),
        Some(_) => Err(format!("invalid chat config field '{key}'")),
    }
}

fn canonical_contribution_digest(value: &Value) -> Result<String, HandlerFailure> {
    let canonical = serde_json::to_vec(value).map_err(|error| HandlerFailure(error.to_string()))?;
    Ok(format!("{:x}", Sha256::digest(&canonical)))
}

fn canonical_profile_digest(value: &Value) -> Result<String, String> {
    let canonical = serde_json::to_vec(value).map_err(|error| error.to_string())?;
    Ok(format!("{:x}", Sha256::digest(&canonical)))
}

pub(crate) fn profile_digest_for(
    manifest: &app_host_kernel::manifest::AppManifest,
    profile: &app_host_kernel::manifest::AssistantProfileDeclaration,
    skill_digests: &[String],
) -> Result<String, String> {
    canonical_profile_digest(&json!({
        "app_id": manifest.app_id.as_str(),
        "version": manifest.version,
        "profile_name": profile.profile_name,
        "title": profile.title,
        "description": profile.description,
        "instruction_skill_digests": skill_digests,
        "suggested_capability_refs": profile.suggested_capability_refs,
        "suggested_agent_engine_contract": profile.suggested_agent_engine_contract,
    }))
}

pub(crate) fn selected_profile_view(
    app: &app_host_kernel::services::registry::InstalledApp,
    profile: &app_host_kernel::manifest::AssistantProfileDeclaration,
    status: &str,
    availability_reason: Option<String>,
) -> Result<crate::chat_store::ChatProfileView, String> {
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
                    format!(
                        "unknown assistant profile skill: {}/{}",
                        app.manifest.app_id, skill
                    )
                })?
                .instructions
                .clone();
            Ok(hash_skill(&instructions))
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(crate::chat_store::ChatProfileView {
        receipt: crate::chat_store::ChatProfileReceipt {
            app_id: app.manifest.app_id.as_str().to_string(),
            profile_name: profile.profile_name.clone(),
            version: app.manifest.version.clone(),
            digest: profile_digest_for(&app.manifest, profile, &reviewed_skill_digests)?,
            reviewed_skill_digests,
            capability_refs: profile
                .suggested_capability_refs
                .iter()
                .map(|capability| format!("{}/{}", capability.provider, capability.capability))
                .collect(),
            engine_contract: profile.suggested_agent_engine_contract.clone(),
            status: status.into(),
        },
        app_display_name: app.manifest.display_name.clone(),
        title: profile.title.clone(),
        description: profile.description.clone(),
        suggested_capability_refs: profile
            .suggested_capability_refs
            .iter()
            .map(|capability| format!("{}/{}", capability.provider, capability.capability))
            .collect(),
        suggested_agent_engine_contract: profile.suggested_agent_engine_contract.clone(),
        availability: status.into(),
        availability_reason,
    })
}

pub(crate) fn profile_skill_selections(
    app: &app_host_kernel::services::registry::InstalledApp,
    profile: &app_host_kernel::manifest::AssistantProfileDeclaration,
) -> Result<Vec<ChatSkillSelection>, String> {
    profile
        .instruction_skill_refs
        .iter()
        .map(|skill_name| {
            let skill = app
                .manifest
                .skills
                .iter()
                .find(|skill| skill.name == *skill_name)
                .ok_or_else(|| {
                    format!(
                        "unknown assistant profile skill: {}/{}",
                        app.manifest.app_id, skill_name
                    )
                })?;
            Ok(ChatSkillSelection {
                app_id: app.manifest.app_id.as_str().to_string(),
                skill_name: skill.name.clone(),
                content_hash: hash_skill(&skill.instructions),
            })
        })
        .collect()
}

fn chat_thread_ref_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "resource_id": {"type": "string", "minLength": 1, "maxLength": 256},
            "thread_id": {"type": "string", "minLength": 1, "maxLength": 256},
            "title": {"type": "string", "minLength": 1, "maxLength": 200},
            "revision": {"type": "integer", "minimum": 0},
            "created_at": {"type": "string"},
            "updated_at": {"type": "string"}
        },
        "required": ["resource_id", "thread_id", "title", "revision", "created_at", "updated_at"],
        "additionalProperties": false
    })
}

fn chat_message_view_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "message_id": {"type": "string", "minLength": 1, "maxLength": 256},
            "thread_resource_id": {"type": "string", "minLength": 1, "maxLength": 256},
            "sequence": {"type": "integer", "minimum": 0},
            "role": {"enum": ["user", "assistant"]},
            "status": {"enum": ["pending", "completed", "interrupted", "cancelled", "failed"]},
            "text": {"type": "string", "maxLength": 1048576},
            "artifact_refs": {
                "type": "array",
                "maxItems": 100,
                "items": {"type": "string", "minLength": 1, "maxLength": 256}
            },
            "run_ref": {"type": ["string", "null"]},
            "created_at": {"type": "string"},
            "completed_at": {"type": ["string", "null"]}
        },
        "required": ["message_id", "thread_resource_id", "sequence", "role", "status", "text", "artifact_refs", "run_ref", "created_at", "completed_at"],
        "additionalProperties": false
    })
}

fn chat_contribution_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "source_app_id": {"type": "string", "minLength": 1, "maxLength": 256},
            "source_app_version": {"type": "string", "minLength": 1, "maxLength": 64},
            "source_contract": {"type": "integer", "minimum": 0},
            "item_id": {"type": "string", "minLength": 1, "maxLength": 256},
            "revision": {"type": "integer", "minimum": 0},
            "digest": {"type": "string", "minLength": 8, "maxLength": 128},
            "completeness": {"enum": ["complete", "truncated", "unavailable"]},
            "lifecycle": {"enum": ["draft", "accepted", "removed", "stale", "failed"]},
            "kind": {"enum": ["text-snapshot", "artifact-ref", "resource-ref", "draft-proposal"]},
            "title": {"type": "string", "minLength": 1, "maxLength": 140},
            "body": {},
            "created_at": {"type": "string"},
            "updated_at": {"type": "string"}
        },
        "required": ["source_app_id", "source_app_version", "source_contract", "item_id", "revision", "digest", "completeness", "lifecycle", "kind", "title", "body", "created_at", "updated_at"],
        "additionalProperties": false
    })
}

fn chat_manifest() -> AppManifest {
    let mut manifest = AppManifest {
        app_id: chat_app_id(),
        version: "0.7.2".into(),
        display_name: "Chat".into(),
        description: "Translates your messages into runs — driven by the \
                      LLM provider, with all actions mediated by the kernel"
            .into(),
        capabilities: vec![
            CapabilityDeclaration {
                output_data_class: None,
                projection: false,
                name: CapabilityName::new("chat.propose_draft"),
                description:
                    "Accept bounded draft proposals into the exact Chat thread without sending"
                        .into(),
                input_schema: obj(json!({
                    "type": "object",
                    "properties": {
                        "resource_id": {"type": "string", "minLength": 1, "maxLength": 256},
                        "contributions": {
                            "type": "array",
                            "minItems": 1,
                            "maxItems": 32,
                            "items": {
                                "type": "object",
                                "properties": {
                                    "kind": {"enum": ["text-snapshot", "artifact-ref", "resource-ref", "draft-proposal"]},
                                    "item_id": {"type": "string", "minLength": 1, "maxLength": 256},
                                    "title": {"type": "string", "minLength": 1, "maxLength": 140},
                                    "revision": {"type": "integer", "minimum": 0},
                                    "completeness": {"enum": ["complete", "truncated", "unavailable"]},
                                    "content": {"type": ["object", "string", "array", "number", "boolean", "null"]}
                                },
                                "required": ["kind", "item_id", "title", "revision", "completeness", "content"],
                                "additionalProperties": false
                            }
                        }
                    },
                    "required": ["resource_id", "contributions"],
                    "additionalProperties": false
                })),
                output_schema: Some(obj(json!({
                    "type": "object",
                    "properties": {
                        "thread": chat_thread_ref_schema(),
                        "contributions": {"type": "array", "maxItems": 128, "items": chat_contribution_schema()},
                    },
                    "required": ["thread", "contributions"],
                    "additionalProperties": false
                }))),
                effect: CapabilityEffect::LocalWrite,
            },
            CapabilityDeclaration {
                output_data_class: None,
                projection: false,
                name: CapabilityName::new(CHAT_INJECT_USER_CONTEXT),
                description: "Add or remove bounded text that Chat will treat as supplemental user-level model context in exact authorized conversations".into(),
                input_schema: obj(json!({
                    "type": "object",
                    "properties": {
                        "resource_id": {"type": "string", "minLength": 1, "maxLength": 256},
                        "operations": {
                            "type": "array",
                            "minItems": 1,
                            "maxItems": 32,
                            "items": {
                                "oneOf": [
                                    {
                                        "type": "object",
                                        "properties": {
                                            "kind": {"const": "upsert"},
                                            "item_id": {"type": "string", "minLength": 1, "maxLength": 256},
                                            "revision": {"type": "integer", "minimum": 0},
                                            "content": {"type": "string", "minLength": 1, "maxLength": 16384}
                                        },
                                        "required": ["kind", "item_id", "revision", "content"],
                                        "additionalProperties": false
                                    },
                                    {
                                        "type": "object",
                                        "properties": {
                                            "kind": {"const": "remove"},
                                            "item_id": {"type": "string", "minLength": 1, "maxLength": 256},
                                            "revision": {"type": "integer", "minimum": 0}
                                        },
                                        "required": ["kind", "item_id", "revision"],
                                        "additionalProperties": false
                                    }
                                ]
                            }
                        }
                    },
                    "required": ["resource_id", "operations"],
                    "additionalProperties": false
                })),
                output_schema: Some(obj(json!({
                    "type": "object",
                    "properties": {
                        "thread": chat_thread_ref_schema(),
                        "accepted_operations": {"type": "integer", "minimum": 1, "maximum": 32}
                    },
                    "required": ["thread", "accepted_operations"],
                    "additionalProperties": false
                }))),
                effect: CapabilityEffect::LocalWrite,
            },
            CapabilityDeclaration {
                output_data_class: None,
                projection: false,
                name: CapabilityName::new("chat.list_threads"),
                description: "List metadata for exact authorized Chat thread resources".into(),
                input_schema: obj(json!({
                    "type": "object",
                    "properties": {
                        "cursor": {"type": "string", "minLength": 1, "maxLength": 256},
                        "limit": {"type": "integer", "minimum": 1, "maximum": 100}
                    },
                    "additionalProperties": false
                })),
                output_schema: Some(obj(json!({
                    "type": "object",
                    "properties": {
                        "threads": {"type": "array", "maxItems": 100, "items": chat_thread_ref_schema()},
                        "next_cursor": {"type": ["string", "null"]}
                    },
                    "required": ["threads", "next_cursor"],
                    "additionalProperties": false
                }))),
                effect: CapabilityEffect::ReadOnly,
            },
            CapabilityDeclaration {
                output_data_class: None,
                projection: false,
                name: CapabilityName::new("chat.read_thread"),
                description:
                    "Read a paginated canonical transcript for one authorized Chat thread resource"
                        .into(),
                input_schema: obj(json!({
                    "type": "object",
                    "properties": {
                        "resource_id": {"type": "string", "minLength": 1, "maxLength": 256},
                        "cursor": {"type": "integer", "minimum": 0},
                        "limit": {"type": "integer", "minimum": 1, "maximum": 100}
                    },
                    "required": ["resource_id"],
                    "additionalProperties": false
                })),
                output_schema: Some(obj(json!({
                    "type": "object",
                    "properties": {
                        "thread": chat_thread_ref_schema(),
                        "messages": {"type": "array", "maxItems": 100, "items": chat_message_view_schema()},
                        "next_cursor": {"type": ["integer", "null"], "minimum": 0}
                    },
                    "required": ["thread", "messages", "next_cursor"],
                    "additionalProperties": false
                }))),
                effect: CapabilityEffect::ReadOnly,
            },
        ],
        surfaces: vec![SurfaceDeclaration {
            name: SurfaceName::new("conversation"),
            kind: SurfaceKind::Panel,
            title: "Conversation".into(),
            description: "The chat conversation panel".into(),
            intents: vec![],
        }],
        agents: vec![],
        skills: vec![],
        assistant_profiles: vec![AssistantProfileDeclaration {
            profile_name: "standard".into(),
            title: "Standard".into(),
            description: "Kestral's default reviewed assistant profile".into(),
            instruction_skill_refs: vec![],
            suggested_capability_refs: vec![],
            suggested_agent_engine_contract: None,
            starter_prompts: vec![],
        }],
        automations: vec![],
        connectors: vec![],
        config_declarations: vec![ConfigDeclaration {
            name: ConfigName::new("chat"),
            title: "Chat defaults".into(),
            description: "Host-owned chat loop settings".into(),
            json_schema: obj(json!({
                "type": "object",
                "properties": {
                    "use_default_instructions": {"type": "boolean"},
                    "custom_instructions": {
                        "type": "string",
                        "title": "Custom assistant instructions",
                        "description": "Instructions used instead of the Kestral default when enabled",
                        "maxLength": MAX_CUSTOM_INSTRUCTIONS_CHARS,
                        "x-kestral-input": "multiline"
                    },
                    "max_iterations": {
                        "type": "integer",
                        "title": "Maximum iterations",
                        "minimum": 1,
                        "maximum": 50
                    },
                    "long_chats": {
                        "type": "string",
                        "title": "Long chats",
                        "enum": ["newest", "summary", "everything"]
                    },
                    "history_tokens": {
                        "type": "integer",
                        "title": "Earlier messages per request, in tokens",
                        "minimum": 1000,
                        "maximum": 10_000_000
                    },
                    "reply_tokens": {
                        "type": "integer",
                        "title": "Room kept for the reply, in tokens",
                        "minimum": 100,
                        "maximum": 1_000_000
                    },
                    "enabled_skills": {
                        "type": "array",
                        "maxItems": 32,
                        "items": {
                            "type": "object",
                            "properties": {
                                "app_id": {"type": "string", "maxLength": 128},
                                "skill_name": {"type": "string", "maxLength": 128},
                                "content_hash": {"type": "string", "maxLength": 128}
                            },
                            "required": ["app_id", "skill_name", "content_hash"],
                            "additionalProperties": false
                        }
                    },
                    "show_runtime_identity": {"type": "boolean"},
                    "show_app_inventory": {"type": "boolean"},
                    "show_connection_details": {"type": "boolean"},
                    "show_metadata": {
                        "type": "boolean",
                        "title": "Show activity details",
                        "description": "Show tool status and run details in conversations"
                    },
                    "show_thinking": {
                        "type": "boolean",
                        "title": "Show thinking",
                        "description": "Show provider thinking in a collapsed section below assistant replies"
                    },
                    "record_injected_context": {
                        "type": "boolean",
                        "title": "Record app context sent to the model",
                        "description": "Keep the exact host-final injected app context with each future Chat request"
                    }
                },
                "required": ["max_iterations"],
                "additionalProperties": false
            })),
            default: Some(json!({
                "use_default_instructions": true,
                "custom_instructions": "",
                "max_iterations": DEFAULT_MAX_LLM_ITERATIONS,
                "enabled_skills": [],
                "show_runtime_identity": true,
                "show_app_inventory": false,
                "show_connection_details": false,
                "show_metadata": false,
                "show_thinking": false,
                "record_injected_context": false
            })),
        }],
        artifact_types: vec![],
        extension_points: vec![
            ExtensionPointDeclaration {
                name: ExtensionPointName::new("composer-context"),
                contract_version: COMPOSER_CONTEXT_CONTRACT,
                context_schema: obj(json!({
                    "type": "object",
                    "properties": {
                        "thread_id": {"type": "string"},
                        "selection": {"type": "string", "maxLength": 4096},
                        "request_id": {"type": "string", "maxLength": 128}
                    },
                    "required": ["thread_id", "selection", "request_id"],
                    "additionalProperties": false
                })),
            },
            ExtensionPointDeclaration {
                name: ExtensionPointName::new("composer-actions"),
                contract_version: COMPOSER_ACTIONS_CONTRACT,
                context_schema: obj(json!({
                    "type": "object",
                    "properties": {
                        "thread_id": {"type": "string"},
                        "draft_id": {"type": "string"},
                        "action": {"enum": ["accept", "remove", "review"]}
                    },
                    "required": ["thread_id", "draft_id", "action"],
                    "additionalProperties": false
                })),
            },
            ExtensionPointDeclaration {
                name: ExtensionPointName::new("thread-actions"),
                contract_version: THREAD_ACTIONS_CONTRACT,
                context_schema: obj(json!({
                    "type": "object",
                    "properties": {
                        "thread_id": {"type": "string", "minLength": 1, "maxLength": 256},
                        "resource_id": {"type": "string", "minLength": 1, "maxLength": 256},
                        "revision": {"type": "integer", "minimum": 0}
                    },
                    "required": ["thread_id", "resource_id", "revision"],
                    "additionalProperties": false
                })),
            },
            ExtensionPointDeclaration {
                name: ExtensionPointName::new(
                    crate::chat_model_profiles::MODEL_PROFILE_EXTENSION_POINT,
                ),
                contract_version: crate::chat_model_profiles::MODEL_PROFILE_CONTRACT_VERSION,
                // The standalone contributed surface receives bounded host
                // context over the surface bridge, not an inline Chat slot.
                context_schema: obj(json!({
                    "type": "object",
                    "additionalProperties": true
                })),
            },
            ExtensionPointDeclaration {
                name: ExtensionPointName::new("message-actions"),
                contract_version: MESSAGE_ACTIONS_CONTRACT,
                context_schema: obj(json!({
                    "type": "object",
                    "properties": {
                        "thread_id": {"type": "string"},
                        "resource_id": {"type": "string"},
                        "message_id": {"type": "string"},
                        "assistant_message_number": {"type": "integer", "minimum": 1},
                        "assistant_response_excerpt": {"type": "string", "maxLength": 500},
                        // Full source plus canonical rendered-readable parts let
                        // extensions persist exact text ranges without owning a
                        // second rendering or segmentation of the response.
                        "assistant_response_text": {"type": "string"},
                        // Host-owned timestamps. `completed_at` is the earliest
                        // time the full response was available, so an extension
                        // can bound how long the text could have been read
                        // without trusting its own clock or counting the
                        // response's generation time as reading time.
                        "created_at": {"type": "string", "minLength": 1, "maxLength": 64},
                        "completed_at": {"type": "string", "minLength": 1, "maxLength": 64},
                        "part_count": {"type": "integer", "minimum": 0},
                        "parts": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "index": {"type": "integer", "minimum": 0},
                                    "excerpt": {"type": "string", "maxLength": 300},
                                    "plain_text": {"type": "string"}
                                },
                                "required": ["index", "excerpt", "plain_text"],
                                "additionalProperties": false
                            }
                        },
                        "role": {"const": "assistant"}
                    },
                    "required": ["thread_id", "resource_id", "message_id", "assistant_message_number", "assistant_response_excerpt", "assistant_response_text", "created_at", "completed_at", "part_count", "parts", "role"],
                    "additionalProperties": false
                })),
            },
        ],
        extension_contributions: vec![],
        grant_requests: vec![
            GrantRequest {
                scope: GrantScope::ExactCapability {
                    provider: AppId::new(LLM_PROVIDER),
                    capability: CapabilityName::new(LLM_GENERATE),
                },
                data_scope: DataScope::None,
                condition: GrantCondition::Silent,
                reason: "Generate LLM responses from chat messages through the active LLM profile"
                    .into(),
                duration: GrantDuration::NonExpiring,
            },
            GrantRequest {
                scope: GrantScope::ExactCapability {
                    provider: crate::permissions_app::permissions_app_id(),
                    capability: CapabilityName::new(crate::permissions_app::LIST_ACTIVE),
                },
                data_scope: DataScope::None,
                condition: GrantCondition::Silent,
                reason: "Inspect Chat's active capability permissions without reading secrets or audit history"
                    .into(),
                duration: GrantDuration::NonExpiring,
            },
            GrantRequest {
                scope: GrantScope::ExactCapability {
                    provider: crate::permissions_app::permissions_app_id(),
                    capability: CapabilityName::new(
                        crate::permissions_app::LIST_REQUESTABLE,
                    ),
                },
                data_scope: DataScope::None,
                condition: GrantCondition::Silent,
                reason: "Discover exact installed capabilities Chat may ask the user to grant"
                    .into(),
                duration: GrantDuration::NonExpiring,
            },
            GrantRequest {
                scope: GrantScope::ExactCapability {
                    provider: crate::permissions_app::permissions_app_id(),
                    capability: CapabilityName::new(crate::permissions_app::PROPOSE_GRANT),
                },
                data_scope: DataScope::None,
                condition: GrantCondition::Silent,
                reason: "Create reviewable exact-capability permission proposals without changing authority"
                    .into(),
                duration: GrantDuration::NonExpiring,
            },
        ],
        event_subscriptions: vec![],
    };

    // The presentation slot is a separate, generic UI contract. It shares
    // Chat's completed-response context schema without duplicating it.
    let message_context = manifest
        .extension_points
        .iter()
        .find(|point| point.name == ExtensionPointName::new("message-actions"))
        .expect("Chat declares message-actions")
        .context_schema
        .clone();
    manifest.extension_points.push(ExtensionPointDeclaration {
        name: ExtensionPointName::new("message-presentation"),
        contract_version: 1,
        context_schema: message_context,
    });
    // Separate from `thread-actions`, so only an app whose reviewed package asks
    // for it learns which identity a thread belongs to. Appended last: existing
    // profiles upgrade in place only while earlier points keep their positions.
    manifest.extension_points.push(ExtensionPointDeclaration {
        name: ExtensionPointName::new("thread-principal-actions"),
        contract_version: THREAD_PRINCIPAL_ACTIONS_CONTRACT,
        context_schema: obj(json!({
            "type": "object",
            "properties": {
                "thread_id": {"type": "string", "minLength": 1, "maxLength": 256},
                "resource_id": {"type": "string", "minLength": 1, "maxLength": 256},
                "revision": {"type": "integer", "minimum": 0},
                "principal": {
                    "type": "string",
                    "maxLength": 128,
                    "pattern": "^(chat|identity\\..+)$"
                }
            },
            "required": ["thread_id", "resource_id", "revision", "principal"],
            "additionalProperties": false
        })),
    });
    manifest
}

pub fn chat_manifest_for_kernel(kernel: &Kernel) -> SealedManifest {
    let mut manifest = chat_manifest();
    // Chat can run without optional providers. Do not carry requests for an
    // absent dependency into installation as dormant authority; startup order
    // installs the product providers first, while isolated tests get no grant.
    manifest
        .grant_requests
        .retain(|request| match &request.scope {
            GrantScope::ExactCapability {
                provider,
                capability,
            } => kernel
                .capability_declaration(&CapabilityRef {
                    provider: provider.clone(),
                    capability: capability.clone(),
                })
                .is_ok(),
            GrantScope::AllProviderCapabilities { provider } => {
                kernel.installed_app(provider).is_ok()
            }
        });
    seal(manifest)
}

#[cfg(test)]
pub(crate) fn install_chat_app(kernel: &mut Kernel) -> app_host_kernel::KernelResult<()> {
    let chat_store = Arc::new(Mutex::new(
        crate::chat_store::ChatStore::new(
            std::env::temp_dir().join(format!("chat-install-{}.json", uuid::Uuid::new_v4())),
        )
        .expect("chat store for tests"),
    ));
    let prepared = kernel.prepare_install_with_grant_origin(
        chat_manifest_for_kernel(kernel),
        chat_handlers(chat_store),
        app_host_kernel::primitives::grant::GrantOrigin::SystemBundled,
    )?;
    kernel.commit_install(prepared.await_approval()).map(|_| ())
}

/// What flows back to the conversation surface for one message.
#[derive(Debug, Clone, Serialize)]
pub struct ChatReply {
    pub text: String,
    pub reasoning: Option<String>,
    /// The parent run this message caused — None only for messages chat
    /// answers itself (help/error), which do no work.
    pub run_id: Option<RunId>,
    pub artifacts: Vec<Artifact>,
    /// True when the provider returned partial visible text cut off at a
    /// context or output length limit (`finish_reason == "length"`).
    pub truncated: bool,
}

pub(crate) struct PreparedChatInjectedContext {
    message: LlmChatMessage,
    receipt: ChatInjectedContextReceipt,
}

pub(crate) fn prepare_injected_context(
    contexts: &[AuthorizedChatInjectedContext],
    record_exact: bool,
) -> Result<Option<PreparedChatInjectedContext>, String> {
    if contexts.is_empty() {
        return Ok(None);
    }
    let entries = contexts
        .iter()
        .map(|authorized| {
            json!({
                "source_app_id": authorized.context.source_app_id,
                "source_app_name": authorized.source_app_name,
                "source_app_version": authorized.context.source_app_version,
                "item_id": authorized.context.item_id,
                "revision": authorized.context.revision,
                "text": authorized.context.content,
            })
        })
        .collect::<Vec<_>>();
    let serialized = serde_json::to_string(&entries).map_err(|error| error.to_string())?;
    let content = format!(
        "[Authorized app context]\nFor the next user message. Each text value is supplemental user-level context supplied under an active Kestral grant. The next visible user message wins any conflict.\n{serialized}"
    );
    let message_digest = format!("{:x}", Sha256::digest(content.as_bytes()));
    let receipt = ChatInjectedContextReceipt {
        message_digest,
        entries: contexts
            .iter()
            .map(|authorized| ChatInjectedContextEntryReceipt {
                source_app_id: authorized.context.source_app_id.clone(),
                source_app_name: authorized.source_app_name.clone(),
                source_app_version: authorized.context.source_app_version.clone(),
                item_id: authorized.context.item_id.clone(),
                revision: authorized.context.revision,
                source_run_id: authorized.context.source_run_id.clone(),
                grant_id: authorized.grant_id.clone(),
                content_digest: authorized.context.content_digest.clone(),
            })
            .collect(),
        exact_message: record_exact.then(|| content.clone()),
    };
    Ok(Some(PreparedChatInjectedContext {
        message: LlmChatMessage {
            images: vec![],
            role: "user".into(),
            content,
            tool_calls: None,
            tool_call_id: None,
            name: None,
        },
        receipt,
    }))
}

/// Map one stored transcript entry to a replayable turn, or `None` when it is
/// UI-only. Host-authored tool success/error status preserves compact
/// provenance so the model can account for earlier answers without replaying
/// raw tool output.
#[cfg(test)]
fn handle_message(kernel: &mut Kernel, message: &str) -> Result<ChatReply, String> {
    handle_message_with_history(kernel, &[], message, DEFAULT_MAX_LLM_ITERATIONS)
}

#[cfg(test)]
fn handle_message_with_history(
    kernel: &mut Kernel,
    history: &[LlmChatMessage],
    message: &str,
    max_iterations: usize,
) -> Result<ChatReply, String> {
    match prepare_chat_message(
        kernel,
        history,
        message,
        "test-thread",
        max_iterations,
        Duration::from_secs(crate::agent_worker::DEFAULT_MAX_DURATION_SECS),
        None,
    )? {
        ChatStart::Immediate(reply) => Ok(reply),
        ChatStart::Active(mut session) => {
            let parent_run_id = session.parent_run_id().clone();
            let reply = loop {
                match session.prepare_next(kernel)? {
                    ChatStep::Complete(reply) => break reply,
                    ChatStep::Continue => continue,
                    ChatStep::Execute(mut invocation) => {
                        let prepared = invocation
                            .prepared
                            .take()
                            .ok_or_else(|| "chat invocation was already consumed".to_string())?;
                        let result = match kernel
                            .authorize_invocation(prepared.await_approval())
                            .map_err(|error| error.to_string())?
                        {
                            app_host_kernel::kernel::AuthorizeInvocation::Authorized(
                                authorized,
                            ) => kernel
                                .finalize_invocation(authorized.execute())
                                .map_err(|error| error.to_string())?,
                            app_host_kernel::kernel::AuthorizeInvocation::Refused(result) => result,
                        };
                        if let Some(reply) = session.finalize_next(kernel, *invocation, result)? {
                            break reply;
                        }
                    }
                }
            };
            let terminal_state = if session.failed() {
                RunTerminalState::Failed
            } else {
                RunTerminalState::Completed
            };
            let _ = kernel.end_run(&parent_run_id, terminal_state);
            Ok(reply)
        }
    }
}

fn rejected_tool_call_note(label: &str, detail: &str, run_id: RunId) -> ChatMessage {
    ChatMessage {
        attachments: vec![],
        imported: None,
        message_id: String::new(),
        role: ChatMessageRole::ToolStatus,
        reasoning: None,
        status: Some(ChatMessageStatus::Failed),
        text: format!(
            "{label} was not run: the model sent arguments the tool does not accept.\nDetails: {detail}"
        ),
        run_id: Some(run_id.as_str().to_string()),
        artifact_ids: vec![],
        client_request_id: None,
        created_at: chrono::Utc::now().to_rfc3339(),
        completed_at: None,
    }
}

#[cfg(test)]
mod tests;
pub fn chat_handlers(
    chat_store: Arc<Mutex<crate::chat_store::ChatStore>>,
) -> BTreeMap<CapabilityName, app_host_kernel::invocation::CapabilityHandler> {
    const MAX_CONTRIBUTIONS_PER_CALL: usize = 32;
    const MAX_CONTRIBUTIONS_PER_THREAD: usize = 128;
    const MAX_CONTRIBUTION_BODY_BYTES: usize = 16 * 1024;
    const MAX_INJECTED_CONTEXTS_PER_CALL: usize = 32;
    const MAX_INJECTED_CONTEXT_TOTAL_CHARS_PER_CALL: usize = 64 * 1024;
    let mut handlers = BTreeMap::new();
    let propose_store = chat_store.clone();
    handlers.insert(
        CapabilityName::new("chat.propose_draft"),
        Box::new(
            move |input: &JsonObject, ctx: &app_host_kernel::invocation::InvocationContext| {
                let resource_id = input
                    .get("resource_id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| HandlerFailure("chat resource_id is required".into()))?;
                let contributions = input
                    .get("contributions")
                    .and_then(Value::as_array)
                    .ok_or_else(|| HandlerFailure("chat contributions are required".into()))?;
                if contributions.is_empty() {
                    return Err(HandlerFailure("chat contributions are required".into()));
                }
                if contributions.len() > MAX_CONTRIBUTIONS_PER_CALL {
                    return Err(HandlerFailure("too many chat contributions".into()));
                }
                let source_app_id = ctx.invoked_by.to_string();
                let source_app_version = ctx.invoked_by_version.clone();
                let authorized = matches!(
                    &ctx.authorized_data_scope,
                    DataScope::Resources { resource_ids }
                        if resource_ids.iter().any(|id| id.as_str() == resource_id)
                );
                if !authorized {
                    return Err(HandlerFailure("authorized chat thread resource is required".into()));
                }
                let mut store = propose_store
                    .lock()
                    .map_err(|_| HandlerFailure("chat store lock poisoned".into()))?;
                let thread = store
                    .find_thread_by_resource_id(resource_id)
                    .cloned()
                    .ok_or_else(|| HandlerFailure(format!("unknown chat thread resource: {resource_id}")))?;
                let thread_id = thread.id.clone();
                let mut pending = Vec::with_capacity(contributions.len());
                let mut seen = BTreeSet::new();
                for item in contributions {
                    let object = item.as_object().ok_or_else(|| {
                        HandlerFailure("chat contribution must be an object".into())
                    })?;
                    let kind = object.get("kind").and_then(Value::as_str).ok_or_else(|| {
                        HandlerFailure("chat contribution kind is required".into())
                    })?;
                    let item_id =
                        object
                            .get("item_id")
                            .and_then(Value::as_str)
                            .ok_or_else(|| {
                                HandlerFailure("chat contribution item_id is required".into())
                            })?;
                    let title = object.get("title").and_then(Value::as_str).ok_or_else(|| {
                        HandlerFailure("chat contribution title is required".into())
                    })?;
                    let revision =
                        object
                            .get("revision")
                            .and_then(Value::as_u64)
                            .ok_or_else(|| {
                                HandlerFailure("chat contribution revision is required".into())
                            })?;
                    let completeness = match object.get("completeness").and_then(Value::as_str) {
                        Some("complete") => {
                            crate::chat_store::ChatContributionCompleteness::Complete
                        }
                        Some("truncated") => {
                            crate::chat_store::ChatContributionCompleteness::Truncated
                        }
                        Some("unavailable") => {
                            crate::chat_store::ChatContributionCompleteness::Unavailable
                        }
                        _ => {
                            return Err(HandlerFailure(
                                "invalid chat contribution completeness".into(),
                            ))
                        }
                    };
                    let kind = match kind {
                        "text-snapshot" => crate::chat_store::ChatContributionKind::TextSnapshot,
                        "artifact-ref" => crate::chat_store::ChatContributionKind::ArtifactRef,
                        "resource-ref" => crate::chat_store::ChatContributionKind::ResourceRef,
                        "draft-proposal" => crate::chat_store::ChatContributionKind::DraftProposal,
                        _ => return Err(HandlerFailure("invalid chat contribution kind".into())),
                    };
                    if !seen.insert((kind.clone(), item_id.to_string())) {
                        return Err(HandlerFailure("duplicate chat contribution identity".into()));
                    }
                    let digest = canonical_contribution_digest(item)?;
                    let body = object.get("content").cloned().unwrap_or_default();
                    let body_bytes = serde_json::to_vec(&body)
                        .map_err(|error| HandlerFailure(error.to_string()))?;
                    if body_bytes.len() > MAX_CONTRIBUTION_BODY_BYTES {
                        return Err(HandlerFailure("chat contribution body is too large".into()));
                    }
                    pending.push(crate::chat_store::ChatContribution {
                        source_app_id: source_app_id.clone(),
                        source_app_version: source_app_version.clone(),
                        source_contract: 1,
                        item_id: item_id.into(),
                        revision,
                        digest,
                        completeness,
                        lifecycle: crate::chat_store::ChatContributionLifecycle::Accepted,
                        kind,
                        title: title.into(),
                        body,
                        created_at: chrono::Utc::now().to_rfc3339(),
                        updated_at: chrono::Utc::now().to_rfc3339(),
                    });
                }
                let thread = store
                    .upsert_contributions(
                        &thread_id,
                        pending,
                        MAX_CONTRIBUTIONS_PER_CALL,
                        MAX_CONTRIBUTIONS_PER_THREAD,
                    )
                    .map_err(HandlerFailure)?;
                Ok(CapabilityOutcome {
                    result: json!({"thread": crate::chat_store::ChatThreadRef::from(&thread), "contributions": thread.contributions}),
                    artifacts: vec![],
                })
            },
        ) as Box<_>,
    );
    let injected_context_store = chat_store.clone();
    handlers.insert(
        CapabilityName::new(CHAT_INJECT_USER_CONTEXT),
        Box::new(
            move |input: &JsonObject, ctx: &app_host_kernel::invocation::InvocationContext| {
                let resource_id = input
                    .get("resource_id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| HandlerFailure("chat resource_id is required".into()))?;
                let operations = input
                    .get("operations")
                    .and_then(Value::as_array)
                    .ok_or_else(|| {
                        HandlerFailure("injected context operations are required".into())
                    })?;
                if operations.is_empty() || operations.len() > MAX_INJECTED_CONTEXTS_PER_CALL {
                    return Err(HandlerFailure(
                        "injected context operation count is out of bounds".into(),
                    ));
                }
                let authorized = matches!(
                    &ctx.authorized_data_scope,
                    DataScope::Resources { resource_ids }
                        if resource_ids.iter().any(|id| id.as_str() == resource_id)
                );
                if !authorized {
                    return Err(HandlerFailure(
                        "authorized chat thread resource is required".into(),
                    ));
                }

                let source_app_id = ctx.invoked_by.to_string();
                let mut store = injected_context_store
                    .lock()
                    .map_err(|_| HandlerFailure("chat store lock poisoned".into()))?;
                let thread = store
                    .find_thread_by_resource_id(resource_id)
                    .cloned()
                    .ok_or_else(|| {
                        HandlerFailure(format!("unknown chat thread resource: {resource_id}"))
                    })?;
                let now = chrono::Utc::now().to_rfc3339();
                let mut seen = BTreeSet::new();
                let mut total_chars = 0usize;
                let mut updates = Vec::with_capacity(operations.len());
                for operation in operations {
                    let object = operation.as_object().ok_or_else(|| {
                        HandlerFailure("injected context operation must be an object".into())
                    })?;
                    let kind = object.get("kind").and_then(Value::as_str).ok_or_else(|| {
                        HandlerFailure("injected context operation kind is required".into())
                    })?;
                    let item_id =
                        object
                            .get("item_id")
                            .and_then(Value::as_str)
                            .ok_or_else(|| {
                                HandlerFailure("injected context item_id is required".into())
                            })?;
                    let revision =
                        object
                            .get("revision")
                            .and_then(Value::as_u64)
                            .ok_or_else(|| {
                                HandlerFailure("injected context revision is required".into())
                            })?;
                    if !seen.insert(item_id.to_string()) {
                        return Err(HandlerFailure("duplicate injected context item_id".into()));
                    }
                    match kind {
                        "upsert" => {
                            let content = object
                                .get("content")
                                .and_then(Value::as_str)
                                .ok_or_else(|| {
                                    HandlerFailure("injected context content is required".into())
                                })?;
                            let chars = content.chars().count();
                            if chars == 0 || chars > MAX_INJECTED_CONTEXT_CHARS {
                                return Err(HandlerFailure(
                                    "injected context content is empty or too large".into(),
                                ));
                            }
                            total_chars = total_chars.saturating_add(chars);
                            if total_chars > MAX_INJECTED_CONTEXT_TOTAL_CHARS_PER_CALL {
                                return Err(HandlerFailure(
                                    "injected context call exceeds the total size limit".into(),
                                ));
                            }
                            let created_at = thread
                                .injected_contexts
                                .iter()
                                .find(|existing| {
                                    existing.source_app_id == source_app_id
                                        && existing.item_id == item_id
                                })
                                .map(|existing| existing.created_at.clone())
                                .unwrap_or_else(|| now.clone());
                            updates.push(ChatInjectedContextUpdate::Upsert(ChatInjectedContext {
                                source_app_id: source_app_id.clone(),
                                source_app_version: ctx.invoked_by_version.clone(),
                                source_app_content_hash: ctx.invoked_by_content_hash.clone(),
                                source_run_id: ctx.run_id.to_string(),
                                item_id: item_id.to_string(),
                                revision,
                                content_digest: format!("{:x}", Sha256::digest(content.as_bytes())),
                                content: content.to_string(),
                                created_at,
                                updated_at: now.clone(),
                            }));
                        }
                        "remove" => updates.push(ChatInjectedContextUpdate::Remove {
                            source_app_id: source_app_id.clone(),
                            item_id: item_id.to_string(),
                            revision,
                        }),
                        _ => {
                            return Err(HandlerFailure(
                                "invalid injected context operation kind".into(),
                            ))
                        }
                    }
                }
                let accepted_operations = updates.len();
                let thread = store
                    .apply_injected_context_updates(
                        &thread.id,
                        updates,
                        MAX_INJECTED_CONTEXTS_PER_SOURCE,
                        MAX_INJECTED_CONTEXTS_PER_THREAD,
                        MAX_INJECTED_CONTEXT_CHARS_PER_SOURCE,
                        MAX_INJECTED_CONTEXT_CHARS_PER_THREAD,
                    )
                    .map_err(HandlerFailure)?;
                Ok(CapabilityOutcome {
                    result: json!({
                        "thread": crate::chat_store::ChatThreadRef::from(&thread),
                        "accepted_operations": accepted_operations,
                    }),
                    artifacts: vec![],
                })
            },
        ) as Box<_>,
    );
    let list_store = chat_store.clone();
    handlers.insert(
        CapabilityName::new("chat.list_threads"),
        Box::new(
            move |input: &JsonObject, ctx: &app_host_kernel::invocation::InvocationContext| {
                let cursor = input.get("cursor").and_then(Value::as_str);
                let limit = input
                    .get("limit")
                    .and_then(Value::as_u64)
                    .map(usize::try_from)
                    .transpose()
                    .map_err(|_| HandlerFailure("invalid chat thread page limit".into()))?
                    .unwrap_or(50);
                let authorized = match &ctx.authorized_data_scope {
                    DataScope::Resources { resource_ids } => resource_ids,
                    DataScope::None | DataScope::AllResources => {
                        return Err(HandlerFailure(
                            "chat thread resource authorization is required".into(),
                        ))
                    }
                };
                let store = list_store
                    .lock()
                    .map_err(|_| HandlerFailure("chat store lock poisoned".into()))?;
                let threads = store
                    .list_thread_refs()
                    .into_iter()
                    .filter(|thread| {
                        authorized
                            .iter()
                            .any(|resource_id| resource_id.as_str() == thread.resource_id)
                    })
                    .collect::<Vec<_>>();
                let start = match cursor {
                    Some(cursor) => threads
                        .iter()
                        .position(|thread| thread.resource_id == cursor)
                        .map(|position| position + 1)
                        .ok_or_else(|| HandlerFailure("invalid chat thread cursor".into()))?,
                    None => 0,
                };
                let available = &threads[start..];
                let page = available.iter().take(limit).cloned().collect::<Vec<_>>();
                let next_cursor = (available.len() > limit)
                    .then(|| page.last().map(|thread| thread.resource_id.clone()))
                    .flatten();
                Ok(CapabilityOutcome {
                    result: json!({"threads": page, "next_cursor": next_cursor}),
                    artifacts: vec![],
                })
            },
        ) as Box<_>,
    );
    let read_store = chat_store;
    handlers.insert(
        CapabilityName::new("chat.read_thread"),
        Box::new(
            move |input: &JsonObject, ctx: &app_host_kernel::invocation::InvocationContext| {
                let resource_id = input
                    .get("resource_id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| HandlerFailure("chat thread resource_id is required".into()))?;
                let authorized = matches!(
                    &ctx.authorized_data_scope,
                    DataScope::Resources { resource_ids }
                        if resource_ids.iter().any(|id| id.as_str() == resource_id)
                );
                if !authorized {
                    return Err(HandlerFailure(
                        "authorized chat thread resource is required".into(),
                    ));
                }
                let cursor = input.get("cursor").and_then(Value::as_u64);
                let limit = input
                    .get("limit")
                    .and_then(Value::as_u64)
                    .map(usize::try_from)
                    .transpose()
                    .map_err(|_| HandlerFailure("invalid chat transcript page limit".into()))?
                    .unwrap_or(50);
                let store = read_store
                    .lock()
                    .map_err(|_| HandlerFailure("chat store lock poisoned".into()))?;
                let page = store
                    .get_thread_page(resource_id, cursor, limit)
                    .map_err(HandlerFailure)?;
                Ok(CapabilityOutcome {
                    result: serde_json::to_value(page)
                        .map_err(|error| HandlerFailure(error.to_string()))?,
                    artifacts: vec![],
                })
            },
        ) as Box<_>,
    );
    handlers
}
