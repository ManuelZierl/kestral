//! Host support for virtual identity apps.
//!
//! An identity is a capability provider, not a database exposed to callers.
//! `identity.ask` accepts a typed question and an explicit field allow-list.
//! The handler can return only fields present in the identity's curated
//! summary; it has no raw profile or source-content representation.

use std::collections::BTreeMap;
use std::sync::Arc;

use app_host_kernel::ids::{AppId, CapabilityName, ResourceId, SurfaceName};
use app_host_kernel::invocation::{
    CapabilityHandler, CapabilityOutcome, HandlerFailure, InvocationContext,
};
use app_host_kernel::manifest::{AppManifest, GrantRequest};
use app_host_kernel::primitives::capability::{
    CapabilityDeclaration, CapabilityEffect, CapabilityRef,
};
use app_host_kernel::primitives::grant::{DataScope, GrantCondition, GrantDuration, GrantScope};
use app_host_kernel::primitives::surface::{SurfaceDeclaration, SurfaceKind};
use app_host_kernel::JsonObject;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const IDENTITY_ASK: &str = "identity.ask";
const MAX_QUESTION_CHARS: usize = 2_000;

pub fn identity_app_id(identity_id: &str) -> AppId {
    AppId::new(format!("identity.{identity_id}"))
}

/// Fields which may be exposed by an identity. This closed enum is deliberate:
/// callers cannot request an arbitrary private field by spelling its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum IdentityField {
    DisplayName,
    Pronouns,
    Locale,
    Timezone,
    Availability,
}

/// Curated, owner-approved identity data. There is intentionally no raw
/// profile, source document, or arbitrary metadata field here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CuratedIdentitySummary {
    pub display_name: Option<String>,
    pub pronouns: Option<String>,
    pub locale: Option<String>,
    pub timezone: Option<String>,
    pub availability: Option<String>,
}

impl CuratedIdentitySummary {
    fn value(&self, field: IdentityField) -> Option<&str> {
        match field {
            IdentityField::DisplayName => self.display_name.as_deref(),
            IdentityField::Pronouns => self.pronouns.as_deref(),
            IdentityField::Locale => self.locale.as_deref(),
            IdentityField::Timezone => self.timezone.as_deref(),
            IdentityField::Availability => self.availability.as_deref(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct AskRequest {
    question: String,
    fields: Vec<IdentityField>,
}

fn ask_input_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "question": {"type": "string", "minLength": 1, "maxLength": MAX_QUESTION_CHARS},
            "fields": {
                "type": "array", "minItems": 1, "maxItems": 5, "uniqueItems": true,
                "items": {"enum": ["display-name", "pronouns", "locale", "timezone", "availability"]}
            }
        },
        "required": ["question", "fields"]
    })
}

fn ask_output_schema() -> Value {
    json!({
        "type": "object", "additionalProperties": false,
        "properties": {"summary": {
            "type": "object", "additionalProperties": false,
            "properties": {
                "display_name": {"type": "string"}, "pronouns": {"type": "string"},
                "locale": {"type": "string"}, "timezone": {"type": "string"},
                "availability": {"type": "string"}
            }
        }},
        "required": ["summary"]
    })
}

pub fn identity_manifest(identity_id: &str, display_name: &str) -> AppManifest {
    let app_id = identity_app_id(identity_id);
    AppManifest {
        app_id: app_id.clone(),
        version: "0.1.0".into(),
        display_name: display_name.into(),
        description: "Owner-controlled identity with curated, approval-gated summaries".into(),
        capabilities: vec![CapabilityDeclaration {
            name: CapabilityName::new(IDENTITY_ASK),
            description:
                "Answer with explicitly approved fields from this identity's curated summary."
                    .into(),
            input_schema: ask_input_schema(),
            effect: CapabilityEffect::ReadOnly,
            output_schema: Some(ask_output_schema()),
        }],
        surfaces: vec![SurfaceDeclaration {
            name: SurfaceName::new("identity.ask"),
            kind: SurfaceKind::Form,
            title: "Ask identity".into(),
            description: "Request an approved identity summary".into(),
            intents: vec![CapabilityRef {
                provider: app_id,
                capability: CapabilityName::new(IDENTITY_ASK),
            }],
        }],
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
    }
}

/// The caller's grant is exact to this virtual identity and approval-gated on
/// every use. The identity app itself never self-issues this grant.
pub fn identity_ask_grant_request(identity_id: &str, holder: &AppId) -> GrantRequest {
    GrantRequest {
        scope: GrantScope::ExactCapability {
            provider: identity_app_id(identity_id),
            capability: CapabilityName::new(IDENTITY_ASK),
        },
        data_scope: DataScope::resources(vec![ResourceId::new(
            identity_app_id(identity_id).to_string(),
        )])
        .expect("identity resource id is non-empty"),
        condition: GrantCondition::RequiresApproval,
        reason: format!("{holder} may ask this identity for explicitly approved summary fields"),
        duration: GrantDuration::NonExpiring,
    }
}

pub fn identity_ask_handlers(
    summary: Arc<CuratedIdentitySummary>,
) -> BTreeMap<CapabilityName, CapabilityHandler> {
    let handler = move |input: &JsonObject, _context: &InvocationContext| {
        let request: AskRequest = serde_json::from_value(Value::Object(input.clone()))
            .map_err(|error| HandlerFailure(format!("invalid identity.ask request: {error}")))?;
        if request.question.trim().is_empty()
            || request.question.chars().count() > MAX_QUESTION_CHARS
        {
            return Err(HandlerFailure(
                "question must be non-empty and bounded".into(),
            ));
        }
        let result = curated_summary(&summary, &request.fields);
        Ok(CapabilityOutcome {
            result: json!({"summary": result}),
            artifacts: vec![],
        })
    };
    BTreeMap::from([(
        CapabilityName::new(IDENTITY_ASK),
        Box::new(handler) as CapabilityHandler,
    )])
}

fn curated_summary(
    summary: &CuratedIdentitySummary,
    fields: &[IdentityField],
) -> serde_json::Map<String, Value> {
    fields
        .iter()
        .filter_map(|field| {
            summary
                .value(*field)
                .map(|value| (field_key(*field).into(), Value::String(value.into())))
        })
        .collect()
}

fn field_key(field: IdentityField) -> &'static str {
    match field {
        IdentityField::DisplayName => "display_name",
        IdentityField::Pronouns => "pronouns",
        IdentityField::Locale => "locale",
        IdentityField::Timezone => "timezone",
        IdentityField::Availability => "availability",
    }
}

#[cfg(test)]
mod tests;
