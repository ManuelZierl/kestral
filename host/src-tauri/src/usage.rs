//! What model requests used, and the budgets the owner set for it.
//!
//! The LLM Provider adds one record per request, whoever asked. A record never
//! holds text. A number the provider did not report stays unknown; it is never
//! counted as zero.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use app_host_kernel::ids::RunId;
use app_host_kernel::Kernel;
use chrono::{DateTime, Datelike, Days, Local, Months, NaiveDate};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::config::{ConnectorKind, LlmEgressZone};

const DATABASE: &str = "usage-v1.sqlite3";
/// The same records in a portable archive.
pub(crate) const PORTABLE: &str = "usage-v1.json";
const VERSION: i64 = 1;
const TABLES: &str = "
CREATE TABLE requests (
    id INTEGER PRIMARY KEY,
    at TEXT NOT NULL,
    day TEXT NOT NULL,
    profile TEXT NOT NULL,
    model TEXT NOT NULL,
    billing TEXT NOT NULL,
    app TEXT NOT NULL,
    run TEXT NOT NULL,
    root TEXT,
    outcome TEXT NOT NULL,
    input INTEGER,
    output INTEGER,
    cache_read INTEGER,
    cache_write INTEGER,
    cost REAL,
    first_text_ms INTEGER,
    total_ms INTEGER NOT NULL
) STRICT;
CREATE INDEX requests_by_day ON requests (day, profile);
CREATE INDEX requests_by_root ON requests (root);
CREATE INDEX requests_without_root ON requests (run) WHERE root IS NULL;
CREATE TABLE budgets (
    profile TEXT PRIMARY KEY,
    period TEXT NOT NULL,
    unit TEXT NOT NULL,
    amount REAL NOT NULL,
    stops INTEGER NOT NULL,
    allowed_from TEXT
) STRICT;
CREATE TABLE thread_runs (run TEXT PRIMARY KEY, thread TEXT NOT NULL) STRICT;
PRAGMA user_version = 1;";

/// Who pays for a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, PartialOrd, Ord)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Billing {
    /// The provider charges for each request.
    PerUse,
    /// The request counts against a subscription with limits of its own.
    Subscription,
    /// The model runs on this computer or in its network.
    Local,
}

impl Billing {
    pub(crate) fn of(kind: ConnectorKind, zone: LlmEgressZone) -> Self {
        match (kind, zone) {
            (
                ConnectorKind::AnthropicOauth
                | ConnectorKind::OpenaiCodex
                | ConnectorKind::GithubCopilot,
                _,
            ) => Self::Subscription,
            (_, LlmEgressZone::Local) => Self::Local,
            (_, LlmEgressZone::Cloud) => Self::PerUse,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Outcome {
    Completed,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct UsageRecord {
    pub(crate) at: String,
    /// In the time zone of the host at that time.
    pub(crate) day: NaiveDate,
    pub(crate) profile: String,
    pub(crate) model: String,
    pub(crate) billing: Billing,
    pub(crate) app: String,
    pub(crate) run: String,
    pub(crate) outcome: Outcome,
    /// All tokens sent, with those read from and written to a cache.
    pub(crate) input: Option<u64>,
    pub(crate) output: Option<u64>,
    pub(crate) cache_read: Option<u64>,
    pub(crate) cache_write: Option<u64>,
    /// US dollars, calculated from a price list. Only for `PerUse`.
    pub(crate) cost: Option<f64>,
    pub(crate) first_text_ms: Option<u64>,
    pub(crate) total_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum BudgetPeriod {
    Day,
    Month,
}

impl BudgetPeriod {
    fn start(self, today: NaiveDate) -> NaiveDate {
        match self {
            Self::Day => today,
            Self::Month => today.with_day(1).expect("every month has a first day"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum BudgetUnit {
    Dollars,
    Tokens,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct UsageBudget {
    pub(crate) period: BudgetPeriod,
    pub(crate) unit: BudgetUnit,
    pub(crate) amount: f64,
    /// Refuse requests once it is used up, rather than only warn.
    pub(crate) stops: bool,
}

/// A budget and how much of it is gone.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct UsageBudgetView {
    pub(crate) profile: String,
    pub(crate) budget: UsageBudget,
    pub(crate) used: f64,
    /// Requests in this period whose size or price nobody reported.
    pub(crate) uncounted: u64,
    /// The owner lets requests through for the rest of the period.
    pub(crate) allowed: bool,
}

impl UsageBudgetView {
    fn used_up(&self) -> bool {
        self.used >= self.budget.amount
    }
}

/// Requests of one day, app and model.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct UsageRow {
    pub(crate) day: NaiveDate,
    pub(crate) profile: String,
    pub(crate) model: String,
    pub(crate) billing: Billing,
    pub(crate) app: String,
    #[serde(flatten)]
    pub(crate) sums: UsageSums,
}

/// Sums over the numbers that are known, and how many requests lack them.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub(crate) struct UsageSums {
    pub(crate) requests: u64,
    pub(crate) not_completed: u64,
    pub(crate) input: u64,
    pub(crate) output: u64,
    pub(crate) cache_read: u64,
    pub(crate) cache_write: u64,
    pub(crate) cost: f64,
    pub(crate) without_tokens: u64,
    /// Requests charged per use whose price is unknown.
    pub(crate) without_cost: u64,
    pub(crate) total_ms: u64,
}

const SUMS: &str = "COUNT(*), SUM(outcome != 'completed'), COALESCE(SUM(input), 0),
    COALESCE(SUM(output), 0), COALESCE(SUM(cache_read), 0), COALESCE(SUM(cache_write), 0),
    COALESCE(SUM(cost), 0.0), SUM(input IS NULL), SUM(billing = 'per-use' AND cost IS NULL),
    SUM(total_ms)";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PortableUsage {
    version: i64,
    requests: Vec<PortableRequest>,
    budgets: BTreeMap<String, PortableBudget>,
    thread_runs: BTreeMap<String, String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PortableRequest {
    record: UsageRecord,
    root: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PortableBudget {
    budget: UsageBudget,
    allowed_from: Option<NaiveDate>,
}

pub(crate) struct UsageStore(Mutex<Connection>);

impl UsageStore {
    pub(crate) fn open(root: &Path) -> Result<Self, String> {
        let path = root.join(DATABASE);
        let portable = root.join(PORTABLE);
        if !path.exists() && portable.exists() {
            let imported = read_portable(&portable)?;
            let staged = root.join(format!("{DATABASE}.tmp"));
            if staged.exists() {
                std::fs::remove_file(&staged).map_err(error)?;
            }
            let store = Self::from_connection(Connection::open(&staged).map_err(error)?)?;
            store.fill(imported)?;
            drop(store);
            std::fs::rename(&staged, &path).map_err(error)?;
        }
        if portable.exists() {
            std::fs::remove_file(&portable).map_err(error)?;
        }
        Self::from_connection(Connection::open(&path).map_err(error)?)
            .map_err(|cause| format!("{}: {cause}", path.display()))
    }

    #[cfg(test)]
    pub(crate) fn in_memory() -> Self {
        Self::from_connection(Connection::open_in_memory().unwrap()).unwrap()
    }

    fn from_connection(connection: Connection) -> Result<Self, String> {
        connection
            .execute_batch("PRAGMA trusted_schema=OFF; PRAGMA secure_delete=ON;")
            .map_err(error)?;
        let version: i64 = connection
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(error)?;
        match version {
            0 => connection
                .execute_batch(&format!("BEGIN;{TABLES}COMMIT;"))
                .map_err(error)?,
            VERSION => {}
            other => return Err(format!("unsupported usage version {other}")),
        }
        Ok(Self(Mutex::new(connection)))
    }

    /// Check the files of a profile. Only SQLite may change the database, to undo
    /// a write that the host did not finish. A read-only connection cannot do that
    /// and fails.
    pub(crate) fn validate_persisted(root: &Path) -> Result<(), String> {
        let portable = root.join(PORTABLE);
        if portable.exists() {
            read_portable(&portable)?;
        }
        let path = root.join(DATABASE);
        if !path.exists() {
            return Ok(());
        }
        let version: i64 =
            Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)
                .and_then(|connection| {
                    connection.query_row("PRAGMA user_version", [], |row| row.get(0))
                })
                .map_err(|cause| format!("{}: {cause}", path.display()))?;
        if !(0..=VERSION).contains(&version) {
            return Err(format!("unsupported usage version {version}"));
        }
        Ok(())
    }

    fn lock(&self) -> Result<MutexGuard<'_, Connection>, String> {
        self.0.lock().map_err(|_| "usage lock poisoned".to_string())
    }

    pub(crate) fn add(&self, record: &UsageRecord) -> Result<(), String> {
        insert(&*self.lock()?, record, None)
    }

    /// Remember that the requests below this Run belong to a conversation.
    pub(crate) fn link_thread(&self, run: &str, thread: &str) {
        let linked = self.lock().and_then(|connection| {
            connection
                .execute(
                    "INSERT OR REPLACE INTO thread_runs (run, thread) VALUES (?1, ?2)",
                    params![run, thread],
                )
                .map_err(error)
        });
        if let Err(error) = linked {
            eprintln!("could not count usage for a chat: {error}");
        }
    }

    /// Records of a deleted conversation stay, but no longer say where from.
    pub(crate) fn unlink_thread(&self, thread: &str) {
        let unlinked = self.lock().and_then(|connection| {
            connection
                .execute("DELETE FROM thread_runs WHERE thread = ?1", [thread])
                .map_err(error)
        });
        if let Err(error) = unlinked {
            eprintln!("could not detach usage from a deleted chat: {error}");
        }
    }

    /// Look up the topmost ancestor of new records, which the request itself
    /// does not know. A Run the ledger lost is its own.
    pub(crate) fn find_roots(&self, kernel: &Kernel) -> Result<(), String> {
        self.set_roots(|run| {
            kernel
                .run_lineage(&RunId::new(run))
                .ok()
                .and_then(|lineage| lineage.last().map(ToString::to_string))
                .unwrap_or_else(|| run.to_owned())
        })
    }

    fn set_roots(&self, root: impl Fn(&str) -> String) -> Result<(), String> {
        let mut connection = self.lock()?;
        let runs: Vec<String> = collect(
            &connection,
            "SELECT DISTINCT run FROM requests WHERE root IS NULL",
            [],
            |row| row.get(0),
        )?;
        if runs.is_empty() {
            return Ok(());
        }
        let changes = connection.transaction().map_err(error)?;
        for run in runs {
            changes
                .execute(
                    "UPDATE requests SET root = ?2 WHERE run = ?1 AND root IS NULL",
                    params![run, root(&run)],
                )
                .map_err(error)?;
        }
        changes.commit().map_err(error)
    }

    pub(crate) fn of_thread(&self, thread: &str) -> Result<UsageSums, String> {
        self.lock()?
            .query_row(
                &format!("SELECT {SUMS} FROM requests JOIN thread_runs ON root = thread_runs.run WHERE thread = ?1 HAVING COUNT(*) > 0"),
                [thread],
                |row| sums(row, 0),
            )
            .optional()
            .map_err(error)
            .map(Option::unwrap_or_default)
    }

    pub(crate) fn rows(&self, from: NaiveDate, to: NaiveDate) -> Result<Vec<UsageRow>, String> {
        collect(
            &*self.lock()?,
            &format!("SELECT day, profile, model, billing, app, {SUMS} FROM requests WHERE day BETWEEN ?1 AND ?2 GROUP BY day, profile, model, billing, app ORDER BY day, profile, model, app"),
            params![from.to_string(), to.to_string()],
            |row| {
                Ok(UsageRow {
                    day: word(row, 0)?,
                    profile: row.get(1)?,
                    model: row.get(2)?,
                    billing: word(row, 3)?,
                    app: row.get(4)?,
                    sums: sums(row, 5)?,
                })
            },
        )
    }

    pub(crate) fn records(
        &self,
        from: NaiveDate,
        to: NaiveDate,
    ) -> Result<Vec<UsageRecord>, String> {
        collect(
            &*self.lock()?,
            &format!("SELECT {RECORD} FROM requests WHERE day BETWEEN ?1 AND ?2 ORDER BY id"),
            params![from.to_string(), to.to_string()],
            read_record,
        )
    }

    /// Delete all records. Budgets stay and count from zero.
    pub(crate) fn clear(&self) -> Result<(), String> {
        self.lock()?
            .execute_batch("BEGIN; DELETE FROM requests; DELETE FROM thread_runs; COMMIT;")
            .map_err(error)
    }

    pub(crate) fn set_budget(
        &self,
        profile: &str,
        budget: Option<UsageBudget>,
    ) -> Result<(), String> {
        let connection = self.lock()?;
        match budget {
            None => connection.execute("DELETE FROM budgets WHERE profile = ?1", [profile]),
            Some(budget) => {
                if !budget.amount.is_finite() || budget.amount <= 0.0 {
                    return Err("The budget must be greater than zero.".into());
                }
                put_budget(&connection, profile, &budget, None)
            }
        }
        .map_err(error)?;
        Ok(())
    }

    /// Let requests through although the budget is used up, until a new period.
    pub(crate) fn allow_over_budget(&self, profile: &str, today: NaiveDate) -> Result<(), String> {
        let changed = self
            .lock()?
            .execute(
                "UPDATE budgets SET allowed_from = ?2 WHERE profile = ?1",
                params![profile, today.to_string()],
            )
            .map_err(error)?;
        if changed == 0 {
            return Err("This profile has no budget.".into());
        }
        Ok(())
    }

    pub(crate) fn budgets(&self, today: NaiveDate) -> Result<Vec<UsageBudgetView>, String> {
        let connection = self.lock()?;
        let stored = collect(
            &connection,
            "SELECT profile, period, unit, amount, stops, allowed_from FROM budgets ORDER BY profile",
            [],
            read_budget,
        )?;
        stored
            .into_iter()
            .map(|(profile, budget, allowed_from)| {
                let start = budget.period.start(today);
                let (counted, unknown) = match budget.unit {
                    BudgetUnit::Dollars => ("SUM(cost)", "SUM(cost IS NULL)"),
                    BudgetUnit::Tokens => ("SUM(CAST(input + output AS REAL))", "SUM(input IS NULL OR output IS NULL)"),
                };
                let (used, uncounted) = connection
                    .query_row(
                        &format!("SELECT COALESCE({counted}, 0.0), COALESCE({unknown}, 0) FROM requests WHERE profile = ?1 AND day >= ?2"),
                        params![profile, start.to_string()],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .map_err(error)?;
                Ok(UsageBudgetView {
                    profile,
                    budget,
                    used,
                    uncounted,
                    allowed: allowed_from.is_some_and(|from| from >= start),
                })
            })
            .collect()
    }

    pub(crate) fn budget(
        &self,
        profile: &str,
        today: NaiveDate,
    ) -> Result<Option<UsageBudgetView>, String> {
        Ok(self
            .budgets(today)?
            .into_iter()
            .find(|budget| budget.profile == profile))
    }

    /// Refuse the next request of a profile whose budget is used up.
    pub(crate) fn require_budget(&self, profile: &str, today: NaiveDate) -> Result<(), String> {
        match self.budget(profile, today)? {
            Some(view) if view.budget.stops && view.used_up() && !view.allowed => {
                Err(format!("{USED_UP}: {profile}"))
            }
            _ => Ok(()),
        }
    }

    /// Everything, for a portable archive.
    pub(crate) fn read_portable(root: &Path) -> Result<Option<Vec<u8>>, String> {
        if !root.join(DATABASE).exists() {
            return Ok(None);
        }
        let store = Self::open(root)?;
        let connection = store.lock()?;
        let requests = collect(
            &connection,
            &format!("SELECT {RECORD}, root FROM requests ORDER BY id"),
            [],
            |row| {
                Ok(PortableRequest {
                    record: read_record(row)?,
                    root: row.get(15)?,
                })
            },
        )?;
        let budgets = collect(
            &connection,
            "SELECT profile, period, unit, amount, stops, allowed_from FROM budgets",
            [],
            read_budget,
        )?;
        let thread_runs = collect(
            &connection,
            "SELECT run, thread FROM thread_runs",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        serde_json::to_vec(&PortableUsage {
            version: VERSION,
            requests,
            budgets: budgets
                .into_iter()
                .map(|(profile, budget, allowed_from)| {
                    (
                        profile,
                        PortableBudget {
                            budget,
                            allowed_from,
                        },
                    )
                })
                .collect(),
            thread_runs: thread_runs.into_iter().collect(),
        })
        .map(Some)
        .map_err(error)
    }

    fn fill(&self, usage: PortableUsage) -> Result<(), String> {
        let mut connection = self.lock()?;
        let changes = connection.transaction().map_err(error)?;
        for request in &usage.requests {
            insert(&changes, &request.record, request.root.as_deref())?;
        }
        for (profile, stored) in &usage.budgets {
            put_budget(&changes, profile, &stored.budget, stored.allowed_from).map_err(error)?;
        }
        for (run, thread) in &usage.thread_runs {
            changes
                .execute(
                    "INSERT INTO thread_runs (run, thread) VALUES (?1, ?2)",
                    params![run, thread],
                )
                .map_err(error)?;
        }
        changes.commit().map_err(error)
    }
}

/// A stretch of days that ends today.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum UsageRange {
    Today,
    Week,
    Month,
    ThisMonth,
    Year,
}

impl UsageRange {
    fn from(self, today: NaiveDate) -> NaiveDate {
        match self {
            Self::Today => today,
            Self::Week => today - Days::new(6),
            Self::Month => today - Days::new(29),
            Self::ThisMonth => BudgetPeriod::Month.start(today),
            Self::Year => BudgetPeriod::Month.start(today) - Months::new(11),
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct UsageProfile {
    pub(crate) id: String,
    pub(crate) billing: Billing,
}

#[derive(Debug, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct UsageReport {
    pub(crate) from: NaiveDate,
    pub(crate) to: NaiveDate,
    pub(crate) rows: Vec<UsageRow>,
    /// Every configured model provider.
    pub(crate) profiles: Vec<UsageProfile>,
    pub(crate) budgets: Vec<UsageBudgetView>,
}

pub(crate) fn report(
    store: &UsageStore,
    profiles: Vec<UsageProfile>,
    range: UsageRange,
    today: NaiveDate,
) -> Result<UsageReport, String> {
    let from = range.from(today);
    Ok(UsageReport {
        from,
        to: today,
        rows: store.rows(from, today)?,
        profiles,
        budgets: store.budgets(today)?,
    })
}

const CSV_COLUMNS: &str = "time,profile,model,billing,app,run,outcome,tokens_sent,tokens_received,tokens_read_from_cache,tokens_written_to_cache,estimated_cost_usd,first_text_ms,total_ms";

/// One line per request. An empty field is an unknown number.
pub(crate) fn csv(records: &[UsageRecord]) -> String {
    let number = |value: Option<u64>| value.map(|value| value.to_string()).unwrap_or_default();
    let mut lines = vec![CSV_COLUMNS.to_owned()];
    lines.extend(records.iter().map(|record| {
        [
            record.at.clone(),
            csv_text(&record.profile),
            csv_text(&record.model),
            name(&record.billing),
            csv_text(&record.app),
            record.run.clone(),
            name(&record.outcome),
            number(record.input),
            number(record.output),
            number(record.cache_read),
            number(record.cache_write),
            record
                .cost
                .map(|cost| format!("{cost:.6}"))
                .unwrap_or_default(),
            number(record.first_text_ms),
            record.total_ms.to_string(),
        ]
        .join(",")
    }));
    lines.join("\r\n") + "\r\n"
}

/// Quoted if it must be, and never read as a formula by a spreadsheet.
fn csv_text(text: &str) -> String {
    let safe = if text.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{text}")
    } else {
        text.to_owned()
    };
    if safe.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", safe.replace('"', "\"\""))
    } else {
        safe
    }
}

/// How the refusal of a used-up budget starts.
pub(crate) const USED_UP: &str = "usage_budget_reached";

pub(crate) fn now() -> (String, NaiveDate) {
    let now: DateTime<Local> = Local::now();
    (now.to_utc().to_rfc3339(), now.date_naive())
}

const RECORD: &str = "at, day, profile, model, billing, app, run, outcome, input, output, cache_read, cache_write, cost, first_text_ms, total_ms";

fn insert(connection: &Connection, record: &UsageRecord, root: Option<&str>) -> Result<(), String> {
    connection
        .execute(
            &format!("INSERT INTO requests ({RECORD}, root) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)"),
            params![
                record.at,
                record.day.to_string(),
                record.profile,
                record.model,
                name(&record.billing),
                record.app,
                record.run,
                name(&record.outcome),
                record.input,
                record.output,
                record.cache_read,
                record.cache_write,
                record.cost,
                record.first_text_ms,
                record.total_ms,
                root,
            ],
        )
        .map_err(error)?;
    Ok(())
}

fn read_record(row: &rusqlite::Row<'_>) -> rusqlite::Result<UsageRecord> {
    Ok(UsageRecord {
        at: row.get(0)?,
        day: word(row, 1)?,
        profile: row.get(2)?,
        model: row.get(3)?,
        billing: word(row, 4)?,
        app: row.get(5)?,
        run: row.get(6)?,
        outcome: word(row, 7)?,
        input: row.get(8)?,
        output: row.get(9)?,
        cache_read: row.get(10)?,
        cache_write: row.get(11)?,
        cost: row.get(12)?,
        first_text_ms: row.get(13)?,
        total_ms: row.get(14)?,
    })
}

fn put_budget(
    connection: &Connection,
    profile: &str,
    budget: &UsageBudget,
    allowed_from: Option<NaiveDate>,
) -> rusqlite::Result<usize> {
    connection.execute(
        "INSERT OR REPLACE INTO budgets (profile, period, unit, amount, stops, allowed_from) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            profile,
            name(&budget.period),
            name(&budget.unit),
            budget.amount,
            budget.stops,
            allowed_from.map(|day| day.to_string()),
        ],
    )
}

fn read_budget(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<(String, UsageBudget, Option<NaiveDate>)> {
    let allowed_from: Option<String> = row.get(5)?;
    Ok((
        row.get(0)?,
        UsageBudget {
            period: word(row, 1)?,
            unit: word(row, 2)?,
            amount: row.get(3)?,
            stops: row.get(4)?,
        },
        allowed_from.map(|_| word(row, 5)).transpose()?,
    ))
}

fn sums(row: &rusqlite::Row<'_>, at: usize) -> rusqlite::Result<UsageSums> {
    Ok(UsageSums {
        requests: row.get(at)?,
        not_completed: row.get(at + 1)?,
        input: row.get(at + 2)?,
        output: row.get(at + 3)?,
        cache_read: row.get(at + 4)?,
        cache_write: row.get(at + 5)?,
        cost: row.get(at + 6)?,
        without_tokens: row.get(at + 7)?,
        without_cost: row.get(at + 8)?,
        total_ms: row.get(at + 9)?,
    })
}

fn collect<T>(
    connection: &Connection,
    query: &str,
    parameters: impl rusqlite::Params,
    read: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
) -> Result<Vec<T>, String> {
    connection
        .prepare(query)
        .and_then(|mut query| query.query_map(parameters, read)?.collect())
        .map_err(error)
}

/// The name a value has in JSON, which is also how it is stored.
fn name<T: Serialize>(value: &T) -> String {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(name)) => name,
        _ => unreachable!("only plain names are stored this way"),
    }
}

fn word<T: serde::de::DeserializeOwned>(
    row: &rusqlite::Row<'_>,
    column: usize,
) -> rusqlite::Result<T> {
    let text: String = row.get(column)?;
    serde_json::from_value(text.into()).map_err(|cause| {
        rusqlite::Error::FromSqlConversionFailure(
            column,
            rusqlite::types::Type::Text,
            Box::new(cause),
        )
    })
}

fn read_portable(path: &PathBuf) -> Result<PortableUsage, String> {
    let usage: PortableUsage = std::fs::read(path)
        .map_err(error)
        .and_then(|bytes| serde_json::from_slice(&bytes).map_err(error))
        .map_err(|cause| format!("{}: {cause}", path.display()))?;
    if usage.version != VERSION {
        return Err(format!("unsupported usage version {}", usage.version));
    }
    Ok(usage)
}

fn error(cause: impl std::fmt::Display) -> String {
    cause.to_string()
}

#[cfg(test)]
mod tests;
