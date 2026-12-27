//! The tools a script may name, built only from what the host says the
//! invoking app may use right now. Nothing here comes from a script or model.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use serde_json::{Map, Value};

/// A tool with a string parameter of this name receives the operation ID in
/// it. A script cannot set it.
pub const IDEMPOTENCY_KEY: &str = "idempotency_key";

/// One tool definition of the `agent-run` command.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolDefinition {
    #[serde(rename = "type")]
    pub kind: String,
    pub function: ToolFunction,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolFunction {
    pub name: String,
    pub description: String,
    pub parameters: Map<String, Value>,
}

/// One entry of the `tool_contracts` field of the `agent-run` command.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolContract {
    pub provider: String,
    pub capability: String,
    pub effect: String,
    /// The least interactive condition among the grants that cover the tool.
    pub condition: String,
    #[serde(default)]
    pub output_schema: Option<Value>,
}

#[derive(Clone, Debug)]
pub struct Tool {
    pub name: String,
    pub description: String,
    pub provider: String,
    pub capability: String,
    pub effect: String,
    /// Every use is shown to the owner with its resolved arguments.
    pub asks: bool,
    /// Positional parameters, in the order of the schema's `required` list.
    pub required: Vec<String>,
    /// Parameters settable only by name in a trailing `#{...}`.
    pub optional: BTreeSet<String>,
    pub keyed: bool,
    pub properties: Map<String, Value>,
    pub output_schema: Option<Value>,
    pub contract_sha256: String,
}

#[derive(Clone, Debug, Default)]
pub struct Catalog {
    pub tools: BTreeMap<String, Tool>,
    /// Tools a script cannot name, with the reason.
    pub unavailable: BTreeMap<String, String>,
}

impl Catalog {
    pub fn new(
        definitions: Vec<ToolDefinition>,
        contracts: BTreeMap<String, ToolContract>,
    ) -> Self {
        let mut catalog = Self::default();
        for ToolDefinition { function, .. } in definitions {
            let name = function.name.clone();
            let entry = contracts
                .get(&name)
                .ok_or_else(|| "the host sent no contract for it".to_string())
                .and_then(|contract| tool(function, contract));
            match entry {
                Ok((alias, tool)) => {
                    catalog.tools.insert(alias, tool);
                }
                Err(reason) => {
                    catalog.unavailable.insert(name, reason);
                }
            }
        }
        catalog
    }
}

fn tool(function: ToolFunction, contract: &ToolContract) -> Result<(String, Tool), String> {
    // The host builds `provider__action`; both halves are identifiers, so the
    // alias is unique exactly when the tool name is.
    let alias = function
        .name
        .split_once("__")
        .map(|(provider, action)| format!("{provider}.{action}"))
        .filter(|alias| crate::compile::is_callable(alias))
        .ok_or("its name cannot be written in a script")?;
    let properties = match function.parameters.get("properties") {
        None => Map::new(),
        Some(Value::Object(properties)) => properties.clone(),
        Some(_) => return Err("its parameters are not an object schema".into()),
    };
    let mut required = Vec::new();
    for name in function
        .parameters
        .get("required")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        let schema = properties
            .get(name)
            .ok_or_else(|| format!("required parameter {name:?} is not described"))?;
        if simple_type(schema).is_none() {
            return Err(format!("parameter {name:?} has no single JSON type"));
        }
        required.push(name.to_string());
    }
    let keyed = properties
        .get(IDEMPOTENCY_KEY)
        .and_then(simple_type)
        .is_some_and(|kind| kind == "string");
    if keyed {
        required.retain(|name| name != IDEMPOTENCY_KEY);
    }
    let optional = properties
        .keys()
        .filter(|name| !required.contains(name) && !(keyed && *name == IDEMPOTENCY_KEY))
        .cloned()
        .collect();
    let contract_sha256 = crate::sha256(&(
        &contract.provider,
        &contract.capability,
        &contract.effect,
        &function.parameters,
        &contract.output_schema,
    ));
    Ok((
        alias,
        Tool {
            name: function.name,
            description: function.description,
            provider: contract.provider.clone(),
            capability: contract.capability.clone(),
            effect: contract.effect.clone(),
            asks: contract.condition == "requires-approval",
            required,
            optional,
            keyed,
            properties,
            output_schema: contract.output_schema.clone(),
            contract_sha256,
        },
    ))
}

/// The one JSON type a schema names, if it names exactly one.
pub fn simple_type(schema: &Value) -> Option<&str> {
    schema.get("type")?.as_str().filter(|name| {
        matches!(
            *name,
            "string" | "integer" | "number" | "boolean" | "object" | "array" | "null"
        )
    })
}

/// `contacts.lookup(name: string) -> {iban: string}`
pub fn signature(alias: &str, tool: &Tool) -> String {
    let typed = |name: &String| {
        let kind = tool
            .properties
            .get(name)
            .map_or_else(|| "any".into(), describe);
        format!("{name}: {kind}")
    };
    let mut parameters: Vec<String> = tool.required.iter().map(typed).collect();
    if !tool.optional.is_empty() {
        let optional: Vec<String> = tool.optional.iter().map(typed).collect();
        parameters.push(format!("#{{{}}}", optional.join(", ")));
    }
    let output = tool
        .output_schema
        .as_ref()
        .map_or_else(|| "unknown".into(), describe);
    format!("{alias}({}) -> {output}", parameters.join(", "))
}

fn describe(schema: &Value) -> String {
    if let Some(options) = schema.get("enum").and_then(Value::as_array) {
        return options
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("|");
    }
    match simple_type(schema) {
        Some("object") => {
            let fields = fields(schema)
                .map(|(name, schema)| format!("{name}: {}", simple_type(schema).unwrap_or("any")))
                .collect::<Vec<_>>();
            format!("{{{}}}", fields.join(", "))
        }
        Some(name) => name.into(),
        None => "any".into(),
    }
}

/// Fields that are always present: the only ones a script may read.
pub fn fields(schema: &Value) -> impl Iterator<Item = (&str, &Value)> {
    let properties = schema.get("properties").and_then(Value::as_object);
    schema
        .get("required")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter_map(move |name| Some((name, properties?.get(name)?)))
}
