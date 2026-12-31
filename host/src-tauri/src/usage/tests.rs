use super::*;

struct Directory(std::path::PathBuf);

impl Directory {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("usage-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn day(text: &str) -> NaiveDate {
    text.parse().unwrap()
}

fn record(on: &str, billing: Billing, tokens: Option<u64>, cost: Option<f64>) -> UsageRecord {
    UsageRecord {
        at: format!("{on}T12:00:00+00:00"),
        day: day(on),
        profile: "main".into(),
        model: "model".into(),
        billing,
        app: "chat".into(),
        run: format!("run-{on}"),
        outcome: Outcome::Completed,
        input: tokens,
        output: tokens.map(|_| 10),
        cache_read: tokens.map(|_| 5),
        cache_write: tokens.map(|_| 0),
        cost,
        first_text_ms: Some(100),
        total_ms: 1_000,
    }
}

#[test]
fn unknown_numbers_are_counted_as_missing_and_not_as_zero() {
    let store = UsageStore::in_memory();
    for record in [
        record("2026-05-03", Billing::PerUse, Some(100), Some(0.5)),
        record("2026-05-03", Billing::PerUse, Some(200), None),
        record("2026-05-03", Billing::PerUse, None, None),
    ] {
        store.add(&record).unwrap();
    }
    // A local model has no price that could be missing.
    let mut local = record("2026-05-03", Billing::Local, Some(7), None);
    local.outcome = Outcome::Cancelled;
    store.add(&local).unwrap();
    store
        .add(&record("2026-04-01", Billing::PerUse, Some(1), None))
        .unwrap();

    let rows = store.rows(day("2026-05-01"), day("2026-05-31")).unwrap();
    assert_eq!(rows.len(), 2);
    let local = &rows[0].sums;
    assert_eq!(
        (local.requests, local.not_completed, local.without_cost),
        (1, 1, 0)
    );
    let paid = &rows[1].sums;
    assert_eq!((paid.requests, paid.input, paid.output), (3, 300, 20));
    assert_eq!((paid.without_tokens, paid.without_cost), (1, 2));
    assert_eq!(paid.cost, 0.5);
}

#[test]
fn a_budget_covers_its_period_and_stops_only_if_it_should() {
    let store = UsageStore::in_memory();
    let today = day("2026-05-20");
    let budget = |stops| UsageBudget {
        period: BudgetPeriod::Month,
        unit: BudgetUnit::Dollars,
        amount: 1.0,
        stops,
    };
    store.set_budget("main", Some(budget(true))).unwrap();
    store
        .add(&record("2026-04-30", Billing::PerUse, Some(1), Some(9.0)))
        .unwrap();
    store
        .add(&record("2026-05-01", Billing::PerUse, Some(1), Some(0.6)))
        .unwrap();
    store
        .add(&record("2026-05-02", Billing::PerUse, Some(1), None))
        .unwrap();
    let view = store.budget("main", today).unwrap().unwrap();
    assert_eq!((view.used, view.uncounted), (0.6, 1));
    store.require_budget("main", today).unwrap();
    store.require_budget("other", today).unwrap();

    store
        .add(&record("2026-05-20", Billing::PerUse, Some(1), Some(0.5)))
        .unwrap();
    assert!(store
        .require_budget("main", today)
        .unwrap_err()
        .starts_with(USED_UP));
    store.set_budget("main", Some(budget(false))).unwrap();
    store.require_budget("main", today).unwrap();

    store.set_budget("main", Some(budget(true))).unwrap();
    store.allow_over_budget("main", today).unwrap();
    store.require_budget("main", today).unwrap();
    // The permission ends with the month, not with the day.
    store.require_budget("main", day("2026-05-31")).unwrap();
    store
        .add(&record("2026-06-01", Billing::PerUse, Some(1), Some(2.0)))
        .unwrap();
    assert!(store.require_budget("main", day("2026-06-02")).is_err());

    store.set_budget("main", None).unwrap();
    store.require_budget("main", day("2026-06-02")).unwrap();
    assert!(store.allow_over_budget("main", today).is_err());
    assert!(store
        .set_budget(
            "main",
            Some(UsageBudget {
                amount: 0.0,
                ..budget(true)
            })
        )
        .is_err());
}

#[test]
fn tokens_can_be_budgeted_per_day() {
    let store = UsageStore::in_memory();
    let budget = UsageBudget {
        period: BudgetPeriod::Day,
        unit: BudgetUnit::Tokens,
        amount: 100.0,
        stops: true,
    };
    store.set_budget("main", Some(budget)).unwrap();
    store
        .add(&record("2026-05-20", Billing::Local, Some(95), None))
        .unwrap();
    assert!(store.require_budget("main", day("2026-05-20")).is_err());
    store.require_budget("main", day("2026-05-21")).unwrap();
}

#[test]
fn a_conversation_has_the_requests_below_its_runs() {
    let store = UsageStore::in_memory();
    store
        .add(&record("2026-05-01", Billing::Local, Some(10), None))
        .unwrap();
    store
        .add(&record("2026-05-02", Billing::Local, Some(20), None))
        .unwrap();
    store.link_thread("root", "thread");
    assert_eq!(store.of_thread("thread").unwrap().requests, 0);
    store
        .set_roots(|run| match run {
            "run-2026-05-01" => "root".into(),
            _ => "elsewhere".into(),
        })
        .unwrap();
    assert_eq!(store.of_thread("thread").unwrap().input, 10);
    store.unlink_thread("thread");
    assert_eq!(store.of_thread("thread").unwrap().requests, 0);
}

#[test]
fn a_portable_archive_carries_records_and_budgets() {
    let source = Directory::new();
    let target = Directory::new();
    assert!(UsageStore::read_portable(&source.0).unwrap().is_none());
    let store = UsageStore::open(&source.0).unwrap();
    store
        .add(&record("2026-05-01", Billing::PerUse, Some(10), None))
        .unwrap();
    store.set_roots(|_| "root".into()).unwrap();
    store.link_thread("root", "thread");
    let budget = UsageBudget {
        period: BudgetPeriod::Day,
        unit: BudgetUnit::Tokens,
        amount: 5.0,
        stops: true,
    };
    store.set_budget("main", Some(budget)).unwrap();
    store.allow_over_budget("main", day("2026-05-01")).unwrap();

    let bytes = UsageStore::read_portable(&source.0).unwrap().unwrap();
    std::fs::write(target.0.join(PORTABLE), bytes).unwrap();
    UsageStore::validate_persisted(&target.0).unwrap();
    let imported = UsageStore::open(&target.0).unwrap();
    assert!(!target.0.join(PORTABLE).exists());
    assert_eq!(imported.of_thread("thread").unwrap().requests, 1);
    let today = day("2026-05-01");
    assert_eq!(imported.budgets(today), store.budgets(today));
    drop(imported);
    UsageStore::validate_persisted(&target.0).unwrap();
    assert_eq!(
        UsageStore::open(&target.0)
            .unwrap()
            .records(today, today)
            .unwrap(),
        store.records(today, today).unwrap()
    );
}

#[test]
fn a_host_killed_during_a_write_starts_again() {
    let running = Directory::new();
    let store = UsageStore::open(&running.0).unwrap();
    store
        .add(&record("2026-07-01", Billing::PerUse, Some(100), Some(0.5)))
        .unwrap();
    // SQLite starts to change the database only when a write outgrows its cache.
    let long_write = "PRAGMA cache_size=1; BEGIN; DELETE FROM requests;
        WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 5000)
        INSERT INTO thread_runs SELECT i, i FROM n;";
    let killed = Directory::new();
    {
        let connection = store.lock().unwrap();
        connection.execute_batch(long_write).unwrap();
        // The files as they are in the middle of the write.
        for file in [DATABASE.to_string(), format!("{DATABASE}-journal")] {
            std::fs::copy(running.0.join(&file), killed.0.join(&file)).unwrap();
        }
        connection.execute_batch("ROLLBACK;").unwrap();
    }

    UsageStore::validate_persisted(&killed.0).unwrap();

    let store = UsageStore::open(&killed.0).unwrap();
    let kept: i64 = store
        .lock()
        .unwrap()
        .query_row("SELECT count(*) FROM requests", [], |row| row.get(0))
        .unwrap();
    assert_eq!(kept, 1);
}

#[test]
fn a_newer_database_is_refused_and_left_alone() {
    let root = Directory::new();
    Connection::open(root.0.join(DATABASE))
        .unwrap()
        .execute_batch("PRAGMA user_version = 2;")
        .unwrap();
    assert!(UsageStore::validate_persisted(&root.0).is_err());
    assert!(UsageStore::open(&root.0).is_err());
}

#[test]
fn ranges_end_today() {
    let today = day("2026-03-15");
    for (range, from) in [
        (UsageRange::Today, "2026-03-15"),
        (UsageRange::Week, "2026-03-09"),
        (UsageRange::Month, "2026-02-14"),
        (UsageRange::ThisMonth, "2026-03-01"),
        (UsageRange::Year, "2025-04-01"),
    ] {
        assert_eq!(range.from(today), day(from));
    }
}

#[test]
fn the_export_leaves_unknown_numbers_empty_and_runs_no_formula() {
    let mut odd = record("2026-05-01", Billing::PerUse, None, None);
    odd.model = "=HYPERLINK(\"x\",1)".into();
    let text = csv(&[
        odd,
        record("2026-05-02", Billing::PerUse, Some(3), Some(0.25)),
    ]);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], CSV_COLUMNS);
    assert!(lines[1].contains("\"'=HYPERLINK(\"\"x\"\",1)\""));
    assert!(lines[1].ends_with(",completed,,,,,,100,1000"));
    assert!(lines[2].ends_with(",completed,3,10,5,0,0.250000,100,1000"));
}
