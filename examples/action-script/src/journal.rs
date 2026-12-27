//! The checkpoint of one script run.
//!
//! A step is dispatched at most once per explicit request. The journal knows
//! three outcomes, and only "completed" and "not run" are certain. Whoever
//! keeps the journal must save the fact that a step was requested *before*
//! requesting it: one that was never answered may have happened, like a
//! `Failed` one, and is repeated only on an explicit request
//! (`app/ui/runs.mjs` does this for the app).

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::catalog::Catalog;
use crate::compile::compile;
use crate::plan::{Plan, Step};
use crate::{
    reject, sha256, Rejected, MAX_APPROVAL_BYTES, MAX_RESULT_BYTES, MAX_TOTAL_RESULT_BYTES,
};

pub const FORMAT: &str = "kestral-script-run-1";
const CHANGED: &str = "the saved run does not match its script, so it cannot continue";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Journal {
    pub format: String,
    /// Chosen once per run; operation IDs derive from it.
    pub key: String,
    pub source: String,
    pub plan_sha256: String,
    /// Steps in order. All but the last are completed.
    pub records: Vec<Record>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub operation: String,
    pub arguments_sha256: String,
    pub outcome: Outcome,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Outcome {
    Completed {
        result: Value,
    },
    /// The host confirms that no tool code was entered.
    NotRun {
        reason: String,
    },
    /// The step was started. It may have taken effect.
    Failed {
        detail: String,
    },
}

/// A step that is ready to run, with the values it will use.
#[derive(Clone, Debug, PartialEq)]
pub struct Proposal<'a> {
    pub index: usize,
    pub operation: String,
    pub step: &'a Step,
    pub arguments: Map<String, Value>,
    /// How the previous attempt at this step ended.
    pub previous: Option<&'a Outcome>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Next<'a> {
    Step(Proposal<'a>),
    Done(Value),
}

/// A journal checked against its script and the tools available now.
#[derive(Clone, Debug)]
pub struct Run {
    plan: Plan,
    journal: Journal,
}

impl Run {
    pub fn start(
        key: &str,
        source: &str,
        catalog: &Catalog,
        local_apps: &BTreeSet<String>,
    ) -> Result<Self, Rejected> {
        if key.is_empty()
            || key.len() > 64
            || !key
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        {
            return reject("a run key is 1 to 64 ASCII letters, digits or '-'");
        }
        let plan = compile(source, catalog, local_apps)?;
        Ok(Self {
            journal: Journal {
                format: FORMAT.into(),
                key: key.into(),
                source: source.into(),
                plan_sha256: plan.sha256(),
                records: Vec::new(),
            },
            plan,
        })
    }

    /// Continue a saved run. Fails if the script, a tool contract or a
    /// recorded argument no longer matches: a changed plan never inherits the
    /// results of the old one.
    pub fn resume(
        journal: Journal,
        catalog: &Catalog,
        local_apps: &BTreeSet<String>,
    ) -> Result<Self, Rejected> {
        if journal.format != FORMAT {
            return reject(format!("unsupported run format {:?}", journal.format));
        }
        let mut run = Self::start(&journal.key, &journal.source, catalog, local_apps)?;
        if run.journal.plan_sha256 != journal.plan_sha256 {
            return reject("a tool changed since this run started. Start a new run");
        }
        for record in journal.records {
            let Next::Step(proposal) = run.next()? else {
                return reject(CHANGED);
            };
            if record.operation != proposal.operation
                || record.arguments_sha256 != sha256(&proposal.arguments)
                || !run.last_completed()
            {
                return reject(CHANGED);
            }
            run.journal.records.push(record);
        }
        Ok(run)
    }

    pub fn journal(&self) -> &Journal {
        &self.journal
    }

    pub fn plan(&self) -> &Plan {
        &self.plan
    }

    pub fn next(&self) -> Result<Next<'_>, Rejected> {
        let results = self.results();
        let index = results.len();
        let Some(step) = self.plan.steps.get(index) else {
            return Ok(Next::Done(self.plan.output.resolve(&results)?));
        };
        let operation = format!("{}-{}", self.journal.key, index + 1);
        let arguments = step.resolve(&operation, &results)?;
        Ok(Next::Step(Proposal {
            index,
            operation,
            step,
            arguments,
            previous: self
                .journal
                .records
                .get(index)
                .map(|record| &record.outcome),
        }))
    }

    /// Check that `operation` is the step that may run now. A step that may
    /// already have taken effect also needs `repeat`.
    pub fn begin(&self, operation: &str, repeat: bool) -> Result<Proposal<'_>, Rejected> {
        let Next::Step(proposal) = self.next()? else {
            return reject("this run has already finished");
        };
        if proposal.operation != operation {
            return reject(format!(
                "step {operation:?} is not the next step of this run"
            ));
        }
        if matches!(proposal.previous, Some(Outcome::Failed { .. })) && !repeat {
            return reject("this step may already have taken effect, so it is not repeated");
        }
        if proposal.step.asks {
            // Never ask about values the prompt would cut off.
            let shown = serde_json::to_string_pretty(&proposal.arguments)
                .map_err(|error| Rejected(error.to_string()))?;
            if shown.len() > MAX_APPROVAL_BYTES {
                return reject(format!(
                    "the values of this step are longer than the {MAX_APPROVAL_BYTES} bytes an \
                     approval can show"
                ));
            }
        }
        Ok(proposal)
    }

    /// Record how the next step ended, replacing an earlier unfinished try.
    pub fn record(&mut self, outcome: Outcome) -> Result<(), Rejected> {
        let Next::Step(proposal) = self.next()? else {
            return reject("this run has already finished");
        };
        let (index, operation) = (proposal.index, proposal.operation);
        let arguments_sha256 = sha256(&proposal.arguments);
        let outcome = match outcome {
            Outcome::Completed { result } if !self.fits(&result) => Outcome::Failed {
                detail: "The step finished, but its result is too large to keep".into(),
            },
            outcome => outcome,
        };
        // A refused repetition does not undo what the first try may have done.
        let doubtful = matches!(
            self.journal.records.get(index),
            Some(Record {
                outcome: Outcome::Failed { .. },
                ..
            })
        );
        if doubtful && matches!(outcome, Outcome::NotRun { .. }) {
            return Ok(());
        }
        self.journal.records.truncate(index);
        self.journal.records.push(Record {
            operation,
            arguments_sha256,
            outcome,
        });
        Ok(())
    }

    fn results(&self) -> Vec<&Value> {
        self.journal
            .records
            .iter()
            .map_while(|record| match &record.outcome {
                Outcome::Completed { result } => Some(result),
                _ => None,
            })
            .collect()
    }

    fn last_completed(&self) -> bool {
        self.results().len() == self.journal.records.len()
    }

    fn fits(&self, result: &Value) -> bool {
        let size = |value: &Value| value.to_string().len();
        let total: usize = self.results().into_iter().map(size).sum();
        size(result) <= MAX_RESULT_BYTES && total + size(result) <= MAX_TOTAL_RESULT_BYTES
    }
}
