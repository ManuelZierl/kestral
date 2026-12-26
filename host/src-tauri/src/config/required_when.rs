//! Settings that are needed only for some choices of another setting.
//!
//! A property opts in with [`MARKER`], for example
//! `{"service": ["custom"]}`: once every named setting has one of the listed
//! values, this one must not be left empty. It is checked when settings are
//! saved, never when stored settings are read, so a rule added by an update
//! cannot make existing settings unusable.
use app_host_kernel::JsonObject;
use serde_json::Value;

const MARKER: &str = "x-kestral-required-when";

fn properties(schema: &JsonObject) -> impl Iterator<Item = (&String, &Value)> {
    schema
        .get("properties")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
}

fn title<'a>(name: &'a str, property: Option<&'a Value>) -> &'a str {
    property
        .and_then(|property| property.get("title")?.as_str())
        .unwrap_or(name)
}

/// The first setting that is needed for the chosen values and is empty.
pub(super) fn missing_setting(schema: &JsonObject, config: &JsonObject) -> Option<String> {
    let all = schema.get("properties")?;
    properties(schema).find_map(|(name, property)| {
        let conditions = property.get(MARKER)?.as_object()?;
        let empty = match config.get(name) {
            None | Some(Value::Null) => true,
            Some(Value::String(text)) => text.trim().is_empty(),
            Some(_) => false,
        };
        let applies = conditions.iter().all(|(other, values)| {
            config
                .get(other)
                .zip(values.as_array())
                .is_some_and(|(chosen, values)| values.contains(chosen))
        });
        (empty && applies).then(|| {
            let choices = conditions
                .keys()
                .map(|other| {
                    let chosen = config[other].as_str().unwrap_or_default();
                    format!("{} is {chosen}", title(other, all.get(other)))
                })
                .collect::<Vec<_>>();
            format!(
                "{} is required when {}",
                title(name, Some(property)),
                choices.join(" and ")
            )
        })
    })
}

/// Why a package may not declare these rules.
pub(crate) fn declaration_error(schema: &JsonObject) -> Option<String> {
    let all = schema.get("properties").and_then(Value::as_object)?;
    all.iter().find_map(|(name, property)| {
        let marker = property.get(MARKER)?;
        let valid = marker.as_object().is_some_and(|conditions| {
            !conditions.is_empty()
                && conditions.iter().all(|(other, values)| {
                    let text = all.get(other).and_then(|other| other.get("type"))
                        == Some(&"string".into());
                    let listed = values.as_array().is_some_and(|values| {
                        !values.is_empty() && values.iter().all(Value::is_string)
                    });
                    other != name && text && listed
                })
        });
        (!valid).then(|| {
            format!(
                "'{MARKER}' of '{name}' must map other string settings to lists of their values"
            )
        })
    })
}

#[cfg(test)]
mod tests;
