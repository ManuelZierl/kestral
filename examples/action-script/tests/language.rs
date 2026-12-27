//! The grammar, static checks and model prompt, without a kernel.

use std::collections::{BTreeMap, BTreeSet};

use kestral_action_script::catalog::{Catalog, ToolContract, ToolDefinition};
use kestral_action_script::compile::compile;
use kestral_action_script::journal::{Next, Run};
use kestral_action_script::plan::{Plan, ValueExpr};
use kestral_action_script::write;
use serde_json::{json, Value};

fn entry(name: &str, effect: &str, condition: &str, input: Value, output: Value) -> (Value, Value) {
    let (provider, capability) = name.split_once("__").unwrap_or(("app", name));
    (
        json!({"type": "function", "function": {
            "name": name, "description": "Does it.\nMore text.", "parameters": input,
        }}),
        json!({
            "provider": provider, "capability": capability, "effect": effect,
            "condition": condition, "output_schema": output,
        }),
    )
}

fn catalog(entries: Vec<(Value, Value)>) -> Catalog {
    let mut tools: Vec<ToolDefinition> = Vec::new();
    let mut contracts: BTreeMap<String, ToolContract> = BTreeMap::new();
    for (tool, contract) in entries {
        contracts.insert(
            tool["function"]["name"].as_str().unwrap().into(),
            serde_json::from_value(contract).unwrap(),
        );
        tools.push(serde_json::from_value(tool).unwrap());
    }
    Catalog::new(tools, contracts)
}

fn object(properties: Value, required: Value) -> Value {
    json!({"type": "object", "properties": properties, "required": required})
}

fn standard() -> Catalog {
    let contact = object(
        json!({
            "email": {"type": "string"}, "age": {"type": "integer"},
            "nickname": {"type": "string"}, "home": {"type": "object"},
        }),
        json!(["email", "age", "home"]),
    );
    catalog(vec![
        entry(
            "contacts__find",
            "read-only",
            "silent",
            // Alphabetical order differs from the declared order on purpose.
            object(
                json!({"surname": {"type": "string"}, "name": {"type": "string"},
                    "limit": {"type": "integer"}}),
                json!(["surname", "name"]),
            ),
            contact,
        ),
        entry(
            "mail__send",
            "external-write",
            "requires-approval",
            object(
                json!({"to": {"type": "string"}, "text": {"type": "string"},
                    "priority": {"type": "string", "enum": ["low", "high"]},
                    "score": {"type": "number"}, "idempotency_key": {"type": "string"}}),
                json!(["to", "text", "idempotency_key"]),
            ),
            Value::Null,
        ),
    ])
}

fn plan(source: &str) -> Result<Plan, String> {
    compile(source, &standard(), &BTreeSet::new()).map_err(|error| error.0)
}

#[test]
fn positional_arguments_follow_the_declared_required_order() {
    let plan = plan(r#"return contacts.find("Lovelace", "Ada");"#).unwrap();
    let literal = |text: &str| ValueExpr::Literal { value: json!(text) };
    assert_eq!(plan.steps[0].arguments["surname"], literal("Lovelace"));
    assert_eq!(plan.steps[0].arguments["name"], literal("Ada"));
    assert!(!plan.steps[0].arguments.contains_key("limit"));
}

#[test]
fn optional_parameters_are_named_and_nested_calls_become_earlier_steps() {
    let plan = plan(
        r#"let p = contacts.find("Lovelace", "Ada", #{limit: 1});
           return mail.send(p.email, "Hi", #{priority: "high", score: -2});"#,
    )
    .unwrap();
    assert_eq!(plan.steps.len(), 2);
    assert_eq!(
        plan.steps[1].arguments["to"],
        ValueExpr::Result {
            step: 0,
            path: vec!["email".into()]
        }
    );
    assert_eq!(
        plan.steps[1].sources,
        BTreeSet::from(["contacts".to_string()])
    );
    assert_eq!(
        plan.steps[1].arguments["score"],
        ValueExpr::Literal { value: json!(-2) }
    );
    assert!(plan.steps[1].asks);
}

#[test]
fn rejections_name_the_problem() {
    let ada = r#"let p = contacts.find("Lovelace", "Ada");"#;
    for (source, expected) in [
        ("return 1 + 2;", "no arithmetic"),
        ("return [1];", "syntax"),
        ("fn f() { 1 } return 1;", "syntax"),
        ("while true {} return 1;", "not supported"),
        ("let x = 1;", "must end with `return`"),
        ("return mail.nothing();", "unknown tool"),
        ("return mail.send(\"a\");", "needs 2 argument(s): to, text"),
        (
            "return mail.send(\"a\", 1);",
            "\"text\" must be string, not integer",
        ),
        (
            "return mail.send(\"a\", \"b\", \"c\");",
            "too many arguments",
        ),
        (
            "return mail.send(\"a\", \"b\", #{other: 1});",
            "no optional parameter",
        ),
        (
            "return mail.send(\"a\", \"b\", #{priority: \"urgent\"});",
            "cannot be \"urgent\"",
        ),
        (
            "return mail.send(\"a\", \"b\", #{idempotency_key: \"x\"});",
            "no optional parameter",
        ),
        ("return ghost;", "unknown name"),
        ("return 1e400;", "too large"),
        (
            "let m = mail.send(\"a\", \"b\"); return m.id;",
            "does not describe its result",
        ),
        (&format!("{ada} return p.nickname;"), "email, age, home"),
        (&format!("{ada} return p.home.city;"), "one field at a time"),
        (&format!("{ada} p.email; return 1;"), "must call a tool"),
        (
            &format!("{ada} return mail.send(p.age, \"b\");"),
            "not integer",
        ),
        (
            &format!("let q = {}1{}; return q;", "(".repeat(40), ")".repeat(40)),
            "syntax",
        ),
    ] {
        let error = plan(source).expect_err(source);
        assert!(error.contains(expected), "{source}\n{error}");
    }
}

#[test]
fn an_idempotency_key_is_the_stable_operation_id() {
    let catalog = standard();
    let source = r#"return mail.send("a", "b");"#;
    let run = Run::start("run-7", source, &catalog, &BTreeSet::new()).unwrap();
    let saved = run.journal().clone();
    let resumed = Run::resume(saved, &catalog, &BTreeSet::new()).unwrap();
    for run in [run, resumed] {
        let Next::Step(proposal) = run.next().unwrap() else {
            panic!("a step is due");
        };
        assert_eq!(proposal.operation, "run-7-1");
        assert_eq!(proposal.arguments["idempotency_key"], "run-7-1");
    }
}

#[test]
fn a_changed_tool_contract_stops_a_saved_run_but_a_changed_grant_does_not() {
    let tool = |effect: &str, condition: &str| {
        let input = object(json!({"id": {"type": "string"}}), json!(["id"]));
        catalog(vec![entry("a__get", effect, condition, input, Value::Null)])
    };
    let nobody = BTreeSet::new();
    let source = "return a.get(\"1\");";
    let saved = Run::start("k", source, &tool("read-only", "silent"), &nobody).unwrap();
    let saved = saved.journal().clone();
    assert!(Run::resume(
        saved.clone(),
        &tool("read-only", "requires-approval"),
        &nobody
    )
    .is_ok());
    let error = Run::resume(saved, &tool("local-write", "requires-approval"), &nobody);
    assert!(error.unwrap_err().0.contains("a tool changed"));
}

#[test]
fn tools_that_cannot_be_written_or_typed_are_listed_with_a_reason() {
    let text = object(json!({"q": {"type": "string"}}), json!(["q"]));
    let union = object(json!({"q": {"type": ["string", "null"]}}), json!(["q"]));
    let catalog = catalog(vec![
        entry("a__find", "read-only", "silent", text.clone(), Value::Null),
        entry(
            "a__import",
            "read-only",
            "silent",
            text.clone(),
            Value::Null,
        ),
        entry("shortened", "read-only", "silent", text, Value::Null),
        entry("a__union", "read-only", "silent", union, Value::Null),
    ]);
    assert_eq!(catalog.tools.keys().collect::<Vec<_>>(), ["a.find"]);
    assert_eq!(
        catalog.unavailable.keys().collect::<Vec<_>>(),
        ["a__import", "a__union", "shortened"]
    );
}

#[test]
fn the_prompt_lists_signatures_and_replies_are_unwrapped() {
    let prompt = write::system_prompt(&standard());
    assert!(prompt.contains(
        "contacts.find(surname: string, name: string, #{limit: integer}) -> \
         {email: string, age: integer, home: object} // Does it.\n"
    ));
    assert!(prompt.contains(
        "mail.send(to: string, text: string, #{priority: \"low\"|\"high\", score: number}) -> unknown"
    ));
    assert!(!prompt.contains("idempotency_key") && !prompt.contains("More text"));
    for reply in [
        "return 1;",
        "<think>\nreturn 2;\n</think>\n\nreturn 1;",
        "```rhai\nreturn 1;\n```",
        "Here it is:\n```\nreturn 1;\n```\nDone.",
    ] {
        assert_eq!(write::script(reply), "return 1;", "{reply}");
    }
}
