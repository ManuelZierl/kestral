use super::*;
use serde_json::json;

fn object(value: Value) -> JsonObject {
    value.as_object().cloned().unwrap()
}

fn schema(marker: Value) -> JsonObject {
    object(json!({"type": "object", "properties": {
        "service": {"type": "string", "title": "Search service"},
        "address": {"type": "string", "title": "Server address", MARKER: marker},
        "limit": {"type": "integer"},
    }}))
}

#[test]
fn a_setting_is_required_only_for_the_choices_that_need_it() {
    let schema = schema(json!({"service": ["own", "team"]}));
    let missing = |config| missing_setting(&schema, &object(config));
    assert_eq!(missing(json!({"service": "public", "address": ""})), None);
    assert_eq!(missing(json!({})), None);
    assert_eq!(missing(json!({"service": "own", "address": "x"})), None);
    let message = "Server address is required when Search service is own";
    for empty in [
        json!({"service": "own"}),
        json!({"service": "own", "address": "  "}),
    ] {
        assert_eq!(missing(empty).as_deref(), Some(message));
    }
}

#[test]
fn a_rule_must_name_other_text_settings_and_their_values() {
    assert_eq!(
        declaration_error(&schema(json!({"service": ["own"]}))),
        None
    );
    assert_eq!(declaration_error(&object(json!({"type": "object"}))), None);
    for wrong in [
        json!(true),
        json!({}),
        json!({"service": []}),
        json!({"service": "own"}),
        json!({"service": [1]}),
        json!({"address": ["own"]}),
        json!({"limit": ["1"]}),
        json!({"unknown": ["own"]}),
    ] {
        assert!(
            declaration_error(&schema(wrong.clone())).is_some(),
            "{wrong}"
        );
    }
}
