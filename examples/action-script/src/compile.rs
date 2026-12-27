//! Source text to [`Plan`]. Every rule here runs before the first effect.

use std::collections::{BTreeMap, BTreeSet};

use rhai::{ASTFlags, Engine, Expr, FnCallExpr, OptimizationLevel, Stmt};
use serde_json::{json, Value};

use crate::catalog::{fields, simple_type, Catalog, Tool, IDEMPOTENCY_KEY};
use crate::plan::{Plan, Step, ValueExpr};
use crate::{reject, Rejected, LANGUAGE, MAX_INTEGER, MAX_NODES, MAX_SOURCE_BYTES, MAX_STEPS};

/// Compile `source` against the tools available now.
///
/// `local_apps` are apps the owner declared to keep data on this computer.
/// Data may flow into them without a question; see [`Builder::check_flow`].
pub fn compile(
    source: &str,
    catalog: &Catalog,
    local_apps: &BTreeSet<String>,
) -> Result<Plan, Rejected> {
    if source.len() > MAX_SOURCE_BYTES {
        return reject(format!(
            "the script is longer than {MAX_SOURCE_BYTES} bytes"
        ));
    }
    let ast = parser()
        .compile(source)
        .map_err(|error| Rejected(format!("syntax: {error}")))?;
    let mut nodes = 0usize;
    ast.walk(&mut |_| {
        nodes += 1;
        nodes <= MAX_NODES
    });
    if nodes > MAX_NODES {
        return reject("the script has too many parts");
    }
    let mut builder = Builder {
        catalog,
        local_apps,
        names: BTreeMap::new(),
        steps: Vec::new(),
    };
    let mut output = None;
    for (index, statement) in ast.statements().iter().enumerate() {
        if output.is_some() {
            return reject("`return` must be the last statement");
        }
        match statement {
            Stmt::Noop(_) => {}
            Stmt::Var(data, flags, _) if flags.is_empty() => {
                let (ident, expression, _) = &**data;
                let name = ident.name.to_string();
                if !is_identifier(&name) || builder.names.contains_key(&name) {
                    return reject(format!("the name {name:?} is invalid or already used"));
                }
                let value = builder.expression(expression)?;
                builder.names.insert(name, value);
            }
            Stmt::Return(Some(expression), flags, _) if !flags.contains(ASTFlags::BREAK) => {
                output = Some(builder.expression(expression)?.value);
            }
            Stmt::Expr(expression) if matches!(&**expression, Expr::Dot(..)) => {
                let before = builder.steps.len();
                builder.expression(expression)?;
                if builder.steps.len() == before {
                    return reject("a statement must call a tool");
                }
            }
            _ => {
                return reject(format!(
                    "statement {} is not supported: use `let`, a tool call or `return`",
                    index + 1
                ))
            }
        }
    }
    match output {
        Some(output) => Ok(Plan {
            language: LANGUAGE,
            steps: builder.steps,
            output,
        }),
        None => reject("the script must end with `return`"),
    }
}

/// Whether `provider.action` parses as a call, so reserved words are excluded.
pub(crate) fn is_callable(alias: &str) -> bool {
    alias.split('.').count() == 2
        && alias.split('.').all(is_identifier)
        && parser().compile(format!("{alias}();")).is_ok_and(|ast| {
            matches!(ast.statements(), [Stmt::Expr(expression)]
                if matches!(&**expression, Expr::Dot(..)))
        })
}

fn parser() -> Engine {
    let mut engine = Engine::new_raw();
    engine.set_optimization_level(OptimizationLevel::None);
    engine.set_max_expr_depths(16);
    engine.set_max_variables(MAX_STEPS * 2);
    engine.set_max_string_size(MAX_SOURCE_BYTES);
    engine
}

fn is_identifier(name: &str) -> bool {
    name.bytes()
        .next()
        .is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_')
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

/// A value, what is known about its shape, and whose data it carries.
#[derive(Clone)]
struct Typed {
    value: ValueExpr,
    schema: Option<Value>,
    sources: BTreeSet<String>,
}

struct Builder<'a> {
    catalog: &'a Catalog,
    local_apps: &'a BTreeSet<String>,
    names: BTreeMap<String, Typed>,
    steps: Vec<Step>,
}

impl Builder<'_> {
    fn expression(&mut self, expression: &Expr) -> Result<Typed, Rejected> {
        match expression {
            Expr::StringConstant(text, _) => Ok(literal(json!(text.as_str()), "string")),
            Expr::IntegerConstant(number, _) if number.unsigned_abs() > MAX_INTEGER as u64 => {
                reject(format!("the number {number} is too large to pass exactly"))
            }
            Expr::IntegerConstant(number, _) => Ok(literal(json!(number), "integer")),
            Expr::FloatConstant(number, _) if !number.is_finite() => {
                reject("a number is too large")
            }
            Expr::FloatConstant(number, _) => Ok(literal(json!(**number), "number")),
            Expr::BoolConstant(value, _) => Ok(literal(json!(value), "boolean")),
            Expr::Unit(_) => Ok(literal(Value::Null, "null")),
            Expr::Variable(data, _, _) => match self.names.get(data.1.as_str()) {
                Some(value) => Ok(value.clone()),
                None => reject(format!("unknown name {:?}", data.1.as_str())),
            },
            Expr::Dot(data, flags, _) if flags.is_empty() => match &data.rhs {
                Expr::Property(property, _) => {
                    let object = self.expression(&data.lhs)?;
                    field(object, property.2.as_str())
                }
                Expr::MethodCall(call, _) | Expr::FnCall(call, _) => match &data.lhs {
                    Expr::Variable(provider, _, _) => {
                        self.call(&format!("{}.{}", provider.1, call.name), call)
                    }
                    _ => reject("a tool call is written `app.action(...)`"),
                },
                // Rhai nests `a.b.c` to the right.
                Expr::Dot(..) => {
                    reject("read one field at a time: bind it with `let` before reading further")
                }
                _ => reject("this use of `.` is not supported"),
            },
            _ => reject(
                "only literals, names, fields and tool calls are supported (no arithmetic, \
                 indexing, conditions or loops)",
            ),
        }
    }

    fn call(&mut self, alias: &str, call: &FnCallExpr) -> Result<Typed, Rejected> {
        let Some(tool) = self.catalog.tools.get(alias) else {
            return reject(format!("unknown tool {alias:?}"));
        };
        let mut given = Vec::new();
        let mut arguments = call.args.iter();
        for name in &tool.required {
            match arguments.next() {
                Some(expression) => given.push((name.clone(), expression)),
                None => {
                    return reject(format!(
                        "{alias} needs {} argument(s): {}",
                        tool.required.len(),
                        tool.required.join(", ")
                    ))
                }
            }
        }
        match (arguments.next(), arguments.next()) {
            (None, _) => {}
            (Some(Expr::Map(map, _)), None) if !tool.optional.is_empty() => {
                for (name, expression) in &map.0 {
                    if !tool.optional.contains(name.as_str()) {
                        return reject(format!("{alias} has no optional parameter {name:?}"));
                    }
                    given.push((name.as_str().to_string(), expression));
                }
            }
            _ => return reject(format!("{alias} has too many arguments")),
        }
        let mut sources = BTreeSet::new();
        let mut resolved = BTreeMap::new();
        for (name, expression) in given {
            let value = self.expression(expression)?;
            check_argument(alias, &name, &value, &tool.properties[&name])?;
            sources.extend(value.sources);
            resolved.insert(name, value.value);
        }
        self.check_flow(alias, tool, &sources)?;
        // Nested calls in the arguments were appended first.
        if self.steps.len() >= MAX_STEPS {
            return reject(format!("the script has more than {MAX_STEPS} tool calls"));
        }
        let step = self.steps.len();
        self.steps.push(Step {
            alias: alias.to_string(),
            tool: tool.name.clone(),
            provider: tool.provider.clone(),
            capability: tool.capability.clone(),
            effect: tool.effect.clone(),
            arguments: resolved,
            keyed: tool.keyed,
            sources: sources
                .iter()
                .filter(|source| **source != tool.provider)
                .cloned()
                .collect(),
            contract_sha256: tool.contract_sha256.clone(),
            asks: tool.asks,
        });
        // The result may repeat anything the tool was given.
        sources.insert(tool.provider.clone());
        Ok(Typed {
            value: ValueExpr::Result {
                step,
                path: Vec::new(),
            },
            schema: tool.output_schema.clone(),
            sources,
        })
    }

    /// The two rules that need no trust in the script or in tool output.
    ///
    /// 1. Only a provider-declared `read-only` tool may run without a question
    ///    each time. The declaration is not proof, so the owner's silent grant
    ///    is needed as well.
    /// 2. Data read from an app is local-only. Passing it to another app needs
    ///    a question, because that app may send it anywhere, unless the owner
    ///    listed the receiving app as local.
    ///
    /// A script has no conditions or loops, so a value can influence only the
    /// arguments it is written into. That makes this check complete for the
    /// script itself; what a tool does with its input is outside it.
    fn check_flow(
        &self,
        alias: &str,
        tool: &Tool,
        sources: &BTreeSet<String>,
    ) -> Result<(), Rejected> {
        if tool.asks {
            return Ok(());
        }
        if tool.effect != "read-only" {
            return reject(format!(
                "{alias} is not declared read-only, so its permission must be \
                 \"Requires approval\" before a script can use it"
            ));
        }
        let foreign: Vec<&str> = sources
            .iter()
            .filter(|source| **source != tool.provider)
            .map(String::as_str)
            .collect();
        if !foreign.is_empty() && !self.local_apps.contains(&tool.provider) {
            return reject(format!(
                "{alias} would receive data from {} without asking you. Set its permission to \
                 \"Requires approval\", or list {} as a local app in this app's settings",
                foreign.join(", "),
                tool.provider
            ));
        }
        Ok(())
    }
}

fn literal(value: Value, kind: &str) -> Typed {
    Typed {
        value: ValueExpr::Literal { value },
        schema: Some(json!({ "type": kind })),
        sources: BTreeSet::new(),
    }
}

fn field(object: Typed, name: &str) -> Result<Typed, Rejected> {
    let ValueExpr::Result { step, mut path } = object.value else {
        return reject(format!("cannot read field {name:?} of a literal"));
    };
    let Some(schema) = object.schema else {
        return reject(format!(
            "cannot read field {name:?}: the tool does not describe its result"
        ));
    };
    let Some(property) = fields(&schema).find(|field| field.0 == name) else {
        let known: Vec<&str> = fields(&schema).map(|field| field.0).collect();
        return reject(format!(
            "the result has no field {name:?} that is always present; it has: {}",
            if known.is_empty() {
                "none".into()
            } else {
                known.join(", ")
            }
        ));
    };
    path.push(name.to_string());
    Ok(Typed {
        value: ValueExpr::Result { step, path },
        schema: Some(property.1.clone()),
        sources: object.sources,
    })
}

fn check_argument(
    alias: &str,
    name: &str,
    actual: &Typed,
    expected: &Value,
) -> Result<(), Rejected> {
    debug_assert_ne!(name, IDEMPOTENCY_KEY);
    let Some(wanted) = simple_type(expected) else {
        return reject(format!(
            "{alias}: parameter {name:?} has no single JSON type"
        ));
    };
    let found = actual.schema.as_ref().and_then(simple_type);
    if found != Some(wanted) && !(wanted == "number" && found == Some("integer")) {
        return reject(format!(
            "{alias}: parameter {name:?} must be {wanted}, not {}",
            found.unwrap_or("a value of unknown type")
        ));
    }
    if let (ValueExpr::Literal { value }, Some(options)) = (
        &actual.value,
        expected.get("enum").and_then(Value::as_array),
    ) {
        if !options.contains(value) {
            return reject(format!("{alias}: parameter {name:?} cannot be {value}"));
        }
    }
    Ok(())
}
