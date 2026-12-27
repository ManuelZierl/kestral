//! The versioned plan a script compiles to. It is derived data for execution
//! and inspection, never an authorization.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use serde_json::{Map, Value};

use crate::{reject, Rejected};

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum ValueExpr {
    Literal {
        value: Value,
    },
    /// The whole result of an earlier step, or one of its nested fields.
    Result {
        step: usize,
        path: Vec<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Step {
    pub alias: String,
    pub tool: String,
    pub provider: String,
    pub capability: String,
    pub effect: String,
    pub arguments: BTreeMap<String, ValueExpr>,
    pub keyed: bool,
    /// Apps whose data can reach this step, other than its own provider.
    pub sources: BTreeSet<String>,
    pub contract_sha256: String,
    /// Grants may change between two steps, so this is not part of the digest.
    #[serde(skip)]
    pub asks: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Plan {
    pub language: &'static str,
    pub steps: Vec<Step>,
    pub output: ValueExpr,
}

impl Plan {
    pub fn sha256(&self) -> String {
        crate::sha256(self)
    }
}

impl Step {
    pub fn resolve(
        &self,
        operation: &str,
        results: &[&Value],
    ) -> Result<Map<String, Value>, Rejected> {
        let mut arguments = Map::new();
        for (name, expression) in &self.arguments {
            arguments.insert(name.clone(), expression.resolve(results)?);
        }
        if self.keyed {
            arguments.insert(crate::catalog::IDEMPOTENCY_KEY.into(), operation.into());
        }
        Ok(arguments)
    }
}

impl ValueExpr {
    pub fn resolve(&self, results: &[&Value]) -> Result<Value, Rejected> {
        match self {
            Self::Literal { value } => Ok(value.clone()),
            Self::Result { step, path } => {
                let mut value = match results.get(*step) {
                    Some(value) => *value,
                    None => return reject(format!("step {} has no result", step + 1)),
                };
                for field in path {
                    value = match value.get(field) {
                        Some(value) => value,
                        None => {
                            return reject(format!(
                                "the result of step {} has no field {field:?}",
                                step + 1
                            ))
                        }
                    };
                }
                Ok(value.clone())
            }
        }
    }
}
