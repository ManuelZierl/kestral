use super::*;
use crate::atomic_json::{load_json_document, persist_json_document, standard_writer};
use app_host_kernel::services::registry::APP_DATA_CHANGED_TOPIC;
use app_host_kernel::services::router::AppDataChangeKind;
use croner::Cron;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::str::FromStr;

const MAX_ROUTINES: usize = 100;
const HISTORY_LIMIT: usize = 50;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RoutineSpec {
    pub name: String,
    pub identity_id: Option<AppId>,
    pub capability: CapabilityRef,
    pub input: JsonObject,
    pub data_scope: DataScope,
    pub trigger: Trigger,
    pub budget: Budget,
    pub approval_ttl_seconds: u64,
    /// `None`, also for routines stored before this existed, sends nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notify: Option<notices::Notify>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) enum Trigger {
    Interval {
        seconds: u32,
    },
    Cron {
        expression: String,
    },
    Event {
        topic: String,
        resource_ref: Option<String>,
        /// `None`, also for routines stored before this filter existed,
        /// accepts every change kind.
        #[serde(default)]
        change_kinds: Option<Vec<AppDataChangeKind>>,
    },
}

impl Trigger {
    pub fn next(&self, now: DateTime<Utc>) -> Result<Option<DateTime<Utc>>, String> {
        match self {
            Self::Interval { seconds } if *seconds > 0 => {
                Ok(Some(now + chrono::Duration::seconds(i64::from(*seconds))))
            }
            Self::Cron { expression }
                if expression.len() <= 128 && expression.split_whitespace().count() == 5 =>
            {
                const INVALID: &str =
                    "That cron schedule is not valid. Use five fields: minute, hour, \
                    day, month and weekday, for example 0 9 * * 1-5.";
                Cron::from_str(expression)
                    .map_err(|_| INVALID)?
                    .find_next_occurrence(&now, false)
                    .map(Some)
                    .map_err(|_| INVALID.into())
            }
            Self::Event {
                topic,
                resource_ref,
                change_kinds,
            } if !topic.is_empty()
                && topic.len() <= 128
                && resource_ref.as_ref().is_none_or(|id| {
                    topic == APP_DATA_CHANGED_TOPIC && !id.is_empty() && id.len() <= 256
                })
                && change_kinds.as_ref().is_none_or(|kinds| {
                    topic == APP_DATA_CHANGED_TOPIC && !kinds.is_empty() && kinds.len() <= 5
                }) =>
            {
                Ok(None)
            }
            _ => Err("Invalid interval, UTC cron expression or event filter".into()),
        }
    }

    /// Whether a delivered event fires this trigger. A holder's own Run
    /// events never fire its routines, so a routine cannot trigger itself.
    pub fn accepts(&self, holder: &AppId, event: &AppEventEnvelope) -> bool {
        let Self::Event {
            resource_ref,
            change_kinds,
            ..
        } = self
        else {
            return false;
        };
        match event {
            AppEventEnvelope::AppDataChanged {
                resource_ref: changed,
                change_kind,
                ..
            } => {
                resource_ref.as_ref().is_none_or(|filter| filter == changed)
                    && change_kinds
                        .as_ref()
                        .is_none_or(|kinds| kinds.contains(change_kind))
            }
            AppEventEnvelope::RunEvent { actor, .. } => {
                actor != holder && *actor != notices::holder()
            }
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Budget {
    pub max_runs: usize,
    pub window_seconds: u32,
    pub max_concurrent: usize,
    pub max_children: u32,
    pub max_failures: u32,
}

impl RoutineSpec {
    pub fn validate(&self) -> Result<(), String> {
        let b = &self.budget;
        if self.name.trim().is_empty()
            || self.name.len() > 128
            || self.name.chars().any(char::is_control)
            || self
                .identity_id
                .as_ref()
                .is_some_and(|id| !id.as_str().starts_with("identity."))
            || self.data_scope == DataScope::AllResources
            || serde_json::to_vec(self).map_err(|e| e.to_string())?.len() > 65536
        {
            return Err(
                "Invalid routine name, identity, exact data scope or size (64 KiB maximum)".into(),
            );
        }
        if !(1..=1000).contains(&b.max_runs)
            || !(1..=604800).contains(&b.window_seconds)
            || !(1..=8).contains(&b.max_concurrent)
            || b.max_children > 100
            || !(1..=100).contains(&b.max_failures)
            || !(1..=604800).contains(&self.approval_ttl_seconds)
        {
            return Err("Invalid budget: 1–1000 runs, 1–8 concurrent, 0–100 children, 1–100 failures, 1–604800 seconds for window and approval".into());
        }
        if self.notify.as_ref().is_some_and(|n| n.events.is_empty()) {
            return Err("Choose what to be notified about, or turn notifications off".into());
        }
        self.trigger.next(Utc::now())?;
        Ok(())
    }

    pub fn holder(&self) -> AppId {
        self.identity_id.clone().unwrap_or_else(app_id)
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Entry {
    pub at: DateTime<Utc>,
    pub run_id: Option<RunId>,
    pub message: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Routine {
    pub id: String,
    pub spec: RoutineSpec,
    pub paused: bool,
    pub pause_reason: Option<String>,
    pub history: Vec<Entry>,
    pub next_at: Option<DateTime<Utc>>,
    pub active: BTreeSet<RunId>,
    pub(super) starts: Vec<DateTime<Utc>>,
    failures: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) notices: Vec<notices::Notice>,
}

impl Routine {
    pub fn new(spec: RoutineSpec) -> Result<Self, String> {
        Ok(Self {
            id: uuid::Uuid::new_v4().to_string(),
            next_at: spec.trigger.next(Utc::now())?,
            spec,
            paused: false,
            pause_reason: None,
            history: vec![],
            active: BTreeSet::new(),
            starts: vec![],
            failures: 0,
            notices: vec![],
        })
    }

    pub fn record(&mut self, run_id: Option<RunId>, message: &str) {
        self.history.insert(
            0,
            Entry {
                at: Utc::now(),
                run_id,
                message: message.into(),
            },
        );
        self.history.truncate(HISTORY_LIMIT);
    }

    pub fn pause(&mut self, reason: &str, run_id: Option<RunId>) {
        self.paused = true;
        self.pause_reason = Some(reason.into());
        self.record(run_id, reason);
    }

    /// Pause for one Run at most once, so a resume the owner chose since
    /// survives further restarts.
    pub fn pause_once(&mut self, reason: &str, run_id: &RunId) {
        let paused_before = self
            .history
            .iter()
            .any(|e| e.run_id.as_ref() == Some(run_id) && e.message == reason);
        if !paused_before {
            self.pause(reason, Some(run_id.clone()));
        }
    }

    pub fn redefine(&mut self, spec: RoutineSpec) -> Result<(), String> {
        if !self.active.is_empty() {
            return Err("A run is still open. Pause the routine, then edit it".into());
        }
        self.next_at = spec.trigger.next(Utc::now())?;
        // The stored runs must fit the new limit; the newest ones count.
        let excess = self.starts.len().saturating_sub(spec.budget.max_runs);
        self.starts.drain(..excess);
        self.spec = spec;
        self.failures = 0;
        self.record(None, "Edited");
        Ok(())
    }

    pub fn resume(&mut self) -> Result<(), String> {
        self.next_at = self.spec.trigger.next(Utc::now())?;
        self.paused = false;
        self.pause_reason = None;
        self.failures = 0;
        self.record(None, "Resumed");
        Ok(())
    }

    /// Reserve a slot. `false` means the trigger was valid but all slots were
    /// occupied; that is a normal scheduler outcome, not a routine failure.
    pub fn reserve(&mut self, now: DateTime<Utc>, manual: bool) -> Result<bool, String> {
        if self.paused {
            return Err("Resume this routine first".into());
        }
        let b = &self.spec.budget;
        let cutoff = now - chrono::Duration::seconds(i64::from(b.window_seconds));
        self.starts.retain(|at| *at > cutoff);
        if self.starts.len() >= b.max_runs {
            self.pause("Paused: rolling run budget exhausted", None);
        } else if self.active.len() >= b.max_concurrent {
            return Ok(false);
        } else {
            if !manual {
                self.next_at = self.spec.trigger.next(now)?;
            }
            self.starts.push(now);
        }
        Ok(true)
    }

    /// Close a Run without judging the provider: an unanswered approval or a
    /// step left over from a restart neither trips nor resets the breaker.
    pub fn settle(&mut self, run_id: &RunId, message: &str) {
        self.active.remove(run_id);
        self.record(Some(run_id.clone()), message);
    }

    pub fn finish(&mut self, run_id: &RunId, success: bool, child_limit: bool, message: &str) {
        self.active.remove(run_id);
        self.record(Some(run_id.clone()), message);
        self.failures = if success {
            0
        } else {
            self.failures.saturating_add(1)
        };
        if child_limit {
            self.pause("Paused: child invocation budget exhausted", None);
        } else if self.failures >= self.spec.budget.max_failures {
            self.pause("Paused: consecutive failure limit reached", None);
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u32,
    routines: Vec<Routine>,
}

pub(crate) struct Store {
    path: PathBuf,
    document: Document,
    frozen: bool,
}

impl Store {
    pub fn open(root: &Path) -> Result<Self, String> {
        let path = root.join("routines-v1.json");
        let document = load_json_document(&path, "routines")?.unwrap_or(Document {
            version: 1,
            routines: vec![],
        });
        if document.version != 1 || document.routines.len() > MAX_ROUTINES {
            return Err("Unsupported routines document or routine count".into());
        }
        let mut ids = BTreeSet::new();
        let mut runs = BTreeSet::new();
        for r in &document.routines {
            r.spec.validate()?;
            if uuid::Uuid::parse_str(&r.id).is_err()
                || !ids.insert(&r.id)
                || r.active.iter().any(|id| !runs.insert(id))
                || r.active.len() > r.spec.budget.max_concurrent
                || r.starts.len() > r.spec.budget.max_runs
                || r.history.len() > HISTORY_LIMIT
                || r.next_at.is_none() != matches!(r.spec.trigger, Trigger::Event { .. })
            {
                return Err("Inconsistent routine state".into());
            }
        }
        Ok(Self {
            path,
            document,
            frozen: false,
        })
    }

    pub fn all(&self) -> &[Routine] {
        &self.document.routines
    }

    pub fn get(&self, id: &str) -> Result<&Routine, String> {
        self.all()
            .iter()
            .find(|r| r.id == id)
            .ok_or_else(|| "Unknown routine".into())
    }

    pub fn add(&mut self, routine: Routine) -> Result<(), String> {
        if self.all().len() >= MAX_ROUTINES {
            return Err("Routine limit reached".into());
        }
        let mut candidate = self.document.clone();
        candidate.routines.push(routine);
        self.commit(candidate)
    }

    pub fn remove(&mut self, id: &str) -> Result<(), String> {
        let mut candidate = self.document.clone();
        candidate.routines.retain(|r| r.id != id);
        self.commit(candidate)
    }

    pub fn update(
        &mut self,
        id: &str,
        change: impl FnOnce(&mut Routine) -> Result<(), String>,
    ) -> Result<(), String> {
        let mut candidate = self.document.clone();
        let r = candidate
            .routines
            .iter_mut()
            .find(|r| r.id == id)
            .ok_or("Unknown routine")?;
        change(r)?;
        self.commit(candidate)
    }

    fn commit(&mut self, candidate: Document) -> Result<(), String> {
        if self.frozen {
            return Err("Routine state requires restart after a storage failure".into());
        }
        if let Err(error) = persist_json_document(
            &self.path,
            &candidate,
            "routines",
            standard_writer().as_ref(),
        ) {
            self.frozen = true;
            return Err(error.into_message());
        }
        self.document = candidate;
        Ok(())
    }
}
