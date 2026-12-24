//! Optional host-defined capabilities of an agent-worker package (protocol 2).
//!
//! An engine that owns its own login declares these by exact name so the owner
//! can see its account and billing state in trusted settings, and so its native
//! actions pass through the ordinary grant and trusted-chrome path. The host
//! defines every contract here and knows nothing about the vendor behind it.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use app_host_kernel::ids::CapabilityName;
use app_host_kernel::invocation::{CapabilityHandler, CapabilityOutcome, HandlerFailure};
use app_host_kernel::primitives::capability::CapabilityEffect;
use app_host_kernel::primitives::surface::SurfaceKind;
use app_host_kernel::services::chrome::MAX_CAPABILITY_APPROVAL_INPUT_BYTES;
use app_host_kernel::JsonObject;
use serde_json::{json, Value};

use crate::agent_worker::AgentEngine;
use crate::package::PackageManifestBody;

pub(crate) const APPROVE_ACTION: &str = "agent.approve-action";
pub(crate) const ACCOUNT_STATUS: &str = "agent.account-status";
pub(crate) const CONNECT: &str = "agent.connect";
pub(crate) const DISCONNECT: &str = "agent.disconnect";

const STATUS_TIMEOUT: Duration = Duration::from_secs(50);
/// A browser sign-in outlasts the default action deadline.
pub(crate) const CONNECT_TIMEOUT: Duration = Duration::from_secs(600);

fn object(value: Value) -> JsonObject {
    value.as_object().expect("static object schema").clone()
}

fn empty_input_schema() -> JsonObject {
    object(json!({"type": "object", "properties": {}, "additionalProperties": false}))
}

pub(crate) fn status_output_schema() -> JsonObject {
    object(json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["state", "billing_source"],
        "properties": {
            "state": {"enum": ["signed-in", "signed-out", "unknown"]},
            "billing_source": {"enum": ["subscription-quota", "paid-usage", "unknown"]},
            "billing_detail": {"type": "string", "maxLength": 500},
            "model": {"type": "string", "maxLength": 200},
            "quota": {"type": "string", "maxLength": 2000},
            "notes": {"type": "array", "maxItems": 8, "items": {"type": "string", "maxLength": 500}}
        }
    }))
}

fn approve_input_schema() -> JsonObject {
    object(json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["title", "kind"],
        "properties": {
            "title": {"type": "string", "minLength": 1, "maxLength": 300},
            "kind": {"type": "string", "minLength": 1, "maxLength": 40},
            "command": {"type": "string"},
            "paths": {"type": "array", "items": {"type": "string"}},
            "details": {"type": "object"}
        }
    }))
}

fn approve_output_schema() -> JsonObject {
    object(json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["approved"],
        "properties": {"approved": {"const": true}}
    }))
}

/// Contract of a reserved capability, or `None` for any other name.
fn contract(name: &str) -> Option<(CapabilityEffect, JsonObject, JsonObject)> {
    Some(match name {
        // An approved native action can do anything the engine process can.
        APPROVE_ACTION => (
            CapabilityEffect::Destructive,
            approve_input_schema(),
            approve_output_schema(),
        ),
        ACCOUNT_STATUS => (
            CapabilityEffect::ReadOnly,
            empty_input_schema(),
            status_output_schema(),
        ),
        CONNECT | DISCONNECT => (
            CapabilityEffect::ExternalWrite,
            empty_input_schema(),
            status_output_schema(),
        ),
        _ => return None,
    })
}

/// Reserved capabilities serve the engine and its owner. They are never tools a
/// model may choose.
pub(crate) fn is_reserved(capability: &str) -> bool {
    contract(capability).is_some()
}

/// How long a surface action may run, including its approval prompt.
pub(crate) fn surface_action_timeout(capability: &CapabilityName) -> Duration {
    if capability.as_str() == CONNECT {
        CONNECT_TIMEOUT
    } else {
        app_host_kernel::kernel::DEFAULT_INVOCATION_TIMEOUT
    }
}

/// Why a package may not use this agent-worker protocol, or `None`.
pub(crate) fn manifest_error(
    app_id: &str,
    manifest: &PackageManifestBody,
    protocol_version: u32,
) -> Option<String> {
    if !matches!(protocol_version, 1 | 2) {
        return Some(format!(
            "unsupported 'agent-worker' protocol_version {protocol_version}; this host supports 1 and 2"
        ));
    }
    let declared = |name: &str| {
        manifest
            .capabilities
            .iter()
            .any(|capability| capability.name.as_str() == name)
    };
    if !declared("agent.run") || (protocol_version == 1 && manifest.capabilities.len() != 1) {
        return Some(
            "an 'agent-worker' backend must declare exactly the 'agent.run' capability; protocol 2 may add the reserved agent capabilities"
                .into(),
        );
    }
    for capability in &manifest.capabilities {
        let name = capability.name.as_str();
        if name == "agent.run" {
            continue;
        }
        let Some((effect, input, output)) = contract(name) else {
            return Some(format!(
                "an 'agent-worker' backend may not declare capability '{name}'"
            ));
        };
        if capability.effect != effect
            || capability.input_schema != input
            || capability.output_schema.as_ref() != Some(&output)
        {
            return Some(format!(
                "capability '{name}' must use the host-defined effect and schemas"
            ));
        }
    }
    let account: Vec<&str> = [ACCOUNT_STATUS, CONNECT, DISCONNECT]
        .into_iter()
        .filter(|name| declared(name))
        .collect();
    if account.is_empty() {
        return None;
    }
    if !account.contains(&ACCOUNT_STATUS) {
        return Some(format!(
            "'{CONNECT}' and '{DISCONNECT}' require '{ACCOUNT_STATUS}'"
        ));
    }
    let shown = manifest.surfaces.iter().any(|surface| {
        surface.kind == SurfaceKind::Panel
            && account.iter().all(|name| {
                surface.intents.iter().any(|intent| {
                    intent.provider.as_str() == app_id && intent.capability.as_str() == *name
                })
            })
    });
    (!shown).then(|| {
        "agent account capabilities require one panel surface that declares them all as intents"
            .into()
    })
}

/// A native action must fit the trusted prompt whole. Kestral never asks the
/// owner to approve a command it could not show completely.
pub(crate) fn action_fits_prompt(action: &JsonObject) -> bool {
    serde_json::to_string_pretty(action)
        .is_ok_and(|rendered| rendered.len() <= MAX_CAPABILITY_APPROVAL_INPUT_BYTES)
}

/// Handlers for the reserved capabilities among `declared`.
pub(crate) fn handlers<'a>(
    declared: impl IntoIterator<Item = &'a CapabilityName>,
    engine: &Arc<dyn AgentEngine>,
) -> BTreeMap<CapabilityName, CapabilityHandler> {
    declared
        .into_iter()
        .filter(|name| is_reserved(name.as_str()))
        .map(|name| {
            let handler: CapabilityHandler = if name.as_str() == APPROVE_ACTION {
                // The approval Run is the permission. It has no effect itself:
                // the engine acts only once the host relays this result.
                Box::new(|_, context| {
                    if context.cancellation.is_cancelled() {
                        return Err(HandlerFailure("agent request cancelled".into()));
                    }
                    Ok(outcome(json!({"approved": true})))
                })
            } else {
                let engine = engine.clone();
                let capability = name.clone();
                let timeout = if name.as_str() == CONNECT {
                    CONNECT_TIMEOUT
                } else {
                    STATUS_TIMEOUT
                };
                Box::new(move |_, context| {
                    engine
                        .invoke_account(capability.as_str(), timeout, &context.cancellation)
                        .map(|result| outcome(Value::Object(result)))
                        .map_err(HandlerFailure)
                })
            };
            (name.clone(), handler)
        })
        .collect()
}

fn outcome(result: Value) -> CapabilityOutcome {
    CapabilityOutcome {
        result,
        artifacts: vec![],
    }
}

#[cfg(test)]
mod tests;
