//! Opt-in package protocol. No memory contents or indexes live in the host.
use app_host_kernel::{
    ids::{ArtifactId, ResourceId},
    invocation::{HandlerFailure, InvocationContext},
    primitives::grant::DataScope,
    JsonObject,
};
use serde_json::{json, Value};

const MARKER: &str = "x-kestral-memory-v1";
/// Names the app's own boolean setting that turns automatic recall on.
const RECALL_SETTING: &str = "x-kestral-recall-setting";
/// Chat calls this before it answers. It is never offered to a model.
pub const RECALL: &str = "memory.recall";
/// Together these let the owner attach documents to a Chat message. Only Chat
/// calls them, for a file the owner chose.
pub const DOCUMENT_ADD: &str = "document.add";
pub const DOCUMENT_EXCERPTS: &str = "document.excerpts";
pub const DOCUMENT_REMOVE: &str = "document.remove";

/// Whether a capability of this name is for Chat itself and not for a model.
pub fn only_for_chat(capability: &str) -> bool {
    [RECALL, DOCUMENT_ADD, DOCUMENT_EXCERPTS, DOCUMENT_REMOVE].contains(&capability)
}

pub fn enabled(schema: &JsonObject) -> bool {
    schema.get(MARKER) == Some(&Value::Bool(true))
}

/// The setting that turns automatic recall on, for a capability that offers it.
pub fn recall_setting<'a>(capability: &str, schema: &'a JsonObject) -> Option<&'a str> {
    (capability == RECALL && enabled(schema))
        .then(|| schema.get(RECALL_SETTING)?.as_str())
        .flatten()
}

/// The namespaces a permission names.
pub fn namespaces(scope: &DataScope) -> impl Iterator<Item = &str> {
    let ids = match scope {
        DataScope::Resources { resource_ids } => resource_ids.as_slice(),
        DataScope::AllResources | DataScope::None => &[],
    };
    ids.iter()
        .filter_map(|id| id.as_str().strip_prefix("memory-ns:"))
}

pub fn scope(tool: &str, input: &JsonObject) -> Option<DataScope> {
    let namespace = input.get("namespace")?.as_str()?;
    if namespace.is_empty()
        || namespace.len() > 128
        || !namespace
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b))
    {
        return None;
    }
    let mut ids = vec![ResourceId::new(format!("memory-ns:{namespace}"))];
    match tool {
        "memory.put" => ids.push(ResourceId::new(input.get("artifact_id")?.as_str()?)),
        RECALL | DOCUMENT_ADD | DOCUMENT_EXCERPTS | DOCUMENT_REMOVE | "memory.query"
        | "memory.summarize" | "memory.delete" => (),
        _ => return None,
    }
    DataScope::resources(ids).ok()
}

pub fn bind(
    tool: &str,
    input: &JsonObject,
    context: &InvocationContext,
) -> Result<JsonObject, HandlerFailure> {
    // Surface actions can submit a scope independently of their input.
    // Require the exact same set even for non-Chat callers.
    let expected =
        scope(tool, input).ok_or_else(|| HandlerFailure("Invalid memory request".into()))?;
    if !context.authorized_data_scope.covers(&expected)
        || !expected.covers(&context.authorized_data_scope)
    {
        return Err(HandlerFailure(
            "Memory namespace or source outside authorized scope".into(),
        ));
    }
    let mut bound = input.clone();
    let mut receipt = json!({"caller": context.invoked_by, "run_id": context.run_id});
    if tool == "memory.put" {
        let id = ArtifactId::new(input["artifact_id"].as_str().unwrap());
        let source = context
            .artifacts
            .read(&id)
            .map_err(|e| HandlerFailure(e.to_string()))?;
        receipt["source"] =
            serde_json::to_value(source).map_err(|e| HandlerFailure(e.to_string()))?;
    }
    bound.insert("_kestral".into(), receipt);
    Ok(bound)
}

pub fn constrain(schema: &mut JsonObject, scopes: &[DataScope]) {
    if !enabled(schema) {
        return;
    }
    schema.remove(MARKER);
    let mut names = std::collections::BTreeSet::new();
    for scope in scopes {
        match scope {
            DataScope::Resources { resource_ids } => names.extend(
                resource_ids
                    .iter()
                    .filter_map(|id| id.as_str().strip_prefix("memory-ns:")),
            ),
            DataScope::AllResources => return,
            DataScope::None => (),
        }
    }
    if let Some(field) = schema
        .get_mut("properties")
        .and_then(|p| p.get_mut("namespace"))
        .and_then(Value::as_object_mut)
    {
        if !names.is_empty() {
            field.insert("enum".into(), json!(names));
        }
    }
}
