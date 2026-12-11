use std::fs;
use std::path::Path;

use rusqlite::Connection;
use tinyobserve_telemetry::{AnyValue, Number, PointValue, Temporality};

use super::*;
use crate::NANOS_PER_DAY as DAY;
use crate::tests::{INLINE_METRICS_SCHEMA, ROWID_METRICS_SCHEMA, histogram_point, temp_dir};

fn resource() -> Arc<[KeyValue]> {
    Arc::from(vec![KeyValue {
        key: "service.name".into(),
        value: Some(AnyValue::String("svc".into())),
    }])
}

fn log(time: u64) -> LogRecord {
    LogRecord {
        time_unix_nano: time,
        observed_time_unix_nano: time + 1,
        severity_number: 9,
        severity_text: "INFO".into(),
        body: Some(AnyValue::String(format!("msg {time}"))),
        attributes: Vec::new(),
        resource_attributes: resource(),
        scope_name: "scope".into(),
        scope_version: "1.0".into(),
        trace_id: vec![1; 16],
        span_id: vec![2; 8],
        flags: 1,
    }
}

fn two_day_logs() -> Vec<LogRecord> {
    [10, 20, 30, 2 * DAY + 10, 2 * DAY + 20, 2 * DAY + 30]
        .into_iter()
        .map(log)
        .collect()
}

fn point(time: u64) -> Point {
    Point {
        name: "m".into(),
        unit: "1".into(),
        resource_attributes: resource(),
        attributes: Vec::new(),
        start_time_unix_nano: time - 1,
        time_unix_nano: time,
        flags: 0,
        value: PointValue::Gauge(Number::Int(3)),
    }
}

fn two_day_points() -> Vec<Point> {
    [10, 20, 2 * DAY + 10, 2 * DAY + 20]
        .into_iter()
        .map(point)
        .collect()
}

fn day_conn(store: &SqliteStore, signal: Signal, at: u64) -> Connection {
    Connection::open(store.path(signal, &day(at))).unwrap()
}

fn count(conn: &Connection, table: &str) -> i64 {
    conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
        row.get(0)
    })
    .unwrap()
}

fn fail_inserts(conn: &Connection, table: &str) {
    conn.execute_batch(&format!(
        "CREATE TRIGGER fail BEFORE INSERT ON {table} BEGIN SELECT RAISE(ABORT, 'injected'); END"
    ))
    .unwrap();
}

fn allow_inserts(conn: &Connection) {
    conn.execute_batch("DROP TRIGGER fail").unwrap();
}

fn failed_logs_store(dir: &Path, records: &[LogRecord]) -> SqliteStore {
    let mut store = SqliteStore::open(dir).unwrap();
    store.ensure_open(Signal::Logs, &day(2 * DAY)).unwrap();
    let blocker = day_conn(&store, Signal::Logs, 2 * DAY);
    fail_inserts(&blocker, "logs");
    assert!(store.append(records).is_err());
    assert_eq!(count(&day_conn(&store, Signal::Logs, 0), "logs"), 3);
    assert_eq!(count(&blocker, "logs"), 0);
    allow_inserts(&blocker);
    store
}

#[test]
fn a_retried_multi_day_batch_stores_each_log_once() {
    let dir = temp_dir("write_retry_logs");
    let records = two_day_logs();
    let mut store = failed_logs_store(&dir, &records);

    store.append(&records).unwrap();
    assert_eq!(store.scan(0..3 * DAY).unwrap(), records);

    store.append(&records).unwrap();
    assert_eq!(store.scan(0..3 * DAY).unwrap(), records);
}

#[test]
fn a_retry_after_a_reopen_stores_each_log_once() {
    let dir = temp_dir("write_retry_logs_reopen");
    let records = two_day_logs();
    drop(failed_logs_store(&dir, &records));

    let mut store = SqliteStore::open(&dir).unwrap();
    store.append(&records).unwrap();
    assert_eq!(store.scan(0..3 * DAY).unwrap(), records);
}

#[test]
fn a_retried_multi_day_metrics_batch_stores_each_point_and_series_once() {
    let dir = temp_dir("write_retry_metrics");
    let points = two_day_points();
    let mut store = SqliteStore::open(&dir).unwrap();
    store.ensure_open(Signal::Metrics, &day(2 * DAY)).unwrap();
    let blocker = day_conn(&store, Signal::Metrics, 2 * DAY);
    fail_inserts(&blocker, "points");
    assert!(store.append_metrics(&points).is_err());
    assert_eq!(count(&blocker, "series"), 0);
    allow_inserts(&blocker);

    store.append_metrics(&points).unwrap();
    store.append_metrics(&points).unwrap();
    assert_eq!(store.scan_metrics(0..3 * DAY).unwrap(), points);
    for at in [0, 2 * DAY] {
        let conn = day_conn(&store, Signal::Metrics, at);
        assert_eq!(count(&conn, "series"), 1);
        assert_eq!(count(&conn, "points"), 2);
    }
}

#[test]
fn a_day_file_from_before_the_key_table_is_deduplicated() {
    let dir = temp_dir("write_retry_legacy");
    fs::create_dir_all(dir.join("logs")).unwrap();
    let path = dir.join("logs/1970-01-01.sqlite");
    fs::copy(
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/sqlite/logs/1970-01-01.sqlite"
        ),
        &path,
    )
    .unwrap();
    let before = count(&Connection::open(&path).unwrap(), "logs");

    let mut store = SqliteStore::open(&dir).unwrap();
    store.append(&[log(10)]).unwrap();
    store.append(&[log(10)]).unwrap();
    assert_eq!(
        count(&day_conn(&store, Signal::Logs, 0), "logs"),
        before + 1
    );
}

fn stored_logs(name: &str, batches: &[Vec<LogRecord>]) -> i64 {
    let dir = temp_dir(name);
    let mut store = SqliteStore::open(&dir).unwrap();
    for batch in batches {
        store.append(batch).unwrap();
    }
    count(&day_conn(&store, Signal::Logs, 0), "logs")
}

#[test]
fn batches_differing_by_a_null_or_an_empty_body_are_both_stored() {
    let absent = LogRecord {
        body: None,
        ..log(10)
    };
    let empty = LogRecord {
        body: Some(AnyValue::Empty),
        ..log(10)
    };
    assert_eq!(
        stored_logs("write_key_null", &[vec![absent], vec![empty]]),
        2
    );
}

#[test]
fn batches_differing_by_where_text_splits_are_both_stored() {
    let joined = LogRecord {
        scope_name: "ab".into(),
        scope_version: "".into(),
        ..log(10)
    };
    let split = LogRecord {
        scope_name: "a".into(),
        scope_version: "b".into(),
        ..log(10)
    };
    assert_eq!(
        stored_logs("write_key_text", &[vec![joined], vec![split]]),
        2
    );
}

#[test]
fn many_distinct_batches_are_all_stored() {
    let batches: Vec<_> = (0..300).map(|time| vec![log(time)]).collect();
    assert_eq!(stored_logs("write_key_many", &batches), 300);
}

const SEC: u64 = 1_000_000_000;
const WINDOW: u64 = 60 * SEC;
const RECEIVED: u64 = 100 * SEC;

fn timeless(body: &str) -> LogRecord {
    LogRecord {
        time_unix_nano: 0,
        observed_time_unix_nano: 0,
        body: Some(AnyValue::String(body.into())),
        ..log(0)
    }
}

fn no_time() -> LogRecord {
    timeless("fixed")
}

fn total(store: &SqliteStore) -> usize {
    store.scan(0..10 * DAY).unwrap().len()
}

fn timed_and_timeless(conn: &Connection) -> (i64, i64) {
    let part = |filter: &str| {
        conn.query_row(
            &format!("SELECT count(*) FROM logs WHERE {filter}"),
            [],
            |row| row.get(0),
        )
        .unwrap()
    };
    (part("observed != 0"), part("observed = 0"))
}

#[test]
fn a_retried_batch_stores_each_timeless_log_once() {
    let dir = temp_dir("write_retry_timeless");
    let records = [no_time(), log(10), log(20), log(2 * DAY + 10)];
    let mut store = SqliteStore::open(&dir).unwrap();
    store.ensure_open(Signal::Logs, &day(2 * DAY)).unwrap();
    let blocker = day_conn(&store, Signal::Logs, 2 * DAY);
    fail_inserts(&blocker, "logs");
    assert!(store.append_received(&records, RECEIVED).is_err());
    let first_day = day_conn(&store, Signal::Logs, 0);
    assert_eq!(count(&first_day, "logs"), 3);
    assert_eq!(count(&blocker, "logs"), 0);
    let receipt = || {
        first_day
            .query_row("SELECT received FROM receipts", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap()
    };
    assert_eq!(count(&first_day, "receipts"), 1);
    assert_eq!(receipt(), RECEIVED.cast_signed());
    allow_inserts(&blocker);

    store.append_received(&records, RECEIVED + 5 * SEC).unwrap();
    assert_eq!(count(&first_day, "logs"), 3);
    assert_eq!(count(&blocker, "logs"), 1);
    assert_eq!(count(&first_day, "receipts"), 1);
    assert_eq!(receipt(), RECEIVED.cast_signed());
}

#[test]
fn a_late_retry_with_duplicates_stores_one_more_timeless_row() {
    let dir = temp_dir("write_late_retry_duplicates");
    let mut store = SqliteStore::open(&dir).unwrap();
    let records = [log(10), timeless("x"), timeless("x")];
    store.append_received(&records, RECEIVED).unwrap();
    store
        .append_received(&records, RECEIVED + 61 * SEC)
        .unwrap();
    let conn = day_conn(&store, Signal::Logs, 0);
    assert_eq!(timed_and_timeless(&conn), (1, 2));
    assert_eq!(count(&conn, "receipts"), 2);
}

#[test]
fn a_mixed_batch_keeps_input_order_for_equal_times() {
    let dir = temp_dir("write_mixed_order");
    let mut store = SqliteStore::open(&dir).unwrap();
    let at_receipt = log(RECEIVED);
    store
        .append_received(&[at_receipt.clone(), timeless("x")], RECEIVED)
        .unwrap();
    let conn = day_conn(&store, Signal::Logs, 0);
    let observed: Vec<i64> = conn
        .prepare("SELECT observed FROM logs ORDER BY rowid")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(observed, [(RECEIVED + 1).cast_signed(), 0]);
}

#[test]
fn identical_timeless_logs_in_one_batch_are_stored_once() {
    let dir = temp_dir("write_timeless_one_batch");
    let mut store = SqliteStore::open(&dir).unwrap();
    store
        .append_received(&[no_time(), no_time()], RECEIVED)
        .unwrap();
    assert_eq!(total(&store), 1);
}

#[test]
fn a_failed_day_keeps_neither_rows_nor_receipts() {
    for (name, trigger) in [
        (
            "write_timeless_failed_timed_row",
            "CREATE TRIGGER fail BEFORE INSERT ON logs WHEN NEW.observed != 0
                BEGIN SELECT RAISE(ABORT, 'injected'); END",
        ),
        (
            "write_timeless_failed_receipt",
            "CREATE TRIGGER fail BEFORE INSERT ON receipts
                BEGIN SELECT RAISE(ABORT, 'injected'); END",
        ),
    ] {
        let dir = temp_dir(name);
        let mut store = SqliteStore::open(&dir).unwrap();
        store.ensure_open(Signal::Logs, &day(RECEIVED)).unwrap();
        let conn = day_conn(&store, Signal::Logs, RECEIVED);
        conn.execute_batch(trigger).unwrap();

        assert!(
            store
                .append_received(&[no_time(), log(10)], RECEIVED)
                .is_err()
        );
        assert_eq!(count(&conn, "logs"), 0);
        assert_eq!(count(&conn, "receipts"), 0);
    }
}

#[test]
fn a_timeless_log_resent_across_midnight_is_stored_once() {
    let dir = temp_dir("write_timeless_midnight");
    let mut store = SqliteStore::open(&dir).unwrap();
    store.append_received(&[no_time()], DAY - SEC).unwrap();
    drop(store);

    let mut store = SqliteStore::open(&dir).unwrap();
    store.append_received(&[no_time()], DAY + SEC).unwrap();
    assert_eq!(total(&store), 1);
}

#[test]
fn a_timeless_log_resent_backwards_across_midnight_is_stored_once() {
    let dir = temp_dir("write_timeless_midnight_back");
    let mut store = SqliteStore::open(&dir).unwrap();
    store.append_received(&[no_time()], DAY + SEC).unwrap();
    store.append_received(&[no_time()], DAY - SEC).unwrap();
    assert_eq!(total(&store), 1);
}

#[test]
fn a_timeless_log_is_stored_again_only_after_60_seconds() {
    let dir = temp_dir("write_timeless_window");
    let mut store = SqliteStore::open(&dir).unwrap();
    let mut totals = Vec::new();
    for received in [RECEIVED, RECEIVED + WINDOW, RECEIVED + WINDOW + 1] {
        store.append_received(&[no_time()], received).unwrap();
        totals.push(total(&store));
    }
    assert_eq!(totals, [1, 1, 2]);
}

#[test]
fn out_of_order_receipts_keep_their_history() {
    let dir = temp_dir("write_timeless_out_of_order");
    let mut store = SqliteStore::open(&dir).unwrap();
    let mut totals = Vec::new();
    for received in [120 * SEC, 10 * SEC, 121 * SEC] {
        store.append_received(&[no_time()], received).unwrap();
        totals.push(total(&store));
    }
    assert_eq!(totals, [1, 2, 2]);
}

#[test]
fn timed_rows_keep_their_main_identity() {
    let a = || log(10);
    let (x, y) = (timeless("x"), timeless("y"));
    let run = |name: &str, steps: &[(Vec<LogRecord>, u64)]| {
        let dir = temp_dir(name);
        let mut store = SqliteStore::open(&dir).unwrap();
        for (records, received) in steps {
            store.append_received(records, *received).unwrap();
        }
        timed_and_timeless(&day_conn(&store, Signal::Logs, 0))
    };

    assert_eq!(
        run(
            "write_timed_identity_i",
            &[
                (vec![a(), x.clone()], RECEIVED),
                (vec![a(), y], RECEIVED + 5 * SEC)
            ]
        ),
        (2, 2)
    );
    let first = (vec![a(), x.clone()], RECEIVED);
    let resent = (vec![a(), x.clone()], RECEIVED + 5 * SEC);
    let late = (vec![a(), x.clone()], RECEIVED + 61 * SEC);
    assert_eq!(
        run("write_timed_identity_ii", &[first.clone(), resent.clone()]),
        (1, 1)
    );
    assert_eq!(
        run("write_timed_identity_iii", &[first, resent, late]),
        (1, 2)
    );
    assert_eq!(
        run(
            "write_timed_identity_iv",
            &[(vec![a(), x.clone()], RECEIVED), (vec![x, a()], RECEIVED)]
        ),
        (2, 1)
    );
}

#[test]
fn a_retry_whose_timeless_logs_cross_midnight_stores_timed_rows_again() {
    let dir = temp_dir("write_timed_midnight_limit");
    let mut store = SqliteStore::open(&dir).unwrap();
    let records = [log(10), timeless("x")];
    store.append_received(&records, DAY - SEC).unwrap();
    store.append_received(&records, DAY + SEC).unwrap();
    assert_eq!(total(&store), 3);
    let day_zero = day_conn(&store, Signal::Logs, 0);
    assert_eq!(timed_and_timeless(&day_zero), (2, 1));
}

#[test]
fn a_real_time_equal_to_the_receipt_is_not_deduplicated() {
    let dir = temp_dir("write_timeless_vs_timed");
    let mut store = SqliteStore::open(&dir).unwrap();
    store.append_received(&[no_time()], RECEIVED).unwrap();
    let real = LogRecord {
        time_unix_nano: RECEIVED + SEC,
        ..no_time()
    };
    store.append_received(&[real], RECEIVED + SEC).unwrap();

    let conn = day_conn(&store, Signal::Logs, 0);
    let times: Vec<i64> = conn
        .prepare("SELECT time FROM logs ORDER BY time")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(
        times,
        [RECEIVED.cast_signed(), (RECEIVED + SEC).cast_signed()]
    );
}

#[test]
fn a_legacy_neighbour_without_receipts_is_a_miss() {
    let dir = temp_dir("write_timeless_legacy_neighbour");
    fs::create_dir_all(dir.join("logs")).unwrap();
    let path = dir.join("logs/1970-01-01.sqlite");
    fs::copy(
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/sqlite/logs/1970-01-01.sqlite"
        ),
        &path,
    )
    .unwrap();
    let before = count(&Connection::open(&path).unwrap(), "logs");

    let mut store = SqliteStore::open(&dir).unwrap();
    store.append_received(&[no_time()], DAY + SEC).unwrap();
    let legacy = Connection::open(&path).unwrap();
    assert_eq!(count(&day_conn(&store, Signal::Logs, DAY), "logs"), 1);
    assert_eq!(count(&legacy, "logs"), before);
    assert_eq!(count(&legacy, "sqlite_schema WHERE name = 'receipts'"), 0);
}

fn retried_equal_time_batch(name: &str, layout: Layout) {
    let dir = temp_dir(name);
    let mut store = SqliteStore::open(&dir).unwrap();
    let schema = match layout {
        Layout::Rowid => Some(ROWID_METRICS_SCHEMA),
        Layout::Inline => Some(INLINE_METRICS_SCHEMA),
        Layout::Bounds => None,
    };
    for at in [0, 2 * DAY] {
        if let Some(schema) = schema {
            Connection::open(store.path(Signal::Metrics, &day(at)))
                .unwrap()
                .execute_batch(schema)
                .unwrap();
        }
    }
    // The histogram leads each day, so the blocker day has stored its bounds when its points
    // insert fails.
    let points = vec![
        histogram_point(5, Temporality::Delta, &[1, 2, 0], &[0.5, 1.5]),
        point(10),
        Point {
            value: PointValue::Gauge(Number::Int(4)),
            ..point(10)
        },
        point(20),
        histogram_point(2 * DAY + 5, Temporality::Delta, &[1, 2, 0], &[0.5, 1.5]),
        point(2 * DAY + 10),
        point(2 * DAY + 20),
    ];
    store.ensure_open(Signal::Metrics, &day(2 * DAY)).unwrap();
    let blocker = day_conn(&store, Signal::Metrics, 2 * DAY);
    fail_inserts(&blocker, "points");
    assert!(store.append_metrics(&points).is_err());
    assert_eq!(count(&blocker, "bounds"), 0);
    allow_inserts(&blocker);

    store.append_metrics(&points).unwrap();
    store.append_metrics(&points).unwrap();
    let first = day_conn(&store, Signal::Metrics, 0);
    assert_eq!(crate::read::layout(&first).unwrap(), Some(layout));
    assert_eq!(count(&first, "points"), 4);
    assert_eq!(count(&blocker, "points"), 3);
    let bounds = i64::from(layout == Layout::Bounds);
    assert_eq!(count(&first, "bounds"), bounds);
    assert_eq!(count(&blocker, "bounds"), bounds);
}

#[test]
fn a_retried_metrics_batch_with_equal_timestamps_is_stored_once_in_every_layout() {
    retried_equal_time_batch("write_retry_ties_rowid", Layout::Rowid);
    retried_equal_time_batch("write_retry_ties_inline", Layout::Inline);
    retried_equal_time_batch("write_retry_ties_bounds", Layout::Bounds);
}
