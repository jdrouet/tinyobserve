use super::*;
use std::collections::BTreeMap;
use std::future::Future;
use std::task::{Context, Waker};
use tinyobserve_telemetry::{FilterCounts, ServiceCounts, Severity, SeverityCounts, StoredDay};
const DAY: u64 = NANOS_PER_DAY;

/// A test folder that is removed when dropped.
pub(crate) struct TempDir(PathBuf);

impl std::ops::Deref for TempDir {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Today's rowid layout, run on a day file first to make an old file.
pub(crate) const ROWID_METRICS_SCHEMA: &str = "CREATE TABLE IF NOT EXISTS series(
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    unit TEXT NOT NULL,
    kind INTEGER NOT NULL,
    monotonic INTEGER NOT NULL,
    temporality INTEGER NOT NULL,
    resource_attributes BLOB NOT NULL,
    attributes BLOB NOT NULL
) STRICT;
CREATE TABLE IF NOT EXISTS points(
    series INTEGER NOT NULL,
    time INTEGER NOT NULL,
    start_time INTEGER NOT NULL,
    flags INTEGER NOT NULL,
    value ANY
) STRICT;
CREATE INDEX IF NOT EXISTS points_series_time ON points(series, time);";

/// The ADR 0043 layout, run on a day file first to make a file with bounds inline.
pub(crate) const INLINE_METRICS_SCHEMA: &str = "CREATE TABLE IF NOT EXISTS series(
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    unit TEXT NOT NULL,
    kind INTEGER NOT NULL,
    monotonic INTEGER NOT NULL,
    temporality INTEGER NOT NULL,
    resource_attributes BLOB NOT NULL,
    attributes BLOB NOT NULL
) STRICT;
CREATE TABLE IF NOT EXISTS points(
    series INTEGER NOT NULL,
    time INTEGER NOT NULL,
    seq INTEGER NOT NULL,
    start_time INTEGER NOT NULL,
    flags INTEGER NOT NULL,
    value ANY,
    PRIMARY KEY(series, time, seq)
) STRICT, WITHOUT ROWID;";

pub(crate) fn temp_dir(name: &str) -> TempDir {
    let dir = std::env::temp_dir().join(format!("tinyobserve-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    TempDir(dir)
}

fn kv(key: &str, value: Option<AnyValue>) -> KeyValue {
    KeyValue {
        key: key.into(),
        value,
    }
}

fn attrs(service: &str) -> Arc<[KeyValue]> {
    Arc::from(vec![kv(
        "service.name",
        Some(AnyValue::String(service.into())),
    )])
}

fn record(time: u64, resource: &Arc<[KeyValue]>) -> LogRecord {
    LogRecord {
        time_unix_nano: time,
        observed_time_unix_nano: time + 1,
        severity_number: 9,
        severity_text: "INFO".into(),
        body: Some(AnyValue::String(format!("msg {time}"))),
        attributes: vec![kv("k", Some(AnyValue::Int(7)))],
        resource_attributes: Arc::clone(resource),
        scope_name: "scope".into(),
        scope_version: "1.0".into(),
        trace_id: vec![1; 16],
        span_id: vec![2; 8],
        flags: 1,
    }
}

// Written by the pre-split SqliteStore: append fixture_records() into a fresh
// data dir, drop the store, keep only logs/1970-01-01.sqlite.
const FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/sqlite/logs/1970-01-01.sqlite"
);

// The last record holds a NaN, which breaks PartialEq; tests compare it by bytes.
fn fixture_records() -> Vec<LogRecord> {
    let shared: Arc<[KeyValue]> = Arc::from(vec![
        kv("service.name", Some(AnyValue::String("svc".into()))),
        kv("absent", None),
        kv("empty", Some(AnyValue::Empty)),
    ]);
    let none: Arc<[KeyValue]> = Arc::from(Vec::new());
    let odd: Arc<[KeyValue]> = Arc::from(vec![kv("only", None), kv("", Some(AnyValue::Empty))]);
    let at = |time: u64, resource: &Arc<[KeyValue]>| LogRecord {
        body: None,
        attributes: Vec::new(),
        trace_id: Vec::new(),
        span_id: Vec::new(),
        flags: 0,
        ..record(time, resource)
    };
    let with_body = |time: u64, body: AnyValue| LogRecord {
        body: Some(body),
        ..at(time, &shared)
    };
    vec![
        at(1, &none),
        LogRecord {
            body: Some(AnyValue::Empty),
            attributes: vec![kv("absent", None), kv("empty", Some(AnyValue::Empty))],
            ..at(2, &odd)
        },
        with_body(
            3,
            AnyValue::String("h\u{e9}llo \u{4e16}\u{754c} \u{1f600}".into()),
        ),
        with_body(4, AnyValue::Bool(true)),
        with_body(5, AnyValue::Int(i64::MIN)),
        with_body(6, AnyValue::Double(-0.0)),
        with_body(7, AnyValue::Double(f64::INFINITY)),
        with_body(8, AnyValue::Bytes(vec![0xFF, 0x00, 0x80])),
        with_body(
            9,
            AnyValue::Array(vec![
                AnyValue::Empty,
                AnyValue::KeyValueList(vec![kv("k", Some(AnyValue::Int(1)))]),
            ]),
        ),
        with_body(
            10,
            AnyValue::KeyValueList(vec![
                kv("absent", None),
                kv("empty", Some(AnyValue::Empty)),
                kv("array", Some(AnyValue::Array(vec![AnyValue::Bool(false)]))),
            ]),
        ),
        LogRecord {
            attributes: vec![
                kv("s", Some(AnyValue::String("v".into()))),
                kv("b", Some(AnyValue::Bool(false))),
                kv("i", Some(AnyValue::Int(i64::MAX))),
                kv("d", Some(AnyValue::Double(1.5))),
                kv("a", Some(AnyValue::Array(Vec::new()))),
                kv("l", Some(AnyValue::KeyValueList(Vec::new()))),
                kv("y", Some(AnyValue::Bytes(Vec::new()))),
            ],
            trace_id: vec![0xAB; 16],
            span_id: vec![0xCD; 8],
            flags: 0xFFFF_FFFF,
            ..at(11, &shared)
        },
        with_body(12, AnyValue::Double(f64::NAN)),
    ]
}

fn blobs(record: &LogRecord) -> [Vec<u8>; 3] {
    [
        record
            .body
            .as_ref()
            .map(|body| any_to_wire(body).encode_to_vec())
            .unwrap_or_default(),
        encode_attributes(&record.attributes),
        encode_attributes(&record.resource_attributes),
    ]
}

fn raw_rows(path: &Path) -> Vec<Vec<rusqlite::types::Value>> {
    let conn = Connection::open(path).unwrap();
    let mut select = conn.prepare("SELECT * FROM logs ORDER BY rowid").unwrap();
    let columns = select.column_count();
    select
        .query_map([], |row| (0..columns).map(|i| row.get(i)).collect())
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[test]
fn fixture_reads_every_row() {
    let dir = temp_dir("fixture_read");
    fs::create_dir_all(dir.join("logs")).unwrap();
    fs::copy(FIXTURE, dir.join("logs/1970-01-01.sqlite")).unwrap();

    let found = SqliteStore::open(&dir).unwrap().scan(0..DAY).unwrap();
    let expected = fixture_records();
    assert_eq!(found.len(), expected.len());
    let last = expected.len() - 1;
    assert_eq!(found[..last], expected[..last]);
    for (found, expected) in found.iter().zip(&expected) {
        assert_eq!(blobs(found), blobs(expected));
    }
}

#[test]
fn writing_matches_the_fixture_bytes() {
    let dir = temp_dir("fixture_write");
    let mut store = SqliteStore::open(&dir).unwrap();
    store.append(&fixture_records()).unwrap();
    drop(store);

    let copy = temp_dir("fixture_copy");
    fs::create_dir_all(&*copy).unwrap();
    let copy = copy.join("fixture.sqlite");
    fs::copy(FIXTURE, &copy).unwrap();

    assert_eq!(
        raw_rows(&dir.join("logs/1970-01-01.sqlite")),
        raw_rows(&copy)
    );
}

#[test]
fn day_names() {
    assert_eq!(day(0), "1970-01-01");
    assert_eq!(day(951_782_400_000_000_000), "2000-02-29");
    assert_eq!(day(1_795_910_400_000_000_000), "2026-11-29");
}

#[test]
fn append_then_scan_filters_by_range() {
    let dir = temp_dir("append_scan");
    let mut store = SqliteStore::open(&dir).unwrap();
    let resource = attrs("svc");
    let records: Vec<_> = [10, 20, 30].map(|t| record(t, &resource)).to_vec();
    store.append(&records).unwrap();

    assert_eq!(store.scan(0..100).unwrap(), records);
    assert_eq!(store.scan(15..30).unwrap(), records[1..2]);
}

#[test]
fn reopened_store_finds_everything() {
    let dir = temp_dir("reopen");
    let resource = attrs("svc");
    let records: Vec<_> = [10, 20].map(|t| record(t, &resource)).to_vec();
    let mut store = SqliteStore::open(&dir).unwrap();
    store.append(&records).unwrap();
    drop(store);

    let store = SqliteStore::open(&dir).unwrap();
    assert_eq!(store.scan(0..100).unwrap(), records);
}

#[test]
fn batch_across_midnight_writes_two_files() {
    let dir = temp_dir("midnight");
    let mut store = SqliteStore::open(&dir).unwrap();
    let resource = attrs("svc");
    let records = vec![record(DAY, &resource), record(DAY - 1, &resource)];
    store.append(&records).unwrap();

    assert!(dir.join("logs/1970-01-01.sqlite").exists());
    assert!(dir.join("logs/1970-01-02.sqlite").exists());
    let found = store.scan(0..2 * DAY).unwrap();
    let times: Vec<_> = found.iter().map(|r| r.time_unix_nano).collect();
    assert_eq!(times, [DAY - 1, DAY]);
}

#[test]
fn scan_of_missing_days_is_empty_and_creates_nothing() {
    let dir = temp_dir("missing");
    let store = SqliteStore::open(&dir).unwrap();
    assert!(store.scan(0..3 * DAY).unwrap().is_empty());
    assert_eq!(fs::read_dir(dir.join("logs")).unwrap().count(), 0);
}

#[test]
fn rows_share_decoded_resource_attributes() {
    let dir = temp_dir("resource");
    let mut store = SqliteStore::open(&dir).unwrap();
    let resource = attrs("svc");
    store
        .append(&[record(1, &resource), record(2, &resource)])
        .unwrap();

    let found = store.scan(0..10).unwrap();
    assert_eq!(found.len(), 2);
    assert!(found.iter().all(|r| r.resource_attributes == resource));
}

#[test]
fn failure_while_opening_stores_nothing() {
    let dir = temp_dir("preopen");
    let mut store = SqliteStore::open(&dir).unwrap();
    fs::create_dir(dir.join("logs/1970-01-02.sqlite")).unwrap();
    let resource = attrs("svc");

    let result = store.append(&[record(1, &resource), record(DAY + 1, &resource)]);
    assert!(result.is_err());

    let first = dir.join("logs/1970-01-01.sqlite");
    if first.exists() {
        let rows: i64 = Connection::open(first)
            .unwrap()
            .query_row("SELECT count(*) FROM logs", [], |row| row.get(0))
            .unwrap();
        assert_eq!(rows, 0);
    }
}

#[test]
fn failure_while_opening_stores_no_metrics() {
    let dir = temp_dir("preopen-metrics");
    let mut store = SqliteStore::open(&dir).unwrap();
    fs::create_dir(dir.join("metrics/1970-01-02.sqlite")).unwrap();
    let resource = attrs("svc");

    let result = store.append_metrics(&[gauge("m", 1, &resource), gauge("m", DAY + 1, &resource)]);
    assert!(result.is_err());

    let first = dir.join("metrics/1970-01-01.sqlite");
    if first.exists() {
        let rows: i64 = Connection::open(first)
            .unwrap()
            .query_row("SELECT count(*) FROM points", [], |row| row.get(0))
            .unwrap();
        assert_eq!(rows, 0);
    }
}

#[test]
fn failure_while_opening_stores_no_spans() {
    let dir = temp_dir("preopen-spans");
    let mut store = SqliteStore::open(&dir).unwrap();
    fs::create_dir(dir.join("traces/1970-01-02.sqlite")).unwrap();
    let resource = attrs("svc");

    let result = store.append_traces(&[span(1, 1, &resource), span(2, DAY + 1, &resource)]);
    assert!(result.is_err());

    let first = dir.join("traces/1970-01-01.sqlite");
    if first.exists() {
        let rows: i64 = Connection::open(first)
            .unwrap()
            .query_row("SELECT count(*) FROM spans", [], |row| row.get(0))
            .unwrap();
        assert_eq!(rows, 0);
    }
}

fn block_on<T>(future: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(future)
}

#[test]
fn dead_writer_is_unavailable() {
    let (jobs, queue) = mpsc::channel(1);
    drop(queue);
    let (reads, _) = mpsc::channel(1);
    let store = SqliteLogStore {
        jobs,
        reads,
        data_dir: Arc::from(Path::new(".")),
    };
    let resource = attrs("svc");
    let result = block_on(telemetry::LogStore::append(
        &store,
        vec![record(1, &resource)],
        0,
    ));
    assert!(matches!(result, Err(telemetry::Error::StorageUnavailable)));
    block_on(store.writer_stopped());
}

#[test]
fn live_threads_are_not_reported_stopped() {
    let (jobs, _jobs_queue) = mpsc::channel(1);
    let (reads, _read_queue) = mpsc::channel(1);
    let store = SqliteLogStore {
        jobs,
        reads,
        data_dir: Arc::from(Path::new(".")),
    };
    let mut cx = Context::from_waker(Waker::noop());
    assert!(
        std::pin::pin!(store.writer_stopped())
            .poll(&mut cx)
            .is_pending()
    );
    assert!(
        std::pin::pin!(store.reader_stopped())
            .poll(&mut cx)
            .is_pending()
    );
}

#[test]
fn reply_write_stops_at_the_threshold() {
    let fail = || Err(Error::Io(std::io::Error::other("x")));
    let mut failures = 0;
    let mut run = |result| {
        let (reply, mut receiver) = oneshot::channel();
        let keep_going = reply_write(result, &mut failures, reply);
        (keep_going, receiver.try_recv().unwrap())
    };
    for _ in 1..MAX_WRITE_FAILURES - 1 {
        let (keep_going, reply) = run(fail());
        assert!(keep_going && reply.is_err());
    }
    let (keep_going, reply) = run(Ok(()));
    assert!(keep_going && reply.is_ok());
    for _ in 1..MAX_WRITE_FAILURES {
        let (keep_going, reply) = run(fail());
        assert!(keep_going && reply.is_err());
    }
    let (keep_going, reply) = run(fail());
    assert!(!keep_going && reply.is_err());
}

fn poison(severity_text: &str, time: u64) -> LogRecord {
    LogRecord {
        severity_text: severity_text.into(),
        ..record(time, &attrs("svc"))
    }
}

fn stored_times(dir: &Path) -> Vec<u64> {
    let reader = SqliteStore::open(dir).unwrap();
    pages(&reader, &query(0, 100), 10)
        .into_iter()
        .flat_map(|page| page.records)
        .map(|record| record.time_unix_nano)
        .collect()
}

#[test]
fn failing_writes_stop_the_writer() {
    let dir = temp_dir("failing_writes");
    let store = SqliteLogStore::start(&dir).unwrap();
    block_on(telemetry::LogStore::append(
        &store,
        vec![poison("INFO", 1)],
        0,
    ))
    .unwrap();
    for time in 2..2 + MAX_WRITE_FAILURES as u64 {
        let result = block_on(telemetry::LogStore::append(
            &store,
            vec![poison(FAIL_WRITE, time)],
            0,
        ));
        let err = result.unwrap_err();
        assert!(matches!(err, telemetry::Error::WriteFailed(_)));
        let source = std::error::Error::source(&err).unwrap();
        assert!(matches!(source.downcast_ref::<Error>(), Some(Error::Io(_))));
    }
    block_on(store.writer_stopped());
    let result = block_on(telemetry::LogStore::append(
        &store,
        vec![poison("INFO", 50)],
        0,
    ));
    assert!(matches!(result, Err(telemetry::Error::StorageUnavailable)));
    assert_eq!(stored_times(&dir), [1]);
}

#[test]
fn panicking_writer_stops_and_never_acknowledges() {
    let dir = temp_dir("panicking_writer");
    let store = SqliteLogStore::start(&dir).unwrap();
    block_on(telemetry::LogStore::append(
        &store,
        vec![poison("INFO", 1)],
        0,
    ))
    .unwrap();
    let result = block_on(telemetry::LogStore::append(
        &store,
        vec![poison(PANIC_WRITER, 2)],
        0,
    ));
    assert!(matches!(result, Err(telemetry::Error::WriteFailed(_))));
    block_on(store.writer_stopped());
    assert_eq!(stored_times(&dir), [1]);
}

fn scan_all(store: &SqliteLogStore) -> Result<Page, QueryError> {
    block_on(telemetry::LogStore::scan(store, query(0, 100), 10, None))
}

#[test]
fn dead_reader_is_unavailable() {
    let (jobs, _) = mpsc::channel(1);
    let (reads, queue) = mpsc::channel(1);
    drop(queue);
    let store = SqliteLogStore {
        jobs,
        reads,
        data_dir: Arc::from(Path::new(".")),
    };
    assert!(matches!(
        scan_all(&store),
        Err(QueryError::StorageUnavailable)
    ));
    block_on(store.reader_stopped());
}

#[test]
fn scan_round_trips_through_the_reader_thread() {
    let dir = temp_dir("scan_round_trip");
    let store = SqliteLogStore::start(&dir).unwrap();
    let records: Vec<_> = [10, 20, 30].map(|t| record(t, &attrs("svc"))).to_vec();
    block_on(telemetry::LogStore::append(&store, records.clone(), 0)).unwrap();

    let page = scan_all(&store).unwrap();
    let mut expected = records;
    expected.reverse();
    assert_eq!(page.records, expected);
    assert!(page.next.is_none());
}

#[test]
fn scan_returns_a_record_stamped_i64_max() {
    let dir = temp_dir("scan_i64_max");
    let store = SqliteLogStore::start(&dir).unwrap();
    let max = i64::MAX as u64;
    let stamped = LogRecord {
        observed_time_unix_nano: 0,
        ..record(max, &attrs("svc"))
    };
    block_on(telemetry::LogStore::append(&store, vec![stamped], 0)).unwrap();

    let page = block_on(telemetry::LogStore::scan(
        &store,
        query(max - DAY, max + 1),
        10,
        None,
    ))
    .unwrap();
    assert_eq!(page.records.len(), 1);
}

#[cfg(target_os = "linux")]
#[test]
fn an_abandoned_search_on_a_locked_day_frees_the_reader() {
    use std::time::Instant;

    let dir = temp_dir("scan_abandoned_locked");
    let mut writer = SqliteStore::open(&dir).unwrap();
    writer
        .append(&[record(10, &attrs("svc")), record(DAY + 10, &attrs("svc"))])
        .unwrap();
    drop(writer);

    let day0 = dir.join("logs/1970-01-01.sqlite");
    // A WAL writer never blocks readers; a rollback-journal exclusive lock does.
    let lock = Connection::open(&day0).unwrap();
    let mode: String = lock
        .query_row("PRAGMA journal_mode=DELETE", [], |row| row.get(0))
        .unwrap();
    assert_eq!(mode, "delete");
    lock.execute_batch("BEGIN EXCLUSIVE").unwrap();

    let store = SqliteLogStore::start(&dir).unwrap();
    let mut cx = Context::from_waker(Waker::noop());
    let day0 = day0.canonicalize().unwrap();
    let opened = || {
        fs::read_dir("/proc/self/fd")
            .unwrap()
            .filter_map(|entry| fs::read_link(entry.ok()?.path()).ok())
            .filter(|target| *target == day0)
            .count()
    };
    let before = opened();

    let started = Instant::now();
    let mut abandoned = Box::pin(telemetry::LogStore::scan(&store, query(0, 100), 10, None));
    assert!(abandoned.as_mut().poll(&mut cx).is_pending());
    // The reader opens the day file after its last cancellation check, then blocks in
    // prepare on the lock, so once a new descriptor shows, dropping cannot spare it the
    // busy wait: the next scan bounds how long a locked search holds the reader.
    while opened() <= before {
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "the reader never opened the locked day"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    drop(abandoned);

    let mut next = Box::pin(telemetry::LogStore::scan(
        &store,
        query(DAY, DAY + 100),
        10,
        None,
    ));
    // With a 1 s busy wait the reader is free about 1 s after the first poll, so a stall can
    // only fail this test; a 5 s wait can never answer within 2 s.
    let page = loop {
        let polled = next.as_mut().poll(&mut cx);
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "the reader is still held"
        );
        if let std::task::Poll::Ready(page) = polled {
            break page.unwrap();
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(page.records.len(), 1);
    assert_eq!(page.records[0].time_unix_nano, DAY + 10);
    drop(lock);
}

#[test]
fn write_error_is_reported() {
    let dir = temp_dir("write_error");
    let store = SqliteLogStore::start(&dir).unwrap();
    fs::create_dir(dir.join("logs/1970-01-01.sqlite")).unwrap();
    let resource = attrs("svc");
    let result = block_on(telemetry::LogStore::append(
        &store,
        vec![record(1, &resource)],
        0,
    ));
    let err = result.unwrap_err();
    assert!(matches!(err, telemetry::Error::WriteFailed(_)));
    let source = std::error::Error::source(&err).unwrap();
    assert!(matches!(
        source.downcast_ref::<Error>(),
        Some(Error::Sqlite(_))
    ));
}

#[test]
fn a_read_error_keeps_its_cause() {
    let dir = temp_dir("read_error");
    let store = SqliteLogStore::start(&dir).unwrap();
    fs::create_dir(dir.join("logs/1970-01-01.sqlite")).unwrap();
    let err = scan_all(&store).unwrap_err();
    assert!(matches!(err, QueryError::ReadFailed(_)));
    let source = std::error::Error::source(&err).unwrap();
    assert!(matches!(
        source.downcast_ref::<Error>(),
        Some(Error::Sqlite(_))
    ));
}

fn tagged(time: u64, tag: &str) -> LogRecord {
    LogRecord {
        severity_text: tag.into(),
        ..record(time, &attrs("svc"))
    }
}

fn query(start: u64, end: u64) -> Query {
    Query {
        start_unix_nano: start,
        end_unix_nano: end,
        service: None,
        min_severity_number: None,
        attributes: Vec::new(),
        text: None,
    }
}

fn pages(store: &SqliteStore, query: &Query, limit: usize) -> Vec<Page> {
    pages_with(store, query, limit, DEFAULT_BUDGET)
}

fn pages_with(store: &SqliteStore, query: &Query, limit: usize, budget: Budget) -> Vec<Page> {
    let mut out = Vec::new();
    let mut after = None;
    loop {
        let page = store.search(query, limit, after, budget, || false).unwrap();
        after = page.next;
        out.push(page);
        if after.is_none() {
            return out;
        }
        assert!(out.len() < 100, "paging did not end");
    }
}

fn tags(pages: &[Page]) -> Vec<String> {
    pages
        .iter()
        .flat_map(|page| &page.records)
        .map(|record| record.severity_text.clone())
        .collect()
}

fn times(pages: &[Page]) -> Vec<u64> {
    pages
        .iter()
        .flat_map(|page| &page.records)
        .map(|record| record.time_unix_nano)
        .collect()
}

#[test]
fn search_pages_newest_first() {
    let dir = temp_dir("search_pages");
    let mut store = SqliteStore::open(&dir).unwrap();
    let records: Vec<_> = [10, 20, 30, 40, 50]
        .map(|t| record(t, &attrs("svc")))
        .to_vec();
    store.append(&records).unwrap();

    let found = pages(&store, &query(0, 100), 2);
    let sizes: Vec<_> = found.iter().map(|page| page.records.len()).collect();
    assert_eq!(sizes, [2, 2, 1]);
    assert!(found[2].next.is_none());
    let all: Vec<_> = found.into_iter().flat_map(|page| page.records).collect();
    let mut expected = records;
    expected.reverse();
    assert_eq!(all, expected);
}

#[test]
fn equal_times_page_without_gaps_or_duplicates() {
    let dir = temp_dir("search_equal");
    let mut store = SqliteStore::open(&dir).unwrap();
    let records: Vec<_> = ["a", "b", "c", "d", "e"]
        .map(|tag| tagged(10, tag))
        .to_vec();
    store.append(&records).unwrap();

    let found = pages(&store, &query(0, 100), 2);
    assert_eq!(tags(&found), ["e", "d", "c", "b", "a"]);
}

#[test]
fn paging_across_a_day_boundary_has_no_gaps() {
    let dir = temp_dir("search_boundary");
    let mut store = SqliteStore::open(&dir).unwrap();
    let records: Vec<_> = [DAY - 2, DAY - 1, DAY, DAY + 1, DAY + 2]
        .map(|t| record(t, &attrs("svc")))
        .to_vec();
    store.append(&records).unwrap();

    for limit in [2, 3] {
        let found = pages(&store, &query(0, 2 * DAY), limit);
        assert_eq!(times(&found), [DAY + 2, DAY + 1, DAY, DAY - 1, DAY - 2]);
    }
}

#[test]
fn search_covers_every_day_in_range() {
    let dir = temp_dir("search_days");
    let mut store = SqliteStore::open(&dir).unwrap();
    store
        .append(&[record(5, &attrs("svc")), record(2 * DAY + 5, &attrs("svc"))])
        .unwrap();

    let found = pages(&store, &query(0, 3 * DAY), 10);
    assert_eq!(times(&found), [2 * DAY + 5, 5]);
    assert!(!dir.join("logs/1970-01-02.sqlite").exists());
}

#[test]
fn search_filters() {
    let dir = temp_dir("search_filters");
    let mut store = SqliteStore::open(&dir).unwrap();
    let mut records: Vec<_> = [1, 2, 3, 4].map(|t| tagged(t, "x")).to_vec();
    records[0].severity_number = 5;
    records[1].severity_number = 9;
    records[2].severity_number = 13;
    records[3].severity_number = 13;
    records[3].attributes = vec![kv("k", Some(AnyValue::Int(8)))];
    store.append(&records).unwrap();

    let severe = Query {
        min_severity_number: Some(9),
        ..query(0, 100)
    };
    assert_eq!(times(&pages(&store, &severe, 10)), [4, 3, 2]);

    let both = Query {
        attributes: vec![("k".into(), AnyValue::Int(8))],
        ..severe
    };
    assert_eq!(times(&pages(&store, &both, 10)), [4]);
}

#[test]
fn filter_rejecting_rows_between_pages_has_no_gaps() {
    let dir = temp_dir("search_gaps");
    let mut store = SqliteStore::open(&dir).unwrap();
    let records: Vec<_> = (1..=6)
        .map(|t| LogRecord {
            attributes: vec![kv("even", Some(AnyValue::Bool(t % 2 == 0)))],
            ..tagged(t, "x")
        })
        .collect();
    store.append(&records).unwrap();

    let even = Query {
        attributes: vec![("even".into(), AnyValue::Bool(true))],
        ..query(0, 100)
    };
    let found = pages(&store, &even, 1);
    assert_eq!(times(&found), [6, 4, 2]);
    assert!(found.last().unwrap().next.is_none());
}

const UNLIMITED: Budget = Budget {
    rows: usize::MAX,
    examined_bytes: usize::MAX,
    kept_bytes: usize::MAX,
};

fn store_with(name: &str, times: impl IntoIterator<Item = u64>) -> (TempDir, SqliteStore) {
    let root = temp_dir(name);
    let mut store = SqliteStore::open(&root).unwrap();
    let records: Vec<_> = times.into_iter().map(|t| tagged(t, "x")).collect();
    store.append(&records).unwrap();
    (root, store)
}

#[test]
fn rows_budget_returns_a_cursor_with_an_empty_page() {
    let (_dir, store) = store_with("budget_rows", 1..=6);
    let only_one = Query {
        text: Some("msg 1".into()),
        ..query(0, 100)
    };
    let budget = Budget {
        rows: 2,
        ..UNLIMITED
    };

    let found = pages_with(&store, &only_one, 10, budget);
    assert!(found[0].records.is_empty());
    assert!(found[0].next.is_some());
    assert_eq!(times(&found), [1]);
}

#[test]
fn filter_rejecting_rows_between_pages_has_no_gaps_under_a_row_budget() {
    let dir = temp_dir("budget_gaps");
    let mut store = SqliteStore::open(&dir).unwrap();
    let records: Vec<_> = (1..=7)
        .map(|t| LogRecord {
            attributes: vec![kv("even", Some(AnyValue::Bool(t % 2 == 0)))],
            ..tagged(t, "x")
        })
        .collect();
    store.append(&records).unwrap();
    let even = Query {
        attributes: vec![("even".into(), AnyValue::Bool(true))],
        ..query(0, 100)
    };
    let budget = Budget {
        rows: 2,
        ..UNLIMITED
    };

    for limit in [1, 2, 10] {
        let found = pages_with(&store, &even, limit, budget);
        assert_eq!(times(&found), [6, 4, 2]);
    }
}

#[test]
fn search_gives_each_record_its_cursor() {
    let root = temp_dir("cursors");
    let mut store = SqliteStore::open(&root).unwrap();
    let records: Vec<_> = (1..=7)
        .map(|t| LogRecord {
            attributes: vec![kv("even", Some(AnyValue::Bool(t % 2 == 0)))],
            ..tagged(t, "x")
        })
        .collect();
    store.append(&records).unwrap();
    let even = Query {
        attributes: vec![("even".into(), AnyValue::Bool(true))],
        ..query(0, 100)
    };

    let page = store.search(&even, 10, None, UNLIMITED, || false).unwrap();
    assert_eq!(page.cursors.len(), page.records.len());
    for (record, cursor) in page.records.iter().zip(&page.cursors) {
        assert_eq!(cursor.time_unix_nano, record.time_unix_nano);
    }
    let rest = store
        .search(&even, 10, Some(page.cursors[0]), UNLIMITED, || false)
        .unwrap();
    assert_eq!(times(&[rest]), [4, 2]);
}

#[test]
fn examined_bytes_budget_ends_the_page() {
    let (_dir, store) = store_with("budget_examined", 1..=3);
    let budget = Budget {
        examined_bytes: 1,
        ..UNLIMITED
    };

    let found = pages_with(&store, &query(0, 100), 10, budget);
    assert_eq!(found[0].records.len(), 1);
    assert!(found[0].next.is_some());
    assert_eq!(times(&found), [3, 2, 1]);
}

#[test]
fn kept_bytes_budget_ends_the_page_early() {
    let (_dir, store) = store_with("budget_kept", 1..=3);
    let budget = Budget {
        kept_bytes: 1,
        ..UNLIMITED
    };

    let found = pages_with(&store, &query(0, 100), 10, budget);
    assert!(found.iter().take(3).all(|page| page.records.len() == 1));
    assert!(found[0].next.is_some());
    assert_eq!(times(&found), [3, 2, 1]);
}

#[test]
fn oversized_record_still_progresses() {
    let dir = temp_dir("budget_oversized");
    let mut store = SqliteStore::open(&dir).unwrap();
    let big = LogRecord {
        body: Some(AnyValue::String("x".repeat(1000))),
        ..tagged(2, "x")
    };
    store.append(&[tagged(1, "x"), big]).unwrap();
    let budget = Budget {
        kept_bytes: 10,
        ..UNLIMITED
    };

    let found = pages_with(&store, &query(0, 100), 10, budget);
    assert_eq!(found[0].records.len(), 1);
    assert_eq!(times(&found), [2, 1]);
}

#[test]
fn default_budget_returns_a_small_range_in_one_page() {
    let (_dir, store) = store_with("budget_default", 1..=5);
    let found = pages(&store, &query(0, 100), 10);
    assert_eq!(found.len(), 1);
    assert_eq!(times(&found), [5, 4, 3, 2, 1]);
}

#[test]
fn search_reads_the_closed_fixture_read_only() {
    let dir = temp_dir("search_fixture");
    fs::create_dir_all(dir.join("logs")).unwrap();
    fs::copy(FIXTURE, dir.join("logs/1970-01-01.sqlite")).unwrap();
    assert!(!dir.join("logs/1970-01-01.sqlite-wal").exists());

    let store = SqliteStore::open(&dir).unwrap();
    let found = pages(&store, &query(0, DAY), 100);
    assert_eq!(times(&found), (1..=12).rev().collect::<Vec<u64>>());
}

#[test]
fn search_reads_while_the_writer_holds_the_file() {
    let dir = temp_dir("search_concurrent");
    let mut writer = SqliteStore::open(&dir).unwrap();
    writer
        .append(&[record(1, &attrs("svc")), record(2, &attrs("svc"))])
        .unwrap();

    let reader = SqliteStore::open(&dir).unwrap();
    assert_eq!(times(&pages(&reader, &query(0, 100), 10)), [2, 1]);
    writer.append(&[record(3, &attrs("svc"))]).unwrap();
    assert_eq!(times(&pages(&reader, &query(0, 100), 10)), [3, 2, 1]);
}

#[test]
fn search_never_writes() {
    let dir = temp_dir("search_readonly");
    let mut store = SqliteStore::open(&dir).unwrap();
    store.append(&[record(1, &attrs("svc"))]).unwrap();
    drop(store);
    let path = dir.join("logs/1970-01-01.sqlite");
    let before = fs::metadata(&path).unwrap();

    let store = SqliteStore::open(&dir).unwrap();
    assert_eq!(pages(&store, &query(0, 100), 10)[0].records.len(), 1);
    let after = fs::metadata(&path).unwrap();
    assert_eq!(before.len(), after.len());
    assert_eq!(before.modified().unwrap(), after.modified().unwrap());
}

#[test]
fn search_finds_a_record_stamped_i64_max() {
    let dir = temp_dir("search_max");
    let mut store = SqliteStore::open(&dir).unwrap();
    let max = i64::MAX as u64;
    store
        .append(&[
            LogRecord {
                observed_time_unix_nano: 0,
                ..record(max, &attrs("svc"))
            },
            record(1, &attrs("svc")),
        ])
        .unwrap();

    let found = pages(&store, &query(0, u64::MAX), 1);
    assert_eq!(times(&found), [max, 1]);
}

#[test]
fn cancelled_search_returns_early() {
    let dir = temp_dir("search_cancel");
    let mut store = SqliteStore::open(&dir).unwrap();
    let records: Vec<_> = (1..=10).map(|t| record(t, &attrs("svc"))).collect();
    store.append(&records).unwrap();

    let calls = std::cell::Cell::new(0);
    let page = store
        .search(&query(0, 100), 100, None, DEFAULT_BUDGET, || {
            calls.set(calls.get() + 1);
            calls.get() > 3
        })
        .unwrap();
    assert!(page.records.is_empty());
    assert!(page.next.is_none());
    assert_eq!(calls.get(), 4);
}

fn rated(time: u64, severity: i32) -> LogRecord {
    LogRecord {
        severity_number: severity,
        ..tagged(time, "x")
    }
}

fn counts(total: u64, at_least: [u64; 6]) -> SeverityCounts {
    SeverityCounts { total, at_least }
}

fn filters(store: &SqliteStore, query: &Query, budget: Budget) -> FilterCounts {
    store.count_filters(query, budget, || false).unwrap()
}

fn severities(store: &SqliteStore, query: &Query, budget: Budget) -> (SeverityCounts, bool) {
    let found = filters(store, query, budget);
    (found.severity, found.partial)
}

fn rated_store(name: &str, rows: &[(u64, i32)]) -> (TempDir, SqliteStore) {
    let root = temp_dir(name);
    let mut store = SqliteStore::open(&root).unwrap();
    let records: Vec<_> = rows.iter().map(|&(t, s)| rated(t, s)).collect();
    store.append(&records).unwrap();
    (root, store)
}

#[test]
fn severity_counts_match_search_for_every_level() {
    let dir = temp_dir("sev_parity");
    let mut store = SqliteStore::open(&dir).unwrap();
    let (start, end) = (DAY - 5, DAY + 50);
    let kept = |time, severity| LogRecord {
        severity_number: severity,
        ..record(time, &attrs("a"))
    };
    let mut records = vec![
        kept(start, 17),
        kept(end, 17),
        kept(DAY - 4, 13),
        kept(DAY + 1, 12),
        kept(DAY + 2, 0),
        kept(DAY + 10, 9),
        kept(DAY + 10, 21),
    ];
    records.push(LogRecord {
        severity_number: 21,
        ..record(DAY + 3, &attrs("b"))
    });
    records.push(LogRecord {
        severity_number: 21,
        body: Some(AnyValue::String("other".into())),
        ..record(DAY + 4, &attrs("a"))
    });
    records.push(LogRecord {
        severity_number: 21,
        attributes: vec![kv("k", Some(AnyValue::Int(8)))],
        ..record(DAY + 5, &attrs("a"))
    });
    store.append(&records).unwrap();
    let filtered = Query {
        service: Some("a".into()),
        text: Some("MSG".into()),
        attributes: vec![("k".into(), AnyValue::Int(7))],
        ..query(start, end)
    };

    let (found, partial) = severities(&store, &filtered, DEFAULT_BUDGET);
    assert_eq!(found, counts(6, [5, 5, 5, 3, 2, 1]));
    assert!(!partial);
    for (index, level) in Severity::ALL.into_iter().enumerate() {
        let searched = Query {
            min_severity_number: Some(level.number()),
            ..filtered.clone()
        };
        let rows: usize = pages_with(&store, &searched, 1, DEFAULT_BUDGET)
            .iter()
            .map(|page| page.records.len())
            .sum();
        assert_eq!(found.at_least[index], rows as u64);
    }
    let rows: usize = pages_with(&store, &filtered, 1, DEFAULT_BUDGET)
        .iter()
        .map(|page| page.records.len())
        .sum();
    assert_eq!(found.total, rows as u64);
}

#[test]
fn filter_counts_match_search_for_every_service() {
    let dir = temp_dir("svc_parity");
    let mut store = SqliteStore::open(&dir).unwrap();
    let (start, end) = (DAY - 5, DAY + 50);
    let row = |time, service: Option<&str>, severity| LogRecord {
        severity_number: severity,
        resource_attributes: service.map_or_else(|| Arc::from(Vec::new()), attrs),
        ..record(time, &attrs("unused"))
    };
    let mut records = vec![
        row(DAY - 4, Some("a"), 17),
        row(DAY + 1, Some("a"), 17),
        row(DAY + 2, Some("a"), 13),
        row(DAY + 3, Some("a"), 9),
        row(DAY + 10, Some("a"), 21),
        row(DAY + 11, Some("b"), 17),
        row(DAY + 12, Some("b"), 13),
        row(DAY + 14, Some("c"), 9),
        row(DAY + 15, None, 17),
    ];
    records.push(LogRecord {
        body: Some(AnyValue::String("other".into())),
        ..row(DAY + 13, Some("b"), 21)
    });
    store.append(&records).unwrap();
    let filtered = Query {
        service: Some("a".into()),
        min_severity_number: Some(13),
        text: Some("MSG".into()),
        ..query(start, end)
    };

    let found = filters(&store, &filtered, DEFAULT_BUDGET);
    assert_eq!(found.severity, counts(5, [5, 5, 5, 4, 3, 1]));
    assert_eq!(
        found.services,
        ServiceCounts {
            total: 7,
            top: vec![("a".into(), 4), ("b".into(), 2)],
            more: false
        }
    );
    let rows = |q: &Query| -> u64 {
        pages_with(&store, q, 1, DEFAULT_BUDGET)
            .iter()
            .map(|page| page.records.len() as u64)
            .sum()
    };
    for (name, count) in &found.services.top {
        let searched = Query {
            service: Some(name.clone()),
            ..filtered.clone()
        };
        assert_eq!(rows(&searched), *count, "{name}");
    }
    let any = Query {
        service: None,
        ..filtered
    };
    assert_eq!(rows(&any), found.services.total);
}

#[test]
fn filter_counts_step_every_filter_newest_first() {
    const SEC: i64 = 1_000_000_000;
    let dir = temp_dir("step_parity");
    let mut store = SqliteStore::open(&dir).unwrap();
    let at = |seconds: i64| DAY.checked_add_signed(seconds * SEC).unwrap();
    let row = |seconds, service, severity, body: &str| LogRecord {
        severity_number: severity,
        body: Some(AnyValue::String(body.into())),
        ..record(at(seconds), &attrs(service))
    };
    store
        .append(&[
            row(-20, "a", 17, "msg"),
            row(-1, "a", 13, "msg"),
            row(0, "a", 9, "msg"),
            row(1, "a", 21, "msg"),
            row(4, "b", 21, "msg"),
            row(5, "a", 13, "other"),
            row(10, "a", 17, "msg"),
            row(20, "a", 21, "msg"),
        ])
        .unwrap();
    let filtered = Query {
        service: Some("a".into()),
        min_severity_number: Some(13),
        text: Some("MSG".into()),
        ..query(at(-30), at(30))
    };

    let found = filters(&store, &filtered, DEFAULT_BUDGET).steps;
    let mut expected = vec![Some((0, 0)); 60];
    for (step, counts) in [
        (10, (1, 1)),
        (29, (1, 0)),
        (31, (1, 1)),
        (40, (1, 1)),
        (50, (1, 1)),
    ] {
        expected[step] = Some(counts);
    }
    assert_eq!(found.steps, expected);
    let rows = |q: &Query| -> u64 {
        pages_with(&store, q, 1, DEFAULT_BUDGET)
            .iter()
            .map(|page| u64::try_from(page.records.len()).unwrap())
            .sum()
    };
    let errors = Query {
        min_severity_number: Some(17),
        ..filtered.clone()
    };
    assert_eq!(
        (found.total, found.errors),
        (rows(&filtered), rows(&errors))
    );
    assert_eq!((found.total, found.errors), (5, 4));

    // The third examined row is rejected by its text, so only the oldest examined row, not the
    // oldest counted one, puts the boundary at its Step.
    let budget = Budget {
        rows: 3,
        ..UNLIMITED
    };
    let found = filters(&store, &filtered, budget);
    assert!(found.partial);
    let mut expected = vec![None; 35];
    expected.extend(vec![Some((0, 0)); 25]);
    expected[40] = Some((1, 1));
    expected[50] = Some((1, 1));
    assert_eq!(found.steps.steps, expected);
    assert_eq!((found.steps.total, found.steps.errors), (2, 2));
}

#[test]
fn severity_counts_stop_at_the_row_budget() {
    let rejected = |time, severity| LogRecord {
        attributes: vec![kv("k", Some(AnyValue::Int(8)))],
        ..rated(time, severity)
    };
    // Newest first: 50, 40 (rejected), then two rows at 30 where the higher rowid comes first.
    let (_dir, mut store) = rated_store("sev_rows", &[(10, 9), (30, 13), (30, 17)]);
    store.append(&[rejected(40, 21), rated(50, 21)]).unwrap();
    let filtered = Query {
        attributes: vec![("k".into(), AnyValue::Int(7))],
        ..query(0, 100)
    };
    let budget = Budget {
        rows: 3,
        ..UNLIMITED
    };
    let found = filters(&store, &filtered, budget);
    assert!(found.partial);
    assert_eq!(found.severity, counts(2, [2, 2, 2, 2, 2, 1]));
    assert_eq!(found.services.total, 2);
}

#[test]
fn severity_counts_know_when_the_budget_ended_exactly() {
    let (_dir, mut store) = rated_store(
        "sev_exact",
        &[(DAY + 1, 9), (DAY + 2, 13), (DAY + 3, 17), (5, 21)],
    );
    let budget = Budget {
        rows: 3,
        ..UNLIMITED
    };
    // The day 0 file is in the window but its only row is before the start.
    let all = query(100, 3 * DAY);
    let exact = counts(3, [3, 3, 3, 2, 1, 0]);
    assert_eq!(severities(&store, &all, budget), (exact, false));

    store.append(&[rated(200, 21)]).unwrap();
    assert_eq!(severities(&store, &all, budget), (exact, true));
}

#[test]
fn severity_counts_charge_rejected_rows_to_the_bytes_budget() {
    let heavy = |time, severity, k| LogRecord {
        body: Some(AnyValue::String("x".repeat(1000))),
        attributes: vec![kv("k", Some(AnyValue::Int(k)))],
        ..rated(time, severity)
    };
    // Each heavy row is a little over 1000 bytes, far below 2000.
    let (_dir, mut store) = rated_store("sev_bytes", &[]);
    store
        .append(&[
            rated(1, 5),
            heavy(2, 9, 7),
            heavy(3, 13, 8),
            heavy(4, 17, 7),
        ])
        .unwrap();
    let filtered = Query {
        attributes: vec![("k".into(), AnyValue::Int(7))],
        ..query(0, 100)
    };
    let budget = Budget {
        examined_bytes: 1500,
        ..UNLIMITED
    };
    // The rejected row at time 3 spends the budget, so the lookahead fetches the row at
    // time 2 without decoding or counting it.
    assert_eq!(
        severities(&store, &filtered, budget),
        (counts(1, [1, 1, 1, 1, 1, 0]), true)
    );
}

#[test]
fn cancelled_severity_counts_are_empty() {
    // A newer day file that cannot be opened: a cancelled read must not touch it.
    let (_dir, store) = rated_store("sev_cancel", &[(1, 5), (2, 9), (3, 13)]);
    fs::write(
        logs_dir(&store).join("1970-01-02.sqlite"),
        b"not a database",
    )
    .unwrap();
    let all = query(0, 2 * DAY);
    assert_eq!(
        store.count_filters(&all, UNLIMITED, || true).unwrap(),
        FilterCounts::default()
    );

    let (_dir, store) = rated_store("sev_cancel_row", &[(1, 5), (2, 9), (3, 13)]);
    let calls = std::cell::Cell::new(0);
    let after_a_row = store
        .count_filters(&query(0, 100), UNLIMITED, || {
            calls.set(calls.get() + 1);
            calls.get() > 2
        })
        .unwrap();
    assert_eq!(after_a_row, FilterCounts::default());
    assert_eq!(calls.get(), 3);
}

#[test]
fn severity_counts_of_an_empty_window_are_zero() {
    let (_dir, store) = rated_store("sev_empty", &[(DAY + 1, 9)]);
    let found = filters(&store, &query(5 * DAY, 6 * DAY), DEFAULT_BUDGET);
    assert_eq!(found.steps.steps, vec![Some((0, 0)); 48]);
    assert_eq!(
        found,
        FilterCounts {
            steps: found.steps.clone(),
            ..FilterCounts::default()
        }
    );
    assert_eq!(
        filters(&store, &query(u64::MAX - 1, u64::MAX), DEFAULT_BUDGET),
        FilterCounts::default()
    );
}

fn logs_dir(store: &SqliteStore) -> PathBuf {
    store.root.join("logs")
}

fn put(dir: &Path, file: &str) {
    fs::write(dir.join(file), b"x").unwrap();
}

fn put_days(dir: &Path, days: &[u64]) {
    for index in days {
        put(dir, &format!("{}.sqlite", day_name(*index)));
    }
}

fn mains(dir: &Path) -> Vec<u64> {
    let mut found: Vec<u64> = fs::read_dir(dir)
        .unwrap()
        .filter_map(|entry| {
            let name = entry.unwrap().file_name().into_string().unwrap();
            day_index(name.strip_suffix(".sqlite")?)
        })
        .collect();
    found.sort_unstable();
    found
}

fn names(dir: &Path) -> Vec<String> {
    let mut found: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    found.sort();
    found
}

/// Sidecars come and go with open connections, so only the day files count.
fn day_files(dir: &Path) -> Vec<String> {
    let mut found = names(dir);
    found.retain(|name| name.ends_with(".sqlite"));
    found
}

fn drop_logs(store: &mut SqliteStore, day: u64) {
    store.drop_day(Signal::Logs, day).unwrap();
}

fn stored_day(day: u64, has_main: bool) -> StoredDay {
    StoredDay { day, has_main }
}

#[test]
fn day_index_round_trips() {
    assert_eq!(day_index("1970-01-01"), Some(0));
    for index in [1, 59, 11_016, 20_000, 2_932_896] {
        assert_eq!(day_index(&day_name(index)), Some(index));
    }
}

#[test]
fn day_index_rejects_everything_else() {
    for stem in [
        "",
        "1969-12-31",
        "2026-13-01",
        "2026-02-30",
        "2026-00-10",
        "1970-1-01",
        "1970-01-011",
        "+970-01-01",
        "1970/01/01",
        "\u{ff11}970-01-01",
        "1970-01-01 ",
    ] {
        assert_eq!(day_index(stem), None, "{stem}");
    }
}

#[test]
fn sidecars_of_an_expired_day_go_with_it() {
    let root = temp_dir("drop_sidecars");
    let mut store = SqliteStore::open(&root).unwrap();
    let dir = logs_dir(&store);
    put_days(&dir, &[0, 10]);
    for ext in SIDECAR_EXTS {
        put(&dir, &format!("1970-01-01.{ext}"));
    }
    drop_logs(&mut store, 0);
    assert_eq!(names(&dir), ["1970-01-11.sqlite"]);
}

#[test]
fn files_not_owned_are_untouched() {
    let root = temp_dir("drop_not_owned");
    let mut store = SqliteStore::open(&root).unwrap();
    let dir = logs_dir(&store);
    put_days(&dir, &[0, 10]);
    for file in [
        "notes.txt",
        "2026-13-01.sqlite",
        "1970-1-01.sqlite",
        "x.sqlite.bak",
        "1970-01-01.sqlite.bak",
    ] {
        put(&dir, file);
    }
    fs::create_dir(dir.join("1970-01-02.sqlite")).unwrap();
    #[cfg(unix)]
    {
        put(&dir, "target.bin");
        std::os::unix::fs::symlink(dir.join("target.bin"), dir.join("1970-01-03.sqlite")).unwrap();
    }
    let mut expected = names(&dir);
    expected.retain(|name| name != "1970-01-01.sqlite");
    let days = store.stored_days(Signal::Logs).unwrap();
    let days: Vec<_> = days.iter().map(|stored| stored.day).collect();
    assert_eq!(days, [0, 10]);
    drop_logs(&mut store, 0);
    assert_eq!(names(&dir), expected);
    assert!(dir.join("1970-01-02.sqlite").is_dir());
}

#[test]
fn owned_sidecar_beside_a_symlinked_main_is_removed_alone() {
    let root = temp_dir("drop_symlink_main");
    let mut store = SqliteStore::open(&root).unwrap();
    let dir = logs_dir(&store);
    put_days(&dir, &[10]);
    put(&dir, "1970-01-01.sqlite-wal");
    #[cfg(unix)]
    {
        put(&dir, "target.bin");
        std::os::unix::fs::symlink(dir.join("target.bin"), dir.join("1970-01-01.sqlite")).unwrap();
    }
    assert_eq!(
        store.stored_days(Signal::Logs).unwrap(),
        [stored_day(0, false), stored_day(10, true)]
    );
    drop_logs(&mut store, 0);
    assert!(!dir.join("1970-01-01.sqlite-wal").exists());
    #[cfg(unix)]
    assert!(
        fs::symlink_metadata(dir.join("1970-01-01.sqlite"))
            .unwrap()
            .is_symlink()
    );
}

#[test]
fn owned_sidecar_beside_a_main_directory_is_removed_alone() {
    let root = temp_dir("drop_dir_main");
    let mut store = SqliteStore::open(&root).unwrap();
    let dir = logs_dir(&store);
    put_days(&dir, &[10]);
    put(&dir, "1970-01-01.sqlite-wal");
    fs::create_dir(dir.join("1970-01-01.sqlite")).unwrap();
    drop_logs(&mut store, 0);
    assert!(!dir.join("1970-01-01.sqlite-wal").exists());
    assert!(dir.join("1970-01-01.sqlite").is_dir());
}

#[test]
fn absent_signal_dir_is_left_absent() {
    let root = temp_dir("drop_absent");
    let mut store = SqliteStore::open(&root).unwrap();
    fs::remove_dir(root.join("traces")).unwrap();
    assert_eq!(store.stored_days(Signal::Traces).unwrap(), []);
    store.drop_day(Signal::Traces, 0).unwrap();
    assert!(!root.join("traces").exists());
}

#[test]
fn open_creates_the_traces_directory() {
    let root = temp_dir("open_traces_dir");
    SqliteStore::open(&root).unwrap();
    assert!(root.join("traces").is_dir());
}

#[test]
fn open_creates_the_metrics_directory() {
    let root = temp_dir("open_metrics_dir");
    SqliteStore::open(&root).unwrap();
    assert!(root.join("metrics").is_dir());
}

#[test]
fn dropping_twice_is_idempotent() {
    let root = temp_dir("drop_idempotent");
    let mut store = SqliteStore::open(&root).unwrap();
    let dir = logs_dir(&store);
    put_days(&dir, &[0, 10]);
    drop_logs(&mut store, 0);
    drop_logs(&mut store, 0);
    assert_eq!(mains(&dir), [10]);
}

#[test]
fn dropped_day_is_written_fresh_after_eviction() {
    let root = temp_dir("drop_evict");
    let mut store = SqliteStore::open(&root).unwrap();
    let dir = logs_dir(&store);
    let resource = attrs("svc");
    store.append(&[record(10, &resource)]).unwrap();
    put_days(&dir, &[10]);
    drop_logs(&mut store, 0);
    store.append(&[record(20, &resource)]).unwrap();
    assert_eq!(store.scan(0..100).unwrap(), [record(20, &resource)]);
}

#[test]
fn stale_sidecars_are_cleared_before_a_day_is_recreated() {
    let root = temp_dir("stale_wal");
    let mut store = SqliteStore::open(&root).unwrap();
    let dir = logs_dir(&store);
    put(&dir, "1970-01-01.sqlite-wal");
    fs::write(dir.join("1970-01-01.sqlite-shm"), b"garbage garbage").unwrap();
    fs::write(dir.join("1970-01-01.sqlite-wal"), b"garbage garbage").unwrap();
    let resource = attrs("svc");
    store.append(&[record(10, &resource)]).unwrap();
    assert_eq!(store.scan(0..100).unwrap(), [record(10, &resource)]);
    let wal = fs::read(dir.join("1970-01-01.sqlite-wal")).unwrap();
    assert!(!wal.windows(7).any(|window| window == b"garbage"));
}

fn leave_orphans(name: &str) -> (TempDir, SqliteStore, PathBuf) {
    let root = temp_dir(name);
    let store = SqliteStore::open(&root).unwrap();
    let dir = logs_dir(&store);
    put_days(&dir, &[10]);
    put(&dir, "1970-01-01.sqlite-wal");
    put(&dir, "1970-01-01.sqlite-shm");
    (root, store, dir)
}

#[test]
fn pass_after_an_interrupted_drop_removes_the_orphans() {
    let (_root, mut store, dir) = leave_orphans("crash_pass");
    drop_logs(&mut store, 0);
    assert_eq!(names(&dir), ["1970-01-11.sqlite"]);
}

#[test]
fn append_after_an_interrupted_drop_ignores_the_orphans() {
    let (_root, mut store, _) = leave_orphans("crash_append");
    let resource = attrs("svc");
    store.append(&[record(20, &resource)]).unwrap();
    assert_eq!(store.scan(0..100).unwrap(), [record(20, &resource)]);
}

#[test]
fn non_regular_sidecar_blocks_creating_the_day() {
    let root = temp_dir("sidecar_dir");
    let mut store = SqliteStore::open(&root).unwrap();
    let dir = logs_dir(&store);
    fs::create_dir(dir.join("1970-01-01.sqlite-wal")).unwrap();
    let resource = attrs("svc");
    assert!(store.append(&[record(10, &resource)]).is_err());
    assert!(!dir.join("1970-01-01.sqlite").exists());
}

#[test]
fn missing_signal_dirs_are_skipped() {
    let root = temp_dir("oldest_missing");
    let store = SqliteStore::open(&root).unwrap();
    for signal in Signal::ALL {
        assert_eq!(store.stored_days(signal).unwrap(), []);
    }
}

#[test]
fn stored_days_lists_future_and_sidecar_only_days_oldest_first() {
    let root = temp_dir("stored_days");
    let store = SqliteStore::open(&root).unwrap();
    let dir = logs_dir(&store);
    put_days(&dir, &[100_000, 10]);
    put(&dir, "1970-01-01.sqlite-wal");
    assert_eq!(
        store.stored_days(Signal::Logs).unwrap(),
        [
            stored_day(0, false),
            stored_day(10, true),
            stored_day(100_000, true)
        ]
    );
}

#[test]
fn foreign_entries_of_an_old_day_stay() {
    let root = temp_dir("oldest_foreign");
    let mut store = SqliteStore::open(&root).unwrap();
    let dir = logs_dir(&store);
    put_days(&dir, &[0, 10]);
    put(&dir, "1970-01-01.sqlite.bak");
    put(&dir, "1970-01-01.txt");
    put(&dir, "1970-1-01.sqlite");
    put(&dir, "x1970-01-01.sqlite");
    put(&dir, "target.bin");
    fs::create_dir(dir.join("1970-01-01.sqlite-wal")).unwrap();
    std::os::unix::fs::symlink(dir.join("target.bin"), dir.join("1970-01-01.sqlite-shm")).unwrap();
    store.drop_day(Signal::Logs, 0).unwrap();
    assert_eq!(
        names(&dir),
        [
            "1970-01-01.sqlite-shm",
            "1970-01-01.sqlite-wal",
            "1970-01-01.sqlite.bak",
            "1970-01-01.txt",
            "1970-01-11.sqlite",
            "1970-1-01.sqlite",
            "target.bin",
            "x1970-01-01.sqlite",
        ]
    );
}

#[test]
fn orphan_sidecars_of_an_old_day_are_removed() {
    let root = temp_dir("oldest_orphans");
    let mut store = SqliteStore::open(&root).unwrap();
    let dir = logs_dir(&store);
    put_days(&dir, &[10]);
    put(&dir, "1970-01-01.sqlite-wal");
    put(&dir, "1970-01-01.sqlite-shm");
    store.drop_day(Signal::Logs, 0).unwrap();
    assert_eq!(names(&dir), ["1970-01-11.sqlite"]);
}

#[test]
fn append_for_today_works_after_a_drop() {
    let root = temp_dir("oldest_append");
    let mut store = SqliteStore::open(&root).unwrap();
    let resource = attrs("svc");
    let today = record(10 * DAY + 1, &resource);
    store
        .append(&[record(8 * DAY, &resource), record(9 * DAY, &resource)])
        .unwrap();
    drop_logs(&mut store, 8);
    store.append(std::slice::from_ref(&today)).unwrap();
    drop_logs(&mut store, 9);
    assert_eq!(store.scan(0..11 * DAY).unwrap(), [today]);
}

#[test]
fn counters_become_df_style_usage() {
    let usage = usage_from_counters(100, 40, 30, 4096).unwrap();
    assert_eq!(usage.used_bytes, 60 * 4096);
    assert_eq!(usage.available_bytes, 30 * 4096);
}

#[test]
fn impossible_counters_are_errors() {
    assert!(usage_from_counters(100, 40, 30, 0).is_err());
    assert!(usage_from_counters(0, 0, 0, 4096).is_err());
    assert!(usage_from_counters(100, 101, 0, 4096).is_err());
}

#[test]
fn available_above_free_is_tolerated() {
    let usage = usage_from_counters(100, 40, 50, 1).unwrap();
    assert_eq!(usage.available_bytes, 50);
}

#[test]
fn large_counters_do_not_overflow_or_they_error() {
    let usage = usage_from_counters(u64::MAX / 4096, 0, 0, 4096).unwrap();
    assert!(usage.used_bytes > 0);
    assert!(usage_from_counters(u64::MAX, 0, 0, 2).is_err());
}

#[test]
fn real_directory_reports_usage() {
    let dir = temp_dir("statvfs");
    fs::create_dir_all(&*dir).unwrap();
    let usage = statvfs_usage(&dir).unwrap();
    assert!(usage.used_bytes + usage.available_bytes > 0);
}

#[test]
fn missing_directory_is_an_error() {
    let missing = temp_dir("statvfs_missing").join("nope");
    assert!(statvfs_usage(&missing).is_err());
}

fn drop_through_port(store: &SqliteLogStore, days: u32, now: u64) {
    let config = telemetry::Config {
        logs_retention_days: days,
        metrics_retention_days: days,
        traces_retention_days: days,
        ..telemetry::Config::default()
    };
    block_on(telemetry::Retention::new(store.clone(), config).run(now)).unwrap();
}

/// A disk that stays above any cap, so one pass deletes every day the rules allow.
struct FullDisk;

impl telemetry::DiskSpace for FullDisk {
    async fn usage(&self) -> Result<telemetry::DiskUsage, telemetry::Error> {
        Ok(telemetry::DiskUsage {
            used_bytes: 90,
            available_bytes: 10,
        })
    }
}

fn cap_pass(store: &SqliteLogStore, now: u64) {
    block_on(telemetry::DiskCap::new(store.clone(), FullDisk, 80).enforce(now)).unwrap();
}

fn scan_days(store: &SqliteLogStore, end: u64) -> Result<Page, QueryError> {
    block_on(telemetry::LogStore::scan(store, query(0, end), 1000, None))
}

#[test]
fn port_drops_old_days_and_keeps_recent_ones() {
    let root = temp_dir("port_drop");
    let store = SqliteLogStore::start(&root).unwrap();
    let resource = attrs("svc");
    let records = vec![record(10, &resource), record(10 * DAY + 1, &resource)];
    block_on(telemetry::LogStore::append(&store, records, 0)).unwrap();

    drop_through_port(&store, 5, 10 * DAY + 2);

    let page = scan_days(&store, 11 * DAY).unwrap();
    let times: Vec<_> = page.records.iter().map(|r| r.time_unix_nano).collect();
    assert_eq!(times, [10 * DAY + 1]);
}

#[test]
fn dead_writer_cannot_drop() {
    let (jobs, queue) = mpsc::channel(1);
    drop(queue);
    let (reads, _) = mpsc::channel(1);
    let store = SqliteLogStore {
        jobs,
        reads,
        data_dir: Arc::from(Path::new(".")),
    };
    assert!(matches!(
        block_on(telemetry::PartitionStore::drop_day(&store, Signal::Logs, 5)),
        Err(telemetry::Error::StorageUnavailable)
    ));
}

#[test]
fn port_drops_the_oldest_day_but_never_today() {
    let root = temp_dir("port_oldest");
    let store = SqliteLogStore::start(&root).unwrap();
    let resource = attrs("svc");
    let now = 10 * DAY + 2;
    let records = vec![record(10, &resource), record(10 * DAY + 1, &resource)];
    block_on(telemetry::LogStore::append(&store, records, 0)).unwrap();

    cap_pass(&store, now);

    let page = scan_days(&store, 11 * DAY).unwrap();
    let times: Vec<_> = page.records.iter().map(|r| r.time_unix_nano).collect();
    assert_eq!(times, [10 * DAY + 1]);
}

#[test]
fn port_drops_yesterday_right_after_midnight() {
    let root = temp_dir("port_yesterday");
    let store = SqliteLogStore::start(&root).unwrap();
    let resource = attrs("svc");
    let records = vec![record(9 * DAY + 1, &resource)];
    block_on(telemetry::LogStore::append(&store, records, 0)).unwrap();

    let now = 10 * DAY + 5;
    cap_pass(&store, now);

    assert!(scan_days(&store, 11 * DAY).unwrap().records.is_empty());
}

#[test]
fn port_refuses_the_newest_day_after_a_clock_jump() {
    let root = temp_dir("port_clock_jump");
    let store = SqliteLogStore::start(&root).unwrap();
    let resource = attrs("svc");
    let now = 1000 * DAY;
    let records = vec![
        record(9 * DAY + 1, &resource),
        record(10 * DAY + 1, &resource),
    ];
    block_on(telemetry::LogStore::append(&store, records, 0)).unwrap();

    cap_pass(&store, now);

    let page = scan_days(&store, 11 * DAY).unwrap();
    let times: Vec<_> = page.records.iter().map(|r| r.time_unix_nano).collect();
    assert_eq!(times, [10 * DAY + 1]);
}

#[test]
fn dead_writer_cannot_list_days() {
    let (jobs, queue) = mpsc::channel(1);
    drop(queue);
    let (reads, _) = mpsc::channel(1);
    let store = SqliteLogStore {
        jobs,
        reads,
        data_dir: Arc::from(Path::new(".")),
    };
    assert!(matches!(
        block_on(telemetry::PartitionStore::stored_days(&store, Signal::Logs)),
        Err(telemetry::Error::StorageUnavailable)
    ));
}

#[test]
fn refused_pass_resolves_ok_and_deletes_nothing() {
    let root = temp_dir("port_refused");
    let store = SqliteLogStore::start(&root).unwrap();
    let resource = attrs("svc");
    block_on(telemetry::LogStore::append(
        &store,
        vec![record(10, &resource)],
        0,
    ))
    .unwrap();

    drop_through_port(&store, 100, 200 * DAY);

    assert_eq!(scan_days(&store, DAY).unwrap().records.len(), 1);
}

#[test]
fn searches_never_see_half_a_dropped_day() {
    use std::sync::atomic::{AtomicBool, Ordering};

    let root = temp_dir("drop_stress");

    let store = SqliteLogStore::start(&root).unwrap();
    let now: u64 = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos()
        .try_into()
        .unwrap();
    let end = now + DAY;
    let resource = attrs("svc");
    block_on(telemetry::LogStore::append(
        &store,
        vec![record(now, &resource)],
        0,
    ))
    .unwrap();

    let stop = Arc::new(AtomicBool::new(false));
    let searcher = {
        let (store, stop) = (store.clone(), Arc::clone(&stop));
        thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                let page = scan_days(&store, end).unwrap();
                let old = page
                    .records
                    .iter()
                    .filter(|r| r.time_unix_nano < DAY)
                    .count();
                assert!(old == 0 || old == 2, "saw {old} records of the old day");
                assert!(page.records.len() > old, "today record missing");
            }
        })
    };
    for _ in 0..50 {
        let batch = vec![
            record(10, &resource),
            record(20, &resource),
            record(now, &resource),
        ];
        block_on(telemetry::LogStore::append(&store, batch, 0)).unwrap();
        block_on(telemetry::PartitionStore::drop_day(&store, Signal::Logs, 0)).unwrap();
    }
    stop.store(true, Ordering::Relaxed);
    searcher.join().unwrap();
}

fn metric(name: &str, time: u64, resource: &Arc<[KeyValue]>, value: PointValue) -> Point {
    Point {
        name: name.into(),
        unit: "1".into(),
        resource_attributes: Arc::clone(resource),
        attributes: vec![kv("a", Some(AnyValue::Int(1)))],
        start_time_unix_nano: time.saturating_sub(1),
        time_unix_nano: time,
        flags: 0,
        value,
    }
}

fn gauge(name: &str, time: u64, resource: &Arc<[KeyValue]>) -> Point {
    metric(name, time, resource, PointValue::Gauge(Number::Int(3)))
}

fn write_points(store: &SqliteLogStore, points: Vec<Point>) {
    block_on(telemetry::MetricStore::append(store, points)).unwrap();
}

fn read_points(dir: &Path, end: u64) -> Vec<Point> {
    SqliteStore::open(dir)
        .unwrap()
        .scan_metrics(0..end)
        .unwrap()
}

fn metrics_count(dir: &Path, day: &str, table: &str) -> i64 {
    let path = dir.join("metrics").join(format!("{day}.sqlite"));
    Connection::open(path)
        .unwrap()
        .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
            row.get(0)
        })
        .unwrap()
}

fn round_trip(name: &str, value: PointValue) {
    let dir = temp_dir(name);
    let store = SqliteLogStore::start(&dir).unwrap();
    let point = metric("m", 10, &attrs("svc"), value);
    write_points(&store, vec![point.clone()]);
    assert_eq!(read_points(&dir, 100), [point]);
}

#[test]
fn gauges_round_trip() {
    round_trip("metric_gauge_int", PointValue::Gauge(Number::Int(-7)));
    round_trip(
        "metric_gauge_double",
        PointValue::Gauge(Number::Double(1.5)),
    );
}

#[test]
fn sums_round_trip() {
    let sum = |monotonic, temporality| PointValue::Sum {
        value: Number::Double(2.5),
        monotonic,
        temporality,
    };
    round_trip("metric_sum_cumulative", sum(true, Temporality::Cumulative));
    round_trip("metric_sum_delta", sum(false, Temporality::Delta));
}

#[test]
fn histograms_round_trip() {
    let histogram = |sum, min, max| PointValue::Histogram {
        histogram: telemetry::Histogram {
            count: 3,
            sum,
            min,
            max,
            buckets: telemetry::Buckets::new("m", vec![1, 2, 0], vec![0.5, 1.5]).unwrap(),
        },
        temporality: Temporality::Delta,
    };
    round_trip(
        "metric_hist_some",
        histogram(Some(4.5), Some(0.1), Some(2.0)),
    );
    round_trip("metric_hist_none", histogram(None, None, None));
}

#[test]
fn summaries_round_trip() {
    let summary = |quantiles| {
        PointValue::Summary(telemetry::Summary {
            count: 3,
            sum: 4.5,
            quantiles,
        })
    };
    round_trip(
        "metric_summary_some",
        summary(vec![(0.5, 1.0), (0.99, 2.5), (1.0, f64::INFINITY)]),
    );
    round_trip("metric_summary_none", summary(Vec::new()));
}

#[test]
fn nan_gauge_round_trips() {
    let dir = temp_dir("metric_nan");
    let store = SqliteLogStore::start(&dir).unwrap();
    let value = PointValue::Gauge(Number::Double(f64::NAN));
    write_points(&store, vec![metric("m", 10, &attrs("svc"), value)]);
    let points = read_points(&dir, 100);
    assert!(matches!(
        points[0].value,
        PointValue::Gauge(Number::Double(v)) if v.is_nan()
    ));
}

#[test]
fn same_metric_from_two_resources_is_two_series() {
    let dir = temp_dir("metric_resources");
    let store = SqliteLogStore::start(&dir).unwrap();
    let points = vec![gauge("m", 10, &attrs("a")), gauge("m", 11, &attrs("b"))];
    write_points(&store, points);
    assert_eq!(metrics_count(&dir, "1970-01-01", "series"), 2);
}

#[test]
fn same_series_twice_is_one_series_with_two_points() {
    let dir = temp_dir("metric_dedupe");
    let store = SqliteLogStore::start(&dir).unwrap();
    let resource = attrs("svc");
    write_points(&store, vec![gauge("m", 10, &resource)]);
    write_points(&store, vec![gauge("m", 11, &resource)]);
    assert_eq!(metrics_count(&dir, "1970-01-01", "series"), 1);
    assert_eq!(metrics_count(&dir, "1970-01-01", "points"), 2);
}

#[test]
fn different_kind_is_a_different_series() {
    let dir = temp_dir("metric_kind");
    let store = SqliteLogStore::start(&dir).unwrap();
    let resource = attrs("svc");
    let sum = PointValue::Sum {
        value: Number::Int(3),
        monotonic: true,
        temporality: Temporality::Cumulative,
    };
    let points = vec![gauge("m", 10, &resource), metric("m", 11, &resource, sum)];
    write_points(&store, points);
    assert_eq!(metrics_count(&dir, "1970-01-01", "series"), 2);
}

#[test]
fn attribute_order_does_not_split_a_series() {
    let dir = temp_dir("metric_attr_order");
    let store = SqliteLogStore::start(&dir).unwrap();
    let resource = attrs("svc");
    let mut first = gauge("m", 10, &resource);
    first.attributes = vec![kv("a", None), kv("b", None)];
    let mut second = gauge("m", 11, &resource);
    second.attributes = vec![kv("b", None), kv("a", None)];
    write_points(&store, vec![first, second]);
    assert_eq!(metrics_count(&dir, "1970-01-01", "series"), 1);
}

#[test]
fn read_back_metric_attributes_are_sorted_by_key() {
    let dir = temp_dir("metric_attr_sorted");
    let store = SqliteLogStore::start(&dir).unwrap();
    let resource: Arc<[KeyValue]> = vec![
        kv("z", None),
        kv("service.name", Some(AnyValue::String("svc".into()))),
        kv("a", None),
    ]
    .into();
    let mut point = gauge("m", 10, &resource);
    point.attributes = vec![
        kv("c", Some(AnyValue::Int(3))),
        kv("a", Some(AnyValue::Int(1))),
        kv("b", Some(AnyValue::Int(2))),
    ];
    write_points(&store, vec![point]);
    let points = read_points(&dir, 100);
    assert_eq!(points.len(), 1);
    assert_eq!(
        points[0].attributes,
        [
            kv("a", Some(AnyValue::Int(1))),
            kv("b", Some(AnyValue::Int(2))),
            kv("c", Some(AnyValue::Int(3))),
        ]
    );
    assert_eq!(
        *points[0].resource_attributes,
        [
            kv("a", None),
            kv("service.name", Some(AnyValue::String("svc".into()))),
            kv("z", None),
        ]
    );
}

#[test]
fn corrupt_histogram_buckets_fail_the_read() {
    let point = metric(
        "m",
        10,
        &attrs("svc"),
        PointValue::Histogram {
            histogram: telemetry::Histogram {
                count: 3,
                sum: None,
                min: None,
                max: None,
                buckets: telemetry::Buckets::new("m", vec![1, 2, 0], vec![0.5, 1.5]).unwrap(),
            },
            temporality: Temporality::Delta,
        },
    );
    let dir = stored("metric_hist_corrupt", vec![point]);
    // The blob declares a 3-byte packed bucket_counts, which cannot hold one fixed64 count.
    let changed = Connection::open(dir.join("metrics").join("1970-01-01.sqlite"))
        .unwrap()
        .execute("UPDATE points SET value = x'3203010203'", [])
        .unwrap();
    assert_eq!(changed, 1);
    let err = SqliteStore::open(&dir)
        .unwrap()
        .scan_metrics(0..100)
        .unwrap_err();
    assert!(matches!(err, Error::Decode(_)), "{err}");
    assert!(err.to_string().contains("bucket_counts"), "{err}");
    let query = metric_query(0, 100, 100, telemetry::Aggregation::P95);
    let err = aggregate(&dir, &query, 100).unwrap_err();
    assert!(matches!(err, Error::Decode(_)), "{err}");
    assert!(err.to_string().contains("bucket_counts"), "{err}");
}

#[test]
fn corrupt_metric_kind_fails_the_name_list_and_the_query() {
    let dir = stored("metric_kind_corrupt", vec![gauge("m", 10, &attrs("svc"))]);
    let changed = Connection::open(dir.join("metrics").join("1970-01-01.sqlite"))
        .unwrap()
        .execute("UPDATE series SET kind = 9", [])
        .unwrap();
    assert_eq!(changed, 1);
    let store = SqliteStore::open(&dir).unwrap();
    let names = store.metric_names(0..100, 10, || false).map(drop);
    let query = metric_query(0, 100, 100, telemetry::Aggregation::Max);
    let aggregated = aggregate(&dir, &query, 100).map(drop);
    let scanned = store.scan_metrics(0..100).map(drop);
    let wrong: Vec<_> = [
        ("names", names),
        ("aggregate", aggregated),
        ("scan", scanned),
    ]
    .into_iter()
    .filter(|(_, outcome)| {
        !matches!(outcome, Err(e) if e.to_string().contains("corrupt metrics row: kind"))
    })
    .collect();
    assert!(wrong.is_empty(), "no kind error from {wrong:?}");
}

#[test]
fn corrupt_metric_kind_on_a_later_day_fails_the_query() {
    let dir = stored(
        "metric_kind_corrupt_day_two",
        vec![
            gauge("m", 10, &attrs("svc")),
            gauge("m", DAY + 10, &attrs("svc")),
        ],
    );
    let changed = Connection::open(dir.join("metrics").join("1970-01-02.sqlite"))
        .unwrap()
        .execute("UPDATE series SET kind = 9", [])
        .unwrap();
    assert_eq!(changed, 1);
    let query = metric_query(0, 2 * DAY, DAY, telemetry::Aggregation::Max);
    let err = aggregate(&dir, &query, 100).unwrap_err();
    assert!(
        err.to_string().contains("corrupt metrics row: kind"),
        "{err}"
    );
}

pub(crate) fn histogram_point(
    time: u64,
    temporality: Temporality,
    counts: &[u64],
    bounds: &[f64],
) -> Point {
    metric(
        "m",
        time,
        &attrs("svc"),
        PointValue::Histogram {
            histogram: telemetry::Histogram {
                count: counts.iter().sum(),
                sum: None,
                min: None,
                max: None,
                buckets: telemetry::Buckets::new("m", counts.to_vec(), bounds.to_vec()).unwrap(),
            },
            temporality,
        },
    )
}

#[test]
fn mismatched_histogram_buckets_fail_the_read_and_the_aggregation() {
    let cases = [
        ("delta", Temporality::Delta, 0, 0),
        ("flagged", Temporality::Delta, 1, 0),
        ("baseline", Temporality::Cumulative, 0, 50),
    ];
    for (name, temporality, flags, start) in cases {
        let dir = stored(
            &format!("metric_hist_mismatch_{name}"),
            vec![histogram_point(10, temporality, &[1, 2, 0], &[0.5, 1.5])],
        );
        // Decodable protobuf whose two counts do not fit its two bounds.
        let wire = wire::Histogram {
            count: 3,
            sum: None,
            bucket_counts: vec![1, 2],
            explicit_bounds: vec![0.5, 1.5],
            min: None,
            max: None,
        };
        let changed = Connection::open(dir.join("metrics").join("1970-01-01.sqlite"))
            .unwrap()
            .execute(
                "UPDATE points SET value = ?1, flags = ?2, bounds = NULL",
                rusqlite::params![wire.encode_to_vec(), flags],
            )
            .unwrap();
        assert_eq!(changed, 1);
        let scanned = SqliteStore::open(&dir).unwrap().scan_metrics(0..100);
        let query = metric_query(start, 100, 50, telemetry::Aggregation::P95);
        let aggregated = aggregate(&dir, &query, 100);
        for (what, result) in [
            ("scan", scanned.map(|_| ())),
            ("aggregate", aggregated.map(|_| ())),
        ] {
            let err = result.unwrap_err();
            assert!(
                matches!(&err, Error::Query(QueryError::BucketMismatch(m))
                    if (m.metric.as_str(), m.bucket_counts, m.explicit_bounds) == ("m", 2, 2)),
                "{name} {what}: {err}"
            );
        }
    }
}

#[test]
fn a_histogram_without_buckets_reads_back_and_aggregates() {
    let point = histogram_point(10, Temporality::Delta, &[], &[]);
    let dir = stored("metric_hist_no_buckets", vec![point.clone()]);
    let read = SqliteStore::open(&dir)
        .unwrap()
        .scan_metrics(0..100)
        .unwrap();
    assert_eq!(read, vec![point]);
    let query = metric_query(0, 100, 100, telemetry::Aggregation::P95);
    aggregate(&dir, &query, 100).unwrap();
}

#[test]
fn batch_across_midnight_writes_a_series_in_each_day() {
    let dir = temp_dir("metric_midnight");
    let store = SqliteLogStore::start(&dir).unwrap();
    let resource = attrs("svc");
    write_points(
        &store,
        vec![gauge("m", DAY - 1, &resource), gauge("m", DAY, &resource)],
    );
    assert_eq!(metrics_count(&dir, "1970-01-01", "series"), 1);
    assert_eq!(metrics_count(&dir, "1970-01-02", "series"), 1);
    assert_eq!(read_points(&dir, 2 * DAY).len(), 2);
}

#[test]
fn series_id_is_pinned() {
    let point = gauge("m", 10, &attrs("svc"));
    let id = series_id(
        &point,
        &encode_sorted(&point.resource_attributes),
        &encode_sorted(&point.attributes),
    );
    assert_eq!(id, -4_574_896_864_088_027_000);
}

#[test]
fn port_drops_old_metric_days_and_keeps_today() {
    let dir = temp_dir("metric_port_drop");
    let store = SqliteLogStore::start(&dir).unwrap();
    let resource = attrs("svc");
    let points = vec![
        gauge("m", 10, &resource),
        gauge("m", 10 * DAY + 1, &resource),
    ];
    write_points(&store, points);
    drop_through_port(&store, 5, 10 * DAY + 2);
    assert_eq!(mains(&dir.join("metrics")), [10]);
}

#[test]
fn port_drops_the_oldest_metric_day() {
    let dir = temp_dir("metric_port_oldest");
    let store = SqliteLogStore::start(&dir).unwrap();
    let resource = attrs("svc");
    let points = vec![
        gauge("m", 10, &resource),
        gauge("m", 10 * DAY + 1, &resource),
    ];
    write_points(&store, points);
    let now = 10 * DAY + 2;
    cap_pass(&store, now);
    assert_eq!(mains(&dir.join("metrics")), [10]);
}

#[test]
fn dead_writer_cannot_append_metrics() {
    let (jobs, queue) = mpsc::channel(1);
    drop(queue);
    let (reads, _) = mpsc::channel(1);
    let store = SqliteLogStore {
        jobs,
        reads,
        data_dir: Arc::from(Path::new(".")),
    };
    let points = vec![gauge("m", 1, &attrs("svc"))];
    assert!(matches!(
        block_on(telemetry::MetricStore::append(&store, points)),
        Err(telemetry::Error::StorageUnavailable)
    ));
}

#[test]
fn logs_and_metrics_on_the_same_day_do_not_collide() {
    let dir = temp_dir("metric_and_logs");
    let store = SqliteLogStore::start(&dir).unwrap();
    let resource = attrs("svc");
    block_on(telemetry::LogStore::append(
        &store,
        vec![record(10, &resource)],
        0,
    ))
    .unwrap();
    write_points(&store, vec![gauge("m", 10, &resource)]);
    let reader = SqliteStore::open(&dir).unwrap();
    assert_eq!(reader.scan(0..100).unwrap(), [record(10, &resource)]);
    assert_eq!(
        reader.scan_metrics(0..100).unwrap(),
        [gauge("m", 10, &resource)]
    );
}

#[test]
fn metric_scan_end_is_exclusive_up_to_i64_max() {
    let dir = temp_dir("metric_scan_bounds");
    let store = SqliteLogStore::start(&dir).unwrap();
    let resource = attrs("svc");
    let max = i64::MAX as u64;
    write_points(
        &store,
        vec![gauge("m", 10, &resource), gauge("m", max, &resource)],
    );
    let reader = SqliteStore::open(&dir).unwrap();
    assert_eq!(reader.scan_metrics(0..max + 1).unwrap().len(), 2);
    assert!(reader.scan_metrics(0..10).unwrap().is_empty());
    assert_eq!(reader.scan_metrics(0..11).unwrap().len(), 1);
}

fn span(trace: u8, start: u64, resource: &Arc<[KeyValue]>) -> Span {
    Span {
        trace_id: vec![trace; 16],
        span_id: vec![2; 8],
        parent_span_id: vec![3; 8],
        trace_state: "k=v".into(),
        flags: 257,
        name: format!("span {start}"),
        kind: 2,
        start_time_unix_nano: start,
        end_time_unix_nano: start + 5,
        attributes: vec![kv("a", Some(AnyValue::Int(1)))],
        events: Vec::new(),
        links: Vec::new(),
        status_code: 2,
        status_message: "boom".into(),
        resource_attributes: Arc::clone(resource),
        scope_name: "scope".into(),
        scope_version: "1.0".into(),
    }
}

fn write_spans(store: &SqliteLogStore, spans: Vec<Span>) {
    block_on(telemetry::TraceStore::append(store, spans)).unwrap();
}

#[test]
fn spans_round_trip() {
    let dir = temp_dir("span_round_trip");
    let store = SqliteLogStore::start(&dir).unwrap();
    let resource = attrs("svc");
    let mut full = span(1, 10, &resource);
    full.events = vec![
        SpanEvent {
            time_unix_nano: 11,
            name: "e1".into(),
            attributes: vec![kv("ea", Some(AnyValue::String("x".into())))],
        },
        SpanEvent {
            time_unix_nano: 12,
            name: "e2".into(),
            attributes: Vec::new(),
        },
    ];
    full.links = vec![SpanLink {
        trace_id: vec![9; 16],
        span_id: vec![8; 8],
        trace_state: "l=1".into(),
        attributes: vec![kv("la", Some(AnyValue::Bool(true)))],
        flags: 513,
    }];
    let bare = Span {
        trace_state: String::new(),
        flags: 0,
        status_code: 0,
        status_message: String::new(),
        attributes: Vec::new(),
        ..span(1, 20, &resource)
    };
    write_spans(&store, vec![full.clone(), bare.clone()]);
    let reader = SqliteStore::open(&dir).unwrap();
    assert_eq!(reader.scan_trace(&[1; 16]).unwrap(), [full, bare]);
}

#[test]
fn trace_across_midnight_is_read_back_whole() {
    let dir = temp_dir("span_midnight");
    let store = SqliteLogStore::start(&dir).unwrap();
    let resource = attrs("svc");
    let spans = vec![span(1, DAY, &resource), span(1, DAY - 1, &resource)];
    write_spans(&store, spans);
    assert_eq!(mains(&dir.join("traces")), [0, 1]);
    let reader = SqliteStore::open(&dir).unwrap();
    let times: Vec<_> = reader
        .scan_trace(&[1; 16])
        .unwrap()
        .iter()
        .map(|s| s.start_time_unix_nano)
        .collect();
    assert_eq!(times, [DAY - 1, DAY]);
}

#[test]
fn scan_trace_returns_only_that_trace() {
    let dir = temp_dir("span_one_trace");
    let store = SqliteLogStore::start(&dir).unwrap();
    let resource = attrs("svc");
    write_spans(&store, vec![span(1, 10, &resource), span(2, 11, &resource)]);
    let reader = SqliteStore::open(&dir).unwrap();
    assert_eq!(
        reader.scan_trace(&[2; 16]).unwrap(),
        [span(2, 11, &resource)]
    );
    assert!(reader.scan_trace(&[3; 16]).unwrap().is_empty());
}

/// Span `id` of trace 1; parent 0 is a root with an empty parent id.
fn node(id: u8, parent: u8, start: u64, end: u64, resource: &Arc<[KeyValue]>) -> Span {
    Span {
        span_id: vec![id; 8],
        parent_span_id: if parent == 0 { vec![] } else { vec![parent; 8] },
        name: format!("n{id}"),
        end_time_unix_nano: end,
        status_code: 0,
        ..span(1, start, resource)
    }
}

fn trace_of(name: &str, spans: Vec<Span>) -> Option<Trace> {
    let dir = temp_dir(name);
    write_spans(&SqliteLogStore::start(&dir).unwrap(), spans);
    SqliteStore::open(&dir)
        .unwrap()
        .trace(&[1; 16], || false)
        .unwrap()
}

#[test]
fn trace_summary_is_exact_across_midnight() {
    let resource = attrs("svc");
    let child = Span {
        status_code: 2,
        ..node(2, 1, DAY + 5, DAY + 20, &resource)
    };
    let trace = trace_of(
        "trace_midnight",
        vec![node(1, 0, DAY - 10, DAY - 5, &resource), child],
    );
    let trace = trace.unwrap();
    assert_eq!(trace.spans.len(), 2);
    assert_eq!(trace.spans[0].name, "n1");
    assert_eq!(
        trace.summary,
        TraceSummary {
            trace_id: vec![1; 16],
            start_unix_nano: DAY - 10,
            duration_nanos: 30,
            span_count: 2,
            error: true,
            root: Some(TraceRoot {
                service: Some("svc".into()),
                name: "n1".into(),
            }),
            incomplete: false,
        }
    );
    assert!(!trace.truncated());
}

#[test]
fn child_only_trace_has_no_root_and_is_incomplete() {
    let trace = trace_of("trace_child_only", vec![node(2, 1, 10, 20, &attrs("svc"))]);
    let summary = trace.unwrap().summary;
    assert_eq!(summary.root, None);
    assert!(summary.incomplete);
}

#[test]
fn all_zero_parent_is_a_root() {
    let span = Span {
        parent_span_id: vec![0; 8],
        ..node(1, 0, 10, 20, &attrs("svc"))
    };
    let trace = trace_of("trace_zero_parent", vec![span]);
    let summary = trace.unwrap().summary;
    assert_eq!(summary.root.map(|root| root.name), Some("n1".into()));
    assert!(!summary.incomplete);
}

#[test]
fn earliest_root_wins() {
    let resource = attrs("svc");
    let trace = trace_of(
        "trace_two_roots",
        vec![
            node(2, 0, DAY + 1, DAY + 2, &resource),
            node(1, 0, 5, 6, &resource),
        ],
    );
    assert_eq!(
        trace.unwrap().summary.root.map(|root| root.name),
        Some("n1".into())
    );
}

#[test]
fn root_without_service_name_has_no_service() {
    let trace = trace_of(
        "trace_no_service",
        vec![node(1, 0, 10, 20, &Arc::from(Vec::new()))],
    );
    assert_eq!(trace.unwrap().summary.root.unwrap().service, None);
}

#[test]
fn root_with_a_missing_parent_is_incomplete() {
    let resource = attrs("svc");
    let trace = trace_of(
        "trace_orphan",
        vec![node(1, 0, 10, 20, &resource), node(2, 9, 11, 12, &resource)],
    );
    let summary = trace.unwrap().summary;
    assert!(summary.root.is_some());
    assert!(summary.incomplete);
}

#[test]
fn lowered_caps_truncate_but_keep_the_full_count() {
    let resource = attrs("svc");
    let dir = temp_dir("trace_caps");
    let spans = (1..=3).map(|n| node(n, 0, u64::from(n), 20, &resource));
    write_spans(&SqliteLogStore::start(&dir).unwrap(), spans.collect());
    let reader = SqliteStore::open(&dir).unwrap();
    for (max_spans, max_bytes) in [(2, usize::MAX), (usize::MAX, 0)] {
        let trace = reader
            .trace_capped(&[1; 16], max_spans, max_bytes, || false)
            .unwrap()
            .unwrap();
        assert_eq!(trace.summary.span_count, 3);
        assert!(trace.truncated());
        assert!(trace.incomplete());
        assert!(!trace.summary.incomplete);
        assert!(!trace.spans.is_empty() && trace.spans.len() < 3);
        assert_eq!(trace.spans[0].name, "n1");
    }
}

#[test]
fn unknown_trace_is_none() {
    let dir = temp_dir("trace_unknown");
    write_spans(
        &SqliteLogStore::start(&dir).unwrap(),
        vec![node(1, 0, 10, 20, &attrs("svc"))],
    );
    let reader = SqliteStore::open(&dir).unwrap();
    assert_eq!(reader.trace(&[9; 16], || false).unwrap(), None);
}

#[test]
fn cancelled_trace_read_returns_none() {
    let dir = temp_dir("trace_cancelled");
    write_spans(
        &SqliteLogStore::start(&dir).unwrap(),
        vec![node(1, 0, 10, 20, &attrs("svc"))],
    );
    let reader = SqliteStore::open(&dir).unwrap();
    assert_eq!(reader.trace(&[1; 16], || true).unwrap(), None);
}

#[test]
fn trace_read_creates_no_files() {
    let dir = temp_dir("trace_no_files");
    write_spans(
        &SqliteLogStore::start(&dir).unwrap(),
        vec![node(1, 0, 10, 20, &attrs("svc"))],
    );
    let traces = dir.join("traces");
    let before = day_files(&traces);
    let reader = SqliteStore::open(&dir).unwrap();
    assert!(reader.trace(&[1; 16], || false).unwrap().is_some());
    assert_eq!(day_files(&traces), before);
}

#[test]
fn statement_past_the_deadline_is_interrupted() {
    let resource = attrs("svc");
    let dir = temp_dir("trace_deadline");
    let spans = (0..2000).map(|n| node(1, 0, n, n + 1, &resource));
    write_spans(&SqliteLogStore::start(&dir).unwrap(), spans.collect());
    let path = dir.join("traces").join(format!("{}.sqlite", day_name(0)));
    let sql = "SELECT count(*) FROM spans WHERE name LIKE '%zzz%'";

    let late = open_read_only(&path, &Deadline::new(Duration::ZERO)).unwrap();
    let err = late.query_row(sql, [], |row| row.get::<_, i64>(0));
    assert!(matches!(
        err,
        Err(rusqlite::Error::SqliteFailure(failure, _))
            if failure.code == rusqlite::ErrorCode::OperationInterrupted
    ));

    let ok = open_read_only(&path, &Deadline::new(Duration::from_mins(1))).unwrap();
    assert_eq!(
        ok.query_row(sql, [], |row| row.get::<_, i64>(0)).unwrap(),
        0
    );
}

#[test]
fn an_interrupted_metric_read_times_out_and_the_reader_survives() {
    let dir = temp_dir("metric_reader_timeout");
    let store = SqliteLogStore::start_with(&dir, Duration::ZERO).unwrap();
    let points = (0..3000).map(|n| sum_point("m", 10 + n, 1, true, 0));
    write_points(&store, points.collect());
    let query = metric_query(0, DAY, DAY, telemetry::Aggregation::Sum);
    let err = block_on(telemetry::MetricStore::aggregate(&store, query)).unwrap_err();
    assert!(matches!(err, QueryError::TimedOut));
    let empty = block_on(telemetry::MetricStore::names(&store, 5 * DAY, 6 * DAY, 10));
    assert!(empty.unwrap().is_empty());
}

fn tspan(trace: u8, id: u8, start: u64, end: u64, status: i32, resource: &Arc<[KeyValue]>) -> Span {
    Span {
        trace_id: vec![trace; 16],
        span_id: vec![id; 8],
        parent_span_id: Vec::new(),
        name: "op".into(),
        end_time_unix_nano: end,
        status_code: status,
        ..span(trace, start, resource)
    }
}

fn tquery(start: u64, end: u64) -> TraceQuery {
    TraceQuery {
        start_unix_nano: start,
        end_unix_nano: end,
        service: None,
        operation: None,
        min_duration_nanos: None,
        attributes: Vec::new(),
        errors_only: false,
    }
}

fn trace_store(name: &str, spans: Vec<Span>) -> (TempDir, SqliteStore) {
    let dir = temp_dir(name);
    write_spans(&SqliteLogStore::start(&dir).unwrap(), spans);
    let reader = SqliteStore::open(&dir).unwrap();
    (dir, reader)
}

const WIDE: Budget = Budget {
    rows: usize::MAX,
    examined_bytes: usize::MAX,
    kept_bytes: usize::MAX,
};

fn trace_pages(
    store: &SqliteStore,
    query: &TraceQuery,
    limit: usize,
    budget: Budget,
) -> Vec<TracePage> {
    let mut out = Vec::new();
    let mut after = None;
    loop {
        let page = store
            .search_traces(query, limit, after, budget, || false)
            .unwrap();
        after = page.next;
        out.push(page);
        if after.is_none() {
            return out;
        }
        assert!(out.len() < 100, "paging did not end");
    }
}

fn trace_ids(pages: &[TracePage]) -> Vec<u8> {
    pages
        .iter()
        .flat_map(|page| &page.traces)
        .map(|summary| summary.trace_id[0])
        .collect()
}

#[test]
fn traces_come_newest_first_whatever_the_insert_order() {
    let r = attrs("svc");
    let (_dir, store) = trace_store(
        "ts_order",
        vec![
            tspan(1, 1, 30, 31, 0, &r),
            tspan(2, 1, 10, 11, 0, &r),
            tspan(3, 1, 20, 21, 0, &r),
        ],
    );
    let pages = trace_pages(&store, &tquery(0, 100), 10, WIDE);
    assert_eq!(trace_ids(&pages), [1, 3, 2]);
}

#[test]
fn trace_search_gives_each_trace_its_cursor() {
    let r = attrs("svc");
    let (_dir, store) = trace_store(
        "ts_cursors",
        vec![
            tspan(1, 1, 40, 41, 0, &r),
            tspan(2, 1, 30, 31, 0, &r),
            tspan(3, 1, 20, 21, 0, &r),
            tspan(4, 1, 10, 11, 0, &r),
        ],
    );

    let page = store
        .search_traces(&tquery(0, 100), 10, None, WIDE, || false)
        .unwrap();
    assert_eq!(page.cursors.len(), page.traces.len());
    for (summary, cursor) in page.traces.iter().zip(&page.cursors) {
        assert_eq!(cursor.time_unix_nano, summary.start_unix_nano);
    }
    let rest = store
        .search_traces(&tquery(0, 100), 10, Some(page.cursors[0]), WIDE, || false)
        .unwrap();
    assert_eq!(trace_ids(&[rest]), [2, 3, 4]);
}

#[test]
fn equal_rowids_across_days_page_without_gap_or_duplicate() {
    let r = attrs("svc");
    let (_dir, store) = trace_store(
        "ts_rowids",
        vec![
            tspan(1, 1, 10, 11, 0, &r),
            tspan(2, 1, DAY + 10, DAY + 11, 0, &r),
        ],
    );
    let pages = trace_pages(&store, &tquery(0, 2 * DAY), 1, WIDE);
    assert_eq!(trace_ids(&pages), [2, 1]);
}

#[test]
fn a_trace_with_several_matching_spans_appears_once_at_its_newest() {
    let r = attrs("svc");
    let (_dir, store) = trace_store(
        "ts_once",
        vec![
            tspan(1, 1, 10, 11, 0, &r),
            tspan(1, 2, 20, 21, 0, &r),
            tspan(1, 3, 30, 31, 0, &r),
            tspan(2, 1, 25, 26, 0, &r),
        ],
    );
    let pages = trace_pages(&store, &tquery(0, 100), 1, WIDE);
    assert_eq!(trace_ids(&pages), [1, 2]);
}

#[test]
fn service_and_duration_must_hold_on_the_same_span() {
    let mut slow = tspan(1, 2, 20, 120, 0, &attrs("b"));
    slow.name = "op".into();
    let (_dir, store) = trace_store(
        "ts_same_span",
        vec![tspan(1, 1, 10, 15, 0, &attrs("a")), slow],
    );
    let query = TraceQuery {
        service: Some("a".into()),
        min_duration_nanos: Some(50),
        ..tquery(0, 100)
    };
    assert!(trace_ids(&trace_pages(&store, &query, 10, WIDE)).is_empty());
    let query = TraceQuery {
        service: Some("b".into()),
        ..query
    };
    assert_eq!(trace_ids(&trace_pages(&store, &query, 10, WIDE)), [1]);
}

#[test]
fn errors_only_accepts_an_error_on_a_span_outside_the_range() {
    let r = attrs("svc");
    let (_dir, store) = trace_store(
        "ts_error_outside",
        vec![
            tspan(1, 1, 10, 11, 0, &r),
            tspan(1, 2, DAY + 10, DAY + 11, 2, &r),
        ],
    );
    let query = TraceQuery {
        errors_only: true,
        ..tquery(0, DAY)
    };
    let pages = trace_pages(&store, &query, 10, WIDE);
    let summary = &pages[0].traces[0];
    assert!(summary.error);
    assert_eq!(summary.span_count, 2);
}

#[test]
fn errors_only_rejects_a_trace_without_error_on_every_page() {
    let r = attrs("svc");
    let (_dir, store) = trace_store(
        "ts_error_none",
        vec![
            tspan(1, 1, 30, 31, 0, &r),
            tspan(2, 1, 25, 26, 2, &r),
            tspan(3, 1, 20, 21, 2, &r),
            tspan(1, 2, 10, 11, 0, &r),
        ],
    );
    let query = TraceQuery {
        errors_only: true,
        ..tquery(0, 100)
    };
    assert_eq!(trace_ids(&trace_pages(&store, &query, 1, WIDE)), [2, 3]);
    let plain = tquery(0, 100);
    assert_eq!(trace_ids(&trace_pages(&store, &plain, 1, WIDE)), [1, 2, 3]);
}

#[test]
fn forged_cursors_stay_inside_the_range() {
    let r = attrs("svc");
    let (_dir, store) = trace_store(
        "ts_forged",
        vec![
            tspan(1, 1, 10, 11, 0, &r),
            tspan(2, 1, 20, 21, 0, &r),
            tspan(3, 1, 30, 31, 0, &r),
        ],
    );
    let page = |query: TraceQuery, time, sequence| {
        let after = Cursor {
            time_unix_nano: time,
            sequence,
        };
        store
            .search_traces(&query, 10, Some(after), WIDE, || false)
            .unwrap()
    };
    let above = page(tquery(0, 25), 1000, 1);
    assert_eq!(trace_ids(&[above]), [2, 1]);
    let below = page(tquery(15, 40), 5, 1);
    assert!(below.traces.is_empty());
    assert_eq!(below.next, None);
    let equal = page(tquery(0, 40), 20, 0);
    assert_eq!(trace_ids(&[equal]), [1]);
}

#[test]
fn a_row_budget_of_one_still_pages_to_the_end() {
    let r = attrs("svc");
    let (_dir, store) = trace_store(
        "ts_rows",
        vec![
            tspan(1, 1, 10, 11, 0, &r),
            tspan(2, 1, 20, 21, 0, &r),
            tspan(3, 1, 30, 31, 0, &r),
        ],
    );
    let budget = Budget { rows: 1, ..WIDE };
    let pages = trace_pages(&store, &tquery(0, 100), 10, budget);
    assert_eq!(trace_ids(&pages), [3, 2, 1]);
    assert!(pages.len() > 1);
}

#[test]
fn examined_bytes_end_a_page_after_the_candidate_finishes() {
    let r = attrs("svc");
    let (_dir, store) = trace_store(
        "ts_bytes",
        vec![tspan(1, 1, 10, 11, 0, &r), tspan(2, 1, 20, 21, 0, &r)],
    );
    let budget = Budget {
        examined_bytes: 1,
        ..WIDE
    };
    let pages = trace_pages(&store, &tquery(0, 100), 10, budget);
    assert_eq!(pages[0].traces.len(), 1);
    assert!(pages[0].next.is_some());
    assert_eq!(trace_ids(&pages), [2, 1]);
}

fn with_x(span: Span, value: &str) -> Span {
    Span {
        attributes: vec![kv("x", Some(AnyValue::String(value.into())))],
        ..span
    }
}

fn x_is(value: &str) -> TraceQuery {
    TraceQuery {
        attributes: vec![("x".into(), AnyValue::String(value.into()))],
        ..tquery(0, 100)
    }
}

#[test]
fn an_attribute_must_hold_on_the_same_span_as_the_service() {
    let (_dir, store) = trace_store(
        "ts_attr_same_span",
        vec![
            with_x(tspan(1, 1, 10, 11, 0, &attrs("a")), "1"),
            Span {
                attributes: Vec::new(),
                ..tspan(1, 2, 20, 21, 0, &attrs("b"))
            },
        ],
    );
    let ids = |query: &TraceQuery| trace_ids(&trace_pages(&store, query, 10, WIDE));
    let on_b = TraceQuery {
        service: Some("b".into()),
        ..x_is("1")
    };
    assert!(ids(&on_b).is_empty());
    assert_eq!(ids(&x_is("1")), [1]);
    let on_a = TraceQuery {
        service: Some("a".into()),
        ..x_is("1")
    };
    assert_eq!(ids(&on_a), [1]);
}

#[test]
fn an_attribute_filter_pages_and_ignores_non_matching_spans_above_the_cursor() {
    let r = attrs("svc");
    let (_dir, store) = trace_store(
        "ts_attr_paging",
        vec![
            Span {
                attributes: Vec::new(),
                ..tspan(1, 1, 30, 31, 0, &r)
            },
            with_x(tspan(2, 1, 20, 21, 0, &r), "1"),
            with_x(tspan(1, 2, 10, 11, 0, &r), "1"),
        ],
    );
    let pages = trace_pages(&store, &x_is("1"), 1, WIDE);
    assert_eq!(trace_ids(&pages), [2, 1]);
}

#[test]
fn a_resource_attribute_is_not_a_span_attribute() {
    let mut resource = vec![kv("x", Some(AnyValue::String("1".into())))];
    resource.push(kv("service.name", Some(AnyValue::String("svc".into()))));
    let (_dir, store) = trace_store(
        "ts_attr_resource",
        vec![tspan(1, 1, 10, 11, 0, &Arc::from(resource))],
    );
    assert!(trace_ids(&trace_pages(&store, &x_is("1"), 10, WIDE)).is_empty());
}

fn big_x(trace: u8, id: u8, start: u64) -> Span {
    with_x(
        tspan(trace, id, start, start + 1, 0, &attrs("svc")),
        &"1".repeat(10_000),
    )
}

#[test]
fn span_attributes_are_charged_to_the_byte_budget_only_when_filtered() {
    let (_dir, store) = trace_store("ts_attr_bytes", vec![big_x(1, 1, 10), big_x(2, 1, 20)]);
    let budget = Budget {
        examined_bytes: 5_000,
        ..WIDE
    };
    let filtered = TraceQuery {
        attributes: vec![("x".into(), AnyValue::String("1".repeat(10_000)))],
        ..tquery(0, 100)
    };
    let pages = trace_pages(&store, &filtered, 10, budget);
    assert_eq!(trace_ids(&pages), [2, 1]);
    assert!(pages.len() > 1);
    let pages = trace_pages(&store, &tquery(0, 100), 10, budget);
    assert_eq!(trace_ids(&pages), [2, 1]);
    assert_eq!(pages.len(), 1);
}

#[test]
fn the_cursor_lookback_charges_span_attributes_when_filtered() {
    let (_dir, store) = trace_store(
        "ts_attr_lookback",
        vec![
            big_x(1, 1, 30),
            with_x(tspan(1, 2, 10, 11, 0, &attrs("svc")), &"1".repeat(10_000)),
        ],
    );
    let budget = Budget {
        examined_bytes: 15_000,
        ..WIDE
    };
    let after = Some(Cursor {
        time_unix_nano: 30,
        sequence: 1,
    });
    let first = |query: &TraceQuery| {
        store
            .search_traces(query, 10, after, budget, || false)
            .unwrap()
    };
    let filtered = TraceQuery {
        attributes: vec![("x".into(), AnyValue::String("1".repeat(10_000)))],
        ..tquery(0, 100)
    };
    let page = first(&filtered);
    assert!(page.traces.is_empty());
    assert!(page.next.is_some());
    let page = first(&tquery(0, 100));
    assert!(page.traces.is_empty());
    assert_eq!(page.next, None);
}

#[test]
fn a_trace_bigger_than_the_row_budget_still_progresses() {
    let r = attrs("svc");
    let mut spans: Vec<_> = (1..=5)
        .map(|n| tspan(1, n, u64::from(n), 50, 0, &r))
        .collect();
    spans.push(tspan(2, 1, 0, 1, 0, &r));
    let (_dir, store) = trace_store("ts_big", spans);
    let budget = Budget { rows: 2, ..WIDE };
    let pages = trace_pages(&store, &tquery(0, 100), 10, budget);
    assert_eq!(trace_ids(&pages), [1, 2]);
    assert_eq!(pages[0].traces[0].span_count, 5);
}

#[test]
fn cancelling_at_any_point_returns_nothing_or_the_whole_page() {
    let r = attrs("svc");
    let (_dir, store) = trace_store(
        "ts_cancel",
        vec![
            tspan(1, 1, 10, 11, 0, &r),
            tspan(1, 2, 30, 31, 0, &r),
            tspan(2, 1, 20, 21, 0, &r),
        ],
    );
    let after = Some(Cursor {
        time_unix_nano: 40,
        sequence: 1,
    });
    for after in [None, after] {
        let query = tquery(0, 100);
        let full = store
            .search_traces(&query, 10, after, WIDE, || false)
            .unwrap();
        assert!(!full.traces.is_empty());
        assert!(
            store
                .search_traces(&query, 10, after, WIDE, || true)
                .unwrap()
                .traces
                .is_empty()
        );
        let mut cut = false;
        for allowed in 0..200 {
            let calls = std::cell::Cell::new(0);
            let page = store
                .search_traces(&query, 10, after, WIDE, || {
                    calls.set(calls.get() + 1);
                    calls.get() > allowed
                })
                .unwrap();
            if page.traces.is_empty() {
                assert_eq!(page.next, None);
                cut = true;
            } else {
                assert_eq!(page, full);
            }
        }
        assert!(cut);
    }
}

#[test]
fn summaries_count_spans_of_days_outside_the_range() {
    let r = attrs("svc");
    let (_dir, store) = trace_store(
        "ts_outside",
        vec![
            tspan(1, 1, 10, 11, 0, &r),
            tspan(1, 2, DAY + 10, DAY + 11, 0, &r),
        ],
    );
    let pages = trace_pages(&store, &tquery(0, DAY), 10, WIDE);
    assert_eq!(pages[0].traces[0].span_count, 2);
}

#[test]
fn trace_search_creates_no_files() {
    let r = attrs("svc");
    let (dir, store) = trace_store("ts_no_files", vec![tspan(1, 1, 10, 11, 0, &r)]);
    let traces = dir.join("traces");
    let before = day_files(&traces);
    let pages = trace_pages(&store, &tquery(0, DAY), 10, WIDE);
    assert_eq!(trace_ids(&pages), [1]);
    assert_eq!(day_files(&traces), before);
}

#[test]
fn an_interrupted_trace_read_times_out_and_the_reader_survives() {
    let r = attrs("svc");
    let dir = temp_dir("trace_reader_timeout");
    let store = SqliteLogStore::start_with(&dir, Duration::ZERO).unwrap();
    let big = (0..3000).map(|n| node(1, 0, n, n + 1, &r));
    let small = tspan(2, 1, 10, 11, 0, &r);
    write_spans(&store, big.chain([small]).collect());
    let big_trace = block_on(telemetry::TraceStore::trace(&store, vec![1; 16]));
    assert!(matches!(big_trace, Err(QueryError::TimedOut)));
    let search = block_on(telemetry::TraceStore::search_traces(
        &store,
        tquery(0, 100_000),
        10,
        None,
    ));
    assert!(matches!(search, Err(QueryError::TimedOut)));
    let small_trace = block_on(telemetry::TraceStore::trace(&store, vec![2; 16]));
    assert_eq!(small_trace.unwrap().unwrap().spans.len(), 1);
}

#[test]
fn traces_round_trip_through_the_reader_thread() {
    let r = attrs("svc");
    let dir = temp_dir("trace_reader_thread");
    let store = SqliteLogStore::start(&dir).unwrap();
    write_spans(
        &store,
        vec![tspan(1, 1, 10, 11, 0, &r), tspan(2, 1, 20, 21, 0, &r)],
    );
    let page = block_on(telemetry::TraceStore::search_traces(
        &store,
        tquery(0, 100),
        10,
        None,
    ))
    .unwrap();
    assert_eq!(trace_ids(&[page]), [2, 1]);
    let found = block_on(telemetry::TraceStore::trace(&store, vec![1; 16])).unwrap();
    assert_eq!(found.unwrap().spans.len(), 1);
    let missing = block_on(telemetry::TraceStore::trace(&store, vec![9; 16])).unwrap();
    assert!(missing.is_none());
}

#[test]
fn a_trace_search_reads_the_start_time_index() {
    let (dir, _store) = trace_store("ts_plan", vec![span(1, 10, &attrs("svc"))]);
    let conn = Connection::open(traces_file(&dir, 0)).unwrap();
    assert_eq!(
        query_plan(&conn, read::TRACE_SEARCH_SQL, &["0", "1", "1"]),
        ["SEARCH spans USING INDEX spans_start_time (start_time>? AND start_time<?)"]
    );
}

#[test]
fn a_trace_search_reads_only_its_window() {
    let r = attrs("svc");
    let mut spans = vec![tspan(2, 1, 10, 11, 0, &r), tspan(3, 1, 5000, 5001, 0, &r)];
    spans.extend((1000..4000).map(|start| tspan(1, 1, start, start + 1, 0, &r)));
    let (_dir, mut store) = trace_store("ts_window_only", spans);
    // Interrupts any statement that runs for more than about 1000 VM steps.
    store.statement_deadline = Duration::ZERO;

    let ids = |query: TraceQuery, after| {
        trace_ids(&[store
            .search_traces(&query, 10, after, WIDE, || false)
            .unwrap()])
    };
    assert_eq!(ids(tquery(0, 100), None), [2]);
    let after = Cursor {
        time_unix_nano: 500,
        sequence: i64::MAX as u64,
    };
    assert_eq!(ids(tquery(0, 10_000), Some(after)), [2]);
    assert_eq!(ids(tquery(4500, 10_000), None), [3]);
    assert!(store.trace(&[3; 16], || false).unwrap().is_some());
}

fn old_traces_days(dir: &Path, spans: &[Span], days: &[u64]) {
    SqliteStore::open(dir)
        .unwrap()
        .append_traces(spans)
        .unwrap();
    for &day in days {
        drop_start_time_index(dir, day);
    }
}

#[test]
fn an_old_traces_day_file_gets_the_start_time_index_at_its_next_write() {
    let r = attrs("svc");
    let dir = temp_dir("span_index_late");
    old_traces_days(
        &dir,
        &[
            tspan(1, 1, 10, 11, 0, &r),
            tspan(2, 1, DAY + 10, DAY + 11, 0, &r),
        ],
        &[0, 1],
    );
    assert!(!start_time_index_exists(&dir, 0));
    assert!(!start_time_index_exists(&dir, 1));

    let mut store = SqliteStore::open(&dir).unwrap();
    store
        .append_traces(&[tspan(3, 1, DAY + 20, DAY + 21, 0, &r)])
        .unwrap();
    assert!(start_time_index_exists(&dir, 1));
    assert!(!start_time_index_exists(&dir, 0));
    store.append_traces(&[tspan(4, 1, 20, 21, 0, &r)]).unwrap();
    assert!(start_time_index_exists(&dir, 0));
}

#[test]
fn an_old_traces_day_file_no_longer_written_answers_the_same_and_is_not_modified() {
    let r = attrs("svc");
    let dir = temp_dir("span_index_untouched");
    old_traces_days(&dir, &[tspan(1, 1, 10, 11, 0, &r)], &[0]);
    let before = fs::read(traces_file(&dir, 0)).unwrap();

    let store = start_indexed(&dir);
    write_spans(&store, vec![tspan(2, 1, DAY + 10, DAY + 11, 0, &r)]);
    drop(store);
    // The writer closes its files on its own thread, and the last close removes the WAL.
    let open = |day| traces_file(&dir, day).with_extension("sqlite-wal").exists();
    let started = std::time::Instant::now();
    while open(0) || open(1) {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "writer still open"
        );
        std::thread::sleep(Duration::from_millis(5));
    }

    let reader = SqliteStore::open(&dir).unwrap();
    let pages = trace_pages(&reader, &tquery(0, 2 * DAY), 10, WIDE);
    assert_eq!(trace_ids(&pages), [2, 1]);
    assert!(
        fs::read(traces_file(&dir, 0)).unwrap() == before,
        "day 0 was modified"
    );
    assert!(!start_time_index_exists(&dir, 0));
}

fn drop_start_time_index(dir: &Path, index: u64) {
    Connection::open(traces_file(dir, index))
        .unwrap()
        .execute_batch("DROP INDEX IF EXISTS spans_start_time")
        .unwrap();
}

fn start_time_index_exists(dir: &Path, index: u64) -> bool {
    Connection::open(traces_file(dir, index))
        .unwrap()
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type = 'index' AND name = 'spans_start_time'",
            [],
            |row| row.get::<_, i64>(0),
        )
        .unwrap()
        == 1
}

type PageShape = (Vec<u8>, Vec<(u64, u64)>, Option<(u64, u64)>);

fn page_shapes(pages: &[TracePage]) -> Vec<PageShape> {
    let pair = |cursor: &Cursor| (cursor.time_unix_nano, cursor.sequence);
    pages
        .iter()
        .map(|page| {
            (
                trace_ids(std::slice::from_ref(page)),
                page.cursors.iter().map(pair).collect(),
                page.next.as_ref().map(pair),
            )
        })
        .collect()
}

#[test]
fn searches_with_and_without_the_start_time_index_give_the_same_pages() {
    let (a, b) = (attrs("a"), attrs("b"));
    let spans = || {
        vec![
            tspan(1, 1, 20, 21, 0, &a),
            tspan(2, 1, 30, 31, 0, &a),
            tspan(3, 1, 10, 11, 0, &a),
            tspan(4, 1, 30, 31, 0, &a),
            tspan(9, 1, 30, 31, 0, &b),
            tspan(5, 1, 30, 31, 0, &a),
            tspan(1, 2, 40, 41, 0, &a),
            tspan(6, 1, DAY + 20, DAY + 21, 0, &a),
            tspan(7, 1, DAY + 10, DAY + 11, 0, &a),
            tspan(8, 1, DAY + 20, DAY + 21, 0, &a),
        ]
    };
    let (dir, indexed) = trace_store("ts_same_pages", spans());
    let (bare_dir, bare) = trace_store("ts_same_pages_bare", spans());
    for day in 0..2 {
        drop_start_time_index(&bare_dir, day);
    }

    let plain = tquery(0, 2 * DAY);
    let service = TraceQuery {
        service: Some("a".into()),
        ..plain.clone()
    };
    let one_row = Budget { rows: 1, ..WIDE };
    for query in [&plain, &service] {
        for limit in [1, 2, 10] {
            for budget in [WIDE, one_row] {
                assert_eq!(
                    trace_pages(&indexed, query, limit, budget),
                    trace_pages(&bare, query, limit, budget),
                    "service={:?} limit={limit} rows={}",
                    query.service,
                    budget.rows
                );
            }
        }
    }
    for day in 0..2 {
        assert!(start_time_index_exists(&dir, day));
        assert!(!start_time_index_exists(&bare_dir, day));
    }

    let (d20, d10) = (DAY + 20, DAY + 10);
    assert_eq!(
        page_shapes(&trace_pages(&indexed, &plain, 2, WIDE)),
        [
            (vec![8, 6], vec![(d20, 3), (d20, 1)], Some((d20, 1))),
            (vec![7, 1], vec![(d10, 2), (40, 7)], Some((40, 7))),
            (vec![5, 9], vec![(30, 6), (30, 5)], Some((30, 5))),
            (vec![4, 2], vec![(30, 4), (30, 2)], Some((30, 2))),
            (vec![3], vec![(10, 3)], None),
        ]
    );
    assert_eq!(
        page_shapes(&trace_pages(&indexed, &service, 2, WIDE)),
        [
            (vec![8, 6], vec![(d20, 3), (d20, 1)], Some((d20, 1))),
            (vec![7, 1], vec![(d10, 2), (40, 7)], Some((40, 7))),
            (vec![5, 4], vec![(30, 6), (30, 4)], Some((30, 4))),
            (vec![2, 3], vec![(30, 2), (10, 3)], None),
        ]
    );
    assert_eq!(
        page_shapes(&trace_pages(&indexed, &service, 2, one_row)),
        [
            (vec![8], vec![(d20, 3)], Some((d20, 3))),
            (vec![6], vec![(d20, 1)], Some((d20, 1))),
            (vec![7], vec![(d10, 2)], Some((d10, 2))),
            (vec![1], vec![(40, 7)], Some((40, 7))),
            (vec![5], vec![(30, 6)], Some((30, 6))),
            (vec![], vec![], Some((30, 5))),
            (vec![4], vec![(30, 4)], Some((30, 4))),
            (vec![2], vec![(30, 2)], Some((30, 2))),
            (vec![], vec![], Some((20, 1))),
            (vec![3], vec![(10, 3)], Some((10, 3))),
            (vec![], vec![], None),
        ]
    );
}

#[test]
fn spans_are_indexed_by_trace_id_and_start_time() {
    let dir = temp_dir("span_indexes");
    let store = SqliteLogStore::start(&dir).unwrap();
    write_spans(&store, vec![span(1, 10, &attrs("svc"))]);
    let conn = Connection::open(dir.join("traces").join("1970-01-01.sqlite")).unwrap();
    let mut select = conn
        .prepare(
            "SELECT name FROM sqlite_master
             WHERE type = 'index' AND tbl_name = 'spans' AND name NOT LIKE 'sqlite_autoindex%'
             ORDER BY name",
        )
        .unwrap();
    let names: Vec<String> = select
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(names, ["spans_start_time", "spans_trace_id"]);
}

#[test]
fn port_drops_old_trace_days_and_keeps_today() {
    let dir = temp_dir("span_port_drop");
    let store = SqliteLogStore::start(&dir).unwrap();
    let resource = attrs("svc");
    write_spans(
        &store,
        vec![span(1, 10, &resource), span(1, 10 * DAY + 1, &resource)],
    );
    drop_through_port(&store, 5, 10 * DAY + 2);
    assert_eq!(mains(&dir.join("traces")), [10]);
}

#[test]
fn port_drops_the_oldest_trace_day() {
    let dir = temp_dir("span_port_oldest");
    let store = SqliteLogStore::start(&dir).unwrap();
    let resource = attrs("svc");
    write_spans(
        &store,
        vec![span(1, 10, &resource), span(1, 10 * DAY + 1, &resource)],
    );
    let now = 10 * DAY + 2;
    cap_pass(&store, now);
    assert_eq!(mains(&dir.join("traces")), [10]);
}

#[test]
fn dead_writer_cannot_append_traces() {
    let (jobs, queue) = mpsc::channel(1);
    drop(queue);
    let (reads, _) = mpsc::channel(1);
    let store = SqliteLogStore {
        jobs,
        reads,
        data_dir: Arc::from(Path::new(".")),
    };
    let spans = vec![span(1, 1, &attrs("svc"))];
    assert!(matches!(
        block_on(telemetry::TraceStore::append(&store, spans)),
        Err(telemetry::Error::StorageUnavailable)
    ));
}

const SEC: u64 = 1_000_000_000;

fn sum_point(name: &str, time: u64, value: i64, monotonic: bool, flags: u32) -> Point {
    Point {
        start_time_unix_nano: 1,
        flags,
        ..metric(
            name,
            time,
            &attrs("svc"),
            PointValue::Sum {
                value: Number::Int(value),
                monotonic,
                temporality: Temporality::Cumulative,
            },
        )
    }
}

fn summary_point(time: u64, count: u64) -> Point {
    Point {
        start_time_unix_nano: 1,
        ..metric(
            "m",
            time,
            &attrs("svc"),
            PointValue::Summary(telemetry::Summary {
                count,
                sum: count as f64,
                quantiles: Vec::new(),
            }),
        )
    }
}

fn counter_point(time: u64, value: i64) -> Point {
    sum_point("m", time, value, true, 0)
}

fn metric_query(
    start: u64,
    end: u64,
    step: u64,
    aggregation: telemetry::Aggregation,
) -> MetricQuery {
    MetricQuery {
        name: "m".into(),
        start_unix_nano: start,
        end_unix_nano: end,
        step_nanos: step,
        attributes: Vec::new(),
        by: Vec::new(),
        aggregation,
    }
}

fn aggregate(dir: &Path, query: &MetricQuery, max_rows: usize) -> Result<MetricResult, Error> {
    SqliteStore::open(dir).unwrap().aggregate_metrics(
        query,
        telemetry::DEFAULT_METRIC_LIMITS,
        max_rows,
        || false,
    )
}

fn first_values(result: &MetricResult) -> Vec<Option<f64>> {
    result.groups[0].values.clone()
}

fn stored(name: &str, points: Vec<Point>) -> TempDir {
    let dir = temp_dir(name);
    let store = SqliteLogStore::start(&dir).unwrap();
    write_points(&store, points);
    dir
}

#[test]
fn one_series_on_three_days_counts_once() {
    let dir = stored(
        "agg_three_days",
        vec![
            gauge("m", 10, &attrs("svc")),
            gauge("m", DAY + 10, &attrs("svc")),
            gauge("m", 2 * DAY + 10, &attrs("svc")),
        ],
    );
    let limits = MetricLimits {
        series: 1,
        ..telemetry::DEFAULT_METRIC_LIMITS
    };
    let query = metric_query(0, 3 * DAY, DAY, telemetry::Aggregation::Sum);
    let result = SqliteStore::open(&dir)
        .unwrap()
        .aggregate_metrics(&query, limits, 100, || false)
        .unwrap();
    assert_eq!(first_values(&result), vec![Some(3.0); 3]);
}

/// Offsets in seconds inside each Step: two points per Step, none in Step 3.
fn one_step_matches_the_wide_query(
    name: &str,
    aggregation: telemetry::Aggregation,
    point: impl Fn(u64, i64) -> Point,
) {
    let (start, step) = (100 * SEC, 10 * SEC);
    let mut points = vec![point(start - 5 * SEC, 1)];
    for k in (0..10u64).filter(|k| *k != 3) {
        for (offset, value) in [(2, 10 + k.cast_signed()), (7, 40 + 3 * k.cast_signed())] {
            points.push(point(start + k * step + offset * SEC, value));
        }
    }
    let dir = stored(name, points);
    let wide = metric_query(start, start + 10 * step, step, aggregation);
    let wide = first_values(&aggregate(&dir, &wide, 1000).unwrap());
    // A Step with no point yields no group, which reads as no value.
    let values = |result: &MetricResult| {
        result
            .groups
            .first()
            .map_or(vec![None], |_| first_values(result))
    };
    for k in [0, 1, 3, 5, 9] {
        let one = metric_query(start + k * step, start + (k + 1) * step, step, aggregation);
        let one = values(&aggregate(&dir, &one, 1000).unwrap());
        assert_eq!(
            one,
            vec![wide[usize::try_from(k).unwrap()]],
            "{aggregation:?} step {k}"
        );
    }
}

#[test]
fn a_one_step_query_equals_that_step_of_a_wider_query() {
    let gauge_at = |time, value| {
        metric(
            "m",
            time,
            &attrs("svc"),
            PointValue::Gauge(Number::Int(value)),
        )
    };
    for (i, aggregation) in [
        telemetry::Aggregation::Sum,
        telemetry::Aggregation::Avg,
        telemetry::Aggregation::Min,
        telemetry::Aggregation::Max,
        telemetry::Aggregation::Last,
    ]
    .into_iter()
    .enumerate()
    {
        one_step_matches_the_wide_query(&format!("one_step_{i}"), aggregation, gauge_at);
    }
    one_step_matches_the_wide_query(
        "one_step_rate",
        telemetry::Aggregation::Rate,
        |time, value| counter_point(time, value * 100),
    );
    one_step_matches_the_wide_query(
        "one_step_p95",
        telemetry::Aggregation::P95,
        |time, value| {
            let value = value.cast_unsigned();
            metric(
                "m",
                time,
                &attrs("svc"),
                PointValue::Histogram {
                    histogram: telemetry::Histogram {
                        count: value + 3,
                        sum: None,
                        min: None,
                        max: None,
                        buckets: telemetry::Buckets::new("m", vec![value, 2, 1], vec![1.0, 5.0])
                            .unwrap(),
                    },
                    temporality: Temporality::Delta,
                },
            )
        },
    );
}

#[test]
fn counter_rate_is_continuous_across_midnight() {
    let points = (0..6)
        .map(|i| counter_point(DAY - 25 * SEC + i * 10 * SEC, i.cast_signed() * 100))
        .collect();
    let dir = stored("agg_midnight", points);
    let query = metric_query(
        DAY - 30 * SEC,
        DAY + 30 * SEC,
        10 * SEC,
        telemetry::Aggregation::Rate,
    );
    let result = aggregate(&dir, &query, 100).unwrap();
    assert_eq!(
        first_values(&result),
        vec![
            None,
            Some(10.0),
            Some(10.0),
            Some(10.0),
            Some(10.0),
            Some(10.0)
        ]
    );
}

#[test]
fn baseline_is_found_in_the_previous_day_file() {
    let dir = stored(
        "agg_baseline_prev",
        vec![
            counter_point(DAY - 5 * SEC, 100),
            counter_point(DAY + 5 * SEC, 150),
            counter_point(DAY + 15 * SEC, 250),
        ],
    );
    let query = metric_query(DAY, DAY + 20 * SEC, 10 * SEC, telemetry::Aggregation::Rate);
    let result = aggregate(&dir, &query, 100).unwrap();
    assert_eq!(first_values(&result), vec![Some(5.0), Some(10.0)]);
}

#[test]
fn summary_rate_baseline_is_found_in_the_previous_day_file() {
    let dir = stored(
        "agg_summary_baseline_prev",
        vec![
            summary_point(DAY - 5 * SEC, 100),
            summary_point(DAY + 5 * SEC, 150),
            summary_point(DAY + 15 * SEC, 250),
        ],
    );
    let query = metric_query(DAY, DAY + 20 * SEC, 10 * SEC, telemetry::Aggregation::Rate);
    let result = aggregate(&dir, &query, 100).unwrap();
    assert_eq!(first_values(&result), vec![Some(5.0), Some(10.0)]);
}

#[test]
fn baseline_older_than_the_baseline_days_is_not_found() {
    let dir = stored(
        "agg_baseline_old",
        vec![
            counter_point(10 * SEC, 100),
            counter_point(2 * DAY + 5 * SEC, 150),
            counter_point(2 * DAY + 15 * SEC, 250),
        ],
    );
    let query = metric_query(
        2 * DAY,
        2 * DAY + 20 * SEC,
        10 * SEC,
        telemetry::Aggregation::Rate,
    );
    let result = aggregate(&dir, &query, 100).unwrap();
    assert_eq!(first_values(&result), vec![None, Some(10.0)]);
}

#[test]
fn baseline_rows_count_toward_max_rows() {
    let dir = stored(
        "agg_baseline_rows",
        vec![
            counter_point(DAY - 5 * SEC, 100),
            counter_point(DAY + 5 * SEC, 150),
        ],
    );
    let query = metric_query(DAY, DAY + 10 * SEC, 10 * SEC, telemetry::Aggregation::Rate);
    assert!(aggregate(&dir, &query, 1).is_err());
    assert_eq!(
        first_values(&aggregate(&dir, &query, 2).unwrap()),
        vec![Some(5.0)]
    );
}

#[test]
fn ineligible_newest_baseline_row_is_skipped() {
    let dir = stored(
        "agg_baseline_flag",
        vec![
            counter_point(DAY - 9 * SEC, 100),
            sum_point("m", DAY - 5 * SEC, 999, true, 1),
            counter_point(DAY + 5 * SEC, 150),
        ],
    );
    let query = metric_query(DAY, DAY + 10 * SEC, 10 * SEC, telemetry::Aggregation::Rate);
    let result = aggregate(&dir, &query, 3).unwrap();
    assert_eq!(first_values(&result), vec![Some(5.0)]);
}

#[test]
fn name_and_attribute_filters_apply() {
    let dir = stored(
        "agg_filters",
        vec![
            gauge("m", 10, &attrs("a")),
            gauge("m", 11, &attrs("b")),
            gauge("other", 12, &attrs("a")),
        ],
    );
    let mut query = metric_query(0, 100, 100, telemetry::Aggregation::Sum);
    assert_eq!(
        first_values(&aggregate(&dir, &query, 100).unwrap()),
        vec![Some(6.0)]
    );
    query.attributes = vec![("service.name".into(), AnyValue::String("a".into()))];
    assert_eq!(
        first_values(&aggregate(&dir, &query, 100).unwrap()),
        vec![Some(3.0)]
    );
    query.name = "missing".into();
    assert!(aggregate(&dir, &query, 100).unwrap().groups.is_empty());
}

#[test]
fn histogram_series_on_a_later_day_fails_a_sum_query() {
    let histogram = Point {
        resource_attributes: attrs("other"),
        ..metric(
            "m",
            DAY + 10,
            &attrs("other"),
            PointValue::Histogram {
                histogram: telemetry::Histogram {
                    count: 1,
                    sum: None,
                    min: None,
                    max: None,
                    buckets: telemetry::Buckets::new("m", vec![1, 0], vec![1.0]).unwrap(),
                },
                temporality: Temporality::Delta,
            },
        )
    };
    let dir = stored(
        "agg_hist_sum",
        vec![gauge("m", 10, &attrs("svc")), histogram],
    );
    let query = metric_query(0, 2 * DAY, DAY, telemetry::Aggregation::Sum);
    let err = aggregate(&dir, &query, 100).unwrap_err();
    assert!(matches!(err, Error::Query(QueryError::InvalidQuery(_))));
}

#[test]
fn too_many_rows_fail() {
    let dir = stored(
        "agg_rows",
        (1..=3).map(|t| gauge("m", t, &attrs("svc"))).collect(),
    );
    let query = metric_query(0, 100, 100, telemetry::Aggregation::Sum);
    let err = aggregate(&dir, &query, 2).unwrap_err();
    assert!(err.to_string().contains("too many points"));
    assert!(aggregate(&dir, &query, 3).is_ok());
}

#[test]
fn cancelled_aggregation_returns_no_groups() {
    let dir = stored(
        "agg_cancel",
        (1..=20).map(|t| gauge("m", t, &attrs("svc"))).collect(),
    );
    let query = metric_query(0, 100, 100, telemetry::Aggregation::Sum);
    let calls = std::cell::Cell::new(0);
    let result = SqliteStore::open(&dir)
        .unwrap()
        .aggregate_metrics(&query, telemetry::DEFAULT_METRIC_LIMITS, 100, || {
            calls.set(calls.get() + 1);
            calls.get() >= 5
        })
        .unwrap();
    assert!(result.groups.is_empty());
    assert_eq!(result.timestamps_unix_nano, vec![0]);
    assert!(calls.get() < 20);
}

#[test]
fn metric_names_are_distinct_sorted_and_capped() {
    let dir = stored(
        "agg_names",
        vec![
            gauge("b", 10, &attrs("svc")),
            gauge("a", 11, &attrs("svc")),
            gauge("c", DAY + 10, &attrs("svc")),
            gauge("a", DAY + 11, &attrs("svc")),
            gauge("d", 2 * DAY + 10, &attrs("svc")),
        ],
    );
    let reader = SqliteStore::open(&dir).unwrap();
    let names = |range, limit| {
        let found = reader.metric_names(range, limit, || false).unwrap();
        found.into_iter().map(|m| m.name).collect::<Vec<_>>()
    };
    assert_eq!(names(0..3 * DAY, 10), ["a", "b", "c", "d"]);
    assert_eq!(names(0..3 * DAY, 2), ["a", "b"]);
    assert_eq!(names(DAY..2 * DAY, 10), ["a", "c"]);
}

#[test]
fn metric_names_carry_kind_and_unit() {
    use telemetry::MetricNameKind::{Counter, Gauge, Histogram, UpDownCounter};
    let hist = PointValue::Histogram {
        histogram: telemetry::Histogram {
            count: 1,
            sum: None,
            min: None,
            max: None,
            buckets: telemetry::Buckets::new("m", vec![1], vec![]).unwrap(),
        },
        temporality: Temporality::Cumulative,
    };
    let with_unit = |mut p: Point, unit: &str| {
        p.unit = unit.into();
        p
    };
    let dir = stored(
        "agg_names_kinds",
        vec![
            with_unit(sum_point("c", 10, 1, true, 0), "By"),
            with_unit(sum_point("u", 10, 1, false, 0), "1"),
            with_unit(gauge("g", 10, &attrs("svc")), "s"),
            with_unit(metric("h", 10, &attrs("svc"), hist), "ms"),
            with_unit(gauge("dup", 10, &attrs("svc")), "s"),
            with_unit(sum_point("dup", 11, 1, true, 0), "s"),
        ],
    );
    let reader = SqliteStore::open(&dir).unwrap();
    let found: Vec<_> = reader
        .metric_names(0..DAY, 10, || false)
        .unwrap()
        .into_iter()
        .map(|m| (m.name, m.kind, m.unit))
        .collect();
    let entry = |name: &str, kind, unit: &str| (name.to_string(), kind, unit.to_string());
    assert_eq!(
        found,
        [
            entry("c", Counter, "By"),
            entry("dup", Gauge, "s"),
            entry("dup", Counter, "s"),
            entry("g", Gauge, "s"),
            entry("h", Histogram, "ms"),
            entry("u", UpDownCounter, "1"),
        ]
    );
}

#[test]
fn metric_names_count_distinct_series_across_days() {
    let dir = stored(
        "agg_names_series",
        vec![
            gauge("a", 10, &attrs("s1")),
            gauge("a", 11, &attrs("s1")),
            gauge("a", 12, &attrs("s2")),
            gauge("b", 13, &attrs("s1")),
            gauge("a", DAY + 10, &attrs("s1")),
            gauge("a", DAY + 11, &attrs("s3")),
            gauge("c", DAY + 12, &attrs("s1")),
        ],
    );
    let reader = SqliteStore::open(&dir).unwrap();
    let counts = |range, limit| {
        let found = reader.metric_names(range, limit, || false).unwrap();
        found
            .into_iter()
            .map(|m| (m.name, m.series))
            .collect::<Vec<_>>()
    };
    let pair = |name: &str, series| (name.to_string(), series);
    assert_eq!(counts(0..DAY, 10), [pair("a", 2), pair("b", 1)]);
    assert_eq!(
        counts(0..2 * DAY, 10),
        [pair("a", 3), pair("b", 1), pair("c", 1)]
    );
    assert_eq!(counts(DAY..2 * DAY, 10), [pair("a", 2), pair("c", 1)]);
    assert_eq!(counts(0..2 * DAY, 2), [pair("a", 3), pair("b", 1)]);
}

#[test]
fn metric_names_merge_by_bytes_and_split_kinds_across_days() {
    let dir = stored(
        "agg_names_merge",
        vec![
            gauge("z", 10, &attrs("s1")),
            gauge("é", 11, &attrs("s1")),
            gauge("k", 12, &attrs("s1")),
            sum_point("k", DAY + 10, 1, true, 0),
            gauge("é", DAY + 11, &attrs("s2")),
        ],
    );
    let reader = SqliteStore::open(&dir).unwrap();
    let found: Vec<_> = reader
        .metric_names(0..2 * DAY, 10, || false)
        .unwrap()
        .into_iter()
        .map(|m| (m.name, m.kind, m.series))
        .collect();
    let entry = |name: &str, kind, series| (name.to_string(), kind, series);
    assert_eq!(
        found,
        [
            entry("k", telemetry::MetricNameKind::Gauge, 1),
            entry("k", telemetry::MetricNameKind::Counter, 1),
            entry("z", telemetry::MetricNameKind::Gauge, 1),
            entry("é", telemetry::MetricNameKind::Gauge, 2),
        ]
    );
}

#[test]
fn p95_over_a_stored_cumulative_histogram() {
    let histogram = |time, counts: Vec<u64>| Point {
        start_time_unix_nano: 1,
        ..metric(
            "m",
            time,
            &attrs("svc"),
            PointValue::Histogram {
                histogram: telemetry::Histogram {
                    count: counts.iter().sum(),
                    sum: None,
                    min: None,
                    max: None,
                    buckets: telemetry::Buckets::new("m", counts, vec![0.1, 0.5, 1.0]).unwrap(),
                },
                temporality: Temporality::Cumulative,
            },
        )
    };
    let dir = stored(
        "agg_p95",
        vec![
            histogram(95 * SEC, vec![0, 0, 0, 0]),
            histogram(105 * SEC, vec![10, 80, 10, 0]),
        ],
    );
    let query = metric_query(100 * SEC, 110 * SEC, 10 * SEC, telemetry::Aggregation::P95);
    let value = first_values(&aggregate(&dir, &query, 100).unwrap())[0].unwrap();
    assert!((value - 0.75).abs() < 1e-9);
}

#[test]
fn up_down_counter_decrease_is_read_as_last() {
    let dir = stored(
        "agg_updown",
        vec![
            sum_point("m", 105 * SEC, 10, false, 0),
            sum_point("m", 115 * SEC, 4, false, 0),
        ],
    );
    let query = metric_query(100 * SEC, 130 * SEC, 10 * SEC, telemetry::Aggregation::Last);
    let result = aggregate(&dir, &query, 100).unwrap();
    assert_eq!(first_values(&result), vec![Some(10.0), Some(4.0), None]);
}

#[test]
fn aggregate_and_names_run_through_the_reader_thread() {
    let dir = temp_dir("port_aggregate");
    let store = SqliteLogStore::start(&dir).unwrap();
    write_points(
        &store,
        vec![
            gauge("m", 10, &attrs("svc")),
            gauge("m", 11, &attrs("svc")),
            gauge("other", 12, &attrs("svc")),
        ],
    );
    let query = metric_query(0, 100, 100, telemetry::Aggregation::Sum);
    let result = block_on(telemetry::MetricStore::aggregate(&store, query)).unwrap();
    assert_eq!(first_values(&result), vec![Some(6.0)]);
    let names = block_on(telemetry::MetricStore::names(&store, 0, 100, 10)).unwrap();
    let names: Vec<_> = names.into_iter().map(|m| m.name).collect();
    assert_eq!(names, ["m", "other"]);
}

#[test]
fn aggregate_errors_keep_their_kind() {
    let dir = temp_dir("port_aggregate_error");
    let store = SqliteLogStore::start(&dir).unwrap();
    write_points(&store, vec![gauge("m", 10, &attrs("svc"))]);
    let query = metric_query(0, 100, 100, telemetry::Aggregation::P95);
    let err = block_on(telemetry::MetricStore::aggregate(&store, query)).unwrap_err();
    assert!(matches!(err, QueryError::InvalidQuery(_)));
}

#[test]
fn many_non_matching_series_do_not_hit_the_series_limit() {
    let points = (0..5)
        .map(|i| gauge("m", 10 + i, &attrs(&format!("s{i}"))))
        .collect();
    let dir = stored("agg_many_series", points);
    let mut query = metric_query(0, 100, 100, telemetry::Aggregation::Sum);
    query.attributes = vec![("service.name".into(), AnyValue::String("s3".into()))];
    let limits = MetricLimits {
        series: 2,
        ..telemetry::DEFAULT_METRIC_LIMITS
    };
    let result = SqliteStore::open(&dir)
        .unwrap()
        .aggregate_metrics(&query, limits, 100, || false)
        .unwrap();
    assert_eq!(first_values(&result), vec![Some(3.0)]);
}

fn put_bytes(dir: &Path, file: &str, len: usize) {
    fs::write(dir.join(file), vec![b'x'; len]).unwrap();
}

#[test]
fn stored_bytes_counts_owned_files_only() {
    let root = temp_dir("stored_bytes_owned");
    let store = SqliteStore::open(&root).unwrap();
    let logs = logs_dir(&store);
    put_bytes(&logs, "2026-01-01.sqlite", 10);
    put_bytes(&logs, "2026-01-01.sqlite-wal", 5);
    put_bytes(&logs, "2026-01-01.sqlite-shm", 3);
    put_bytes(&logs, "notes.txt", 100);
    fs::create_dir(logs.join("2026-01-02.sqlite")).unwrap();
    put_bytes(&store.root.join("traces"), "2026-01-01.sqlite", 7);
    assert_eq!(store.stored_bytes().unwrap(), [18, 0, 7]);
}

#[cfg(unix)]
#[test]
fn stored_bytes_ignores_symlinks_named_like_day_files() {
    let dir = temp_dir("stored_bytes_symlink");
    let store = SqliteStore::open(&dir).unwrap();
    let logs = logs_dir(&store);
    fs::create_dir_all(&*dir).unwrap();
    put_bytes(&dir, "external", 1000);
    for name in ["2026-01-01.sqlite", "2026-01-01.sqlite-wal"] {
        std::os::unix::fs::symlink(dir.join("external"), logs.join(name)).unwrap();
    }
    assert_eq!(store.stored_bytes().unwrap(), [0, 0, 0]);
}

#[test]
fn stored_bytes_includes_future_days() {
    let root = temp_dir("stored_bytes_future");
    let store = SqliteStore::open(&root).unwrap();
    put_bytes(
        &logs_dir(&store),
        &format!("{}.sqlite", day_name(100_000)),
        9,
    );
    assert_eq!(store.stored_bytes().unwrap(), [9, 0, 0]);
}

#[test]
fn stored_bytes_follows_a_dropped_day() {
    let root = temp_dir("stored_bytes_drop");
    let mut store = SqliteStore::open(&root).unwrap();
    let dir = logs_dir(&store);
    put_bytes(&dir, &format!("{}.sqlite", day_name(1)), 10);
    put_bytes(&dir, &format!("{}.sqlite-wal", day_name(1)), 4);
    put_bytes(&dir, &format!("{}.sqlite", day_name(2)), 20);
    assert_eq!(store.stored_bytes().unwrap(), [34, 0, 0]);
    drop_logs(&mut store, 1);
    assert_eq!(store.stored_bytes().unwrap(), [20, 0, 0]);
}

#[test]
fn stored_bytes_through_the_port_follow_appends_and_retention() {
    let dir = temp_dir("stored_bytes_port");
    let store = SqliteLogStore::start(&dir).unwrap();
    let logs_bytes = || block_on(telemetry::StoredSize::stored_bytes(&store)).unwrap()[0];
    let resource = attrs("svc");
    let records = vec![record(10 * DAY + 1, &resource)];
    block_on(telemetry::LogStore::append(&store, records, 0)).unwrap();
    let before = logs_bytes();
    assert!(before > 0);

    put_bytes(&dir.join("logs"), &format!("{}.sqlite", day_name(1)), 123);
    assert_eq!(logs_bytes(), before + 123);

    // Dropping closes connections, which checkpoints the WAL, so compare with the disk.
    drop_through_port(&store, 5, 10 * DAY + 2);
    let on_disk: u64 = fs::read_dir(dir.join("logs"))
        .unwrap()
        .map(|entry| entry.unwrap().metadata().unwrap().len())
        .sum();
    assert_eq!(logs_bytes(), on_disk);
    assert!(
        !dir.join("logs")
            .join(format!("{}.sqlite", day_name(1)))
            .exists()
    );
}

#[test]
fn full_reader_queue_rejects_a_stored_size_read() {
    let (jobs, _) = mpsc::channel(1);
    let (reads, _queue) = mpsc::channel::<ReadJob>(1);
    reads.try_send(Box::new(|_: &SqliteStore| {})).unwrap();
    let store = SqliteLogStore {
        jobs,
        reads,
        data_dir: Arc::from(Path::new(".")),
    };
    let mut refused = Box::pin(telemetry::StoredSize::stored_bytes(&store));
    assert!(matches!(
        poll_once(&mut refused),
        std::task::Poll::Ready(Err(QueryError::StorageUnavailable))
    ));
}

fn log_count_query(start: u64, end: u64, by: &[&str]) -> LogCountQuery {
    LogCountQuery {
        query: Query {
            start_unix_nano: start,
            end_unix_nano: end,
            service: None,
            min_severity_number: None,
            attributes: Vec::new(),
            text: None,
        },
        by: by.iter().map(|key| (*key).to_owned()).collect(),
    }
}

fn append_logs(store: &SqliteLogStore, records: Vec<LogRecord>) {
    block_on(telemetry::LogStore::append(store, records, 0)).unwrap();
}

type Counted = Vec<(Option<String>, u64)>;

fn counted(store: &SqliteLogStore, query: LogCountQuery) -> Result<Counted, QueryError> {
    let mut groups: Counted = block_on(telemetry::LogStore::count(store, query))?
        .into_iter()
        .map(|g| {
            let label = g.labels.first().and_then(|(_, value)| match value {
                Some(AnyValue::String(text)) => Some(text.clone()),
                _ => None,
            });
            (label, g.count)
        })
        .collect();
    groups.sort();
    Ok(groups)
}

#[test]
fn counts_span_day_files_with_filters_and_groups() {
    let dir = temp_dir("count_logs");
    let store = SqliteLogStore::start(&dir).unwrap();
    let (a, b) = (attrs("a"), attrs("b"));
    let mut quiet = record(DAY + 20, &a);
    quiet.severity_number = 5;
    append_logs(
        &store,
        vec![record(10, &a), record(20, &a), record(DAY + 10, &b), quiet],
    );
    let all = log_count_query(0, 2 * DAY, &["service.name"]);
    assert_eq!(
        counted(&store, all.clone()).unwrap(),
        vec![(Some("a".into()), 3), (Some("b".into()), 1)]
    );

    let mut loud = all.clone();
    loud.query.min_severity_number = Some(9);
    assert_eq!(
        counted(&store, loud).unwrap(),
        vec![(Some("a".into()), 2), (Some("b".into()), 1)]
    );

    let mut only_b = all;
    only_b.query.service = Some("b".into());
    assert_eq!(
        counted(&store, only_b).unwrap(),
        vec![(Some("b".into()), 1)]
    );

    let mut text = log_count_query(0, 2 * DAY, &[]);
    text.query.text = Some("MSG 8640".into());
    assert_eq!(counted(&store, text).unwrap(), vec![(None, 2)]);
}

#[test]
fn count_range_is_half_open() {
    let dir = temp_dir("count_logs_range");
    let store = SqliteLogStore::start(&dir).unwrap();
    let r = attrs("a");
    append_logs(&store, vec![record(10, &r), record(20, &r)]);
    let count = |start, end| counted(&store, log_count_query(start, end, &[])).unwrap();
    assert_eq!(count(10, 20), vec![(None, 1)]);
    assert_eq!(count(10, 21), vec![(None, 2)]);
    assert!(count(11, 20).is_empty());
}

#[test]
fn too_many_count_groups_are_refused() {
    let dir = temp_dir("count_logs_groups");
    let store = SqliteLogStore::start(&dir).unwrap();
    let records = (0..=telemetry::MAX_LOG_GROUPS)
        .map(|n| record(10, &attrs(&n.to_string())))
        .collect();
    append_logs(&store, records);
    let err = counted(&store, log_count_query(0, DAY, &["service.name"])).unwrap_err();
    assert!(matches!(err, QueryError::InvalidQuery(_)));
}

#[test]
fn an_interrupted_count_times_out_and_the_reader_survives() {
    let dir = temp_dir("count_logs_timeout");
    let store = SqliteLogStore::start_with(&dir, Duration::ZERO).unwrap();
    let r = attrs("a");
    append_logs(&store, (0..5000).map(|n| record(10 + n, &r)).collect());
    let err = counted(&store, log_count_query(0, DAY, &[])).unwrap_err();
    assert!(matches!(err, QueryError::TimedOut));
    let empty = block_on(telemetry::MetricStore::names(&store, 5 * DAY, 6 * DAY, 10));
    assert!(empty.unwrap().is_empty());
}

#[test]
fn an_interrupted_log_search_times_out_and_the_reader_survives() {
    let dir = temp_dir("search_logs_timeout");
    let store = SqliteLogStore::start_with(&dir, Duration::ZERO).unwrap();
    let r = attrs("a");
    append_logs(&store, (0..5000).map(|n| record(10 + n, &r)).collect());
    let q = Query {
        min_severity_number: Some(10),
        ..query(0, DAY)
    };
    let result = block_on(telemetry::LogStore::scan(&store, q, 10, None));
    assert!(matches!(result, Err(QueryError::TimedOut)));
    let empty = block_on(telemetry::LogStore::scan(
        &store,
        query(5 * DAY, 6 * DAY),
        10,
        None,
    ));
    assert!(empty.unwrap().records.is_empty());
}

#[test]
#[ignore = "cost measurement, run with --release --ignored --nocapture"]
fn count_logs_cost() {
    const STEP: u64 = 10_000_000;
    let dir = temp_dir("count_logs_cost");
    let mut store = SqliteStore::open(&dir).unwrap();
    let resources: Vec<Arc<[KeyValue]>> = ["api", "db", "web"]
        .map(|service| {
            Arc::from(vec![
                kv("service.name", Some(AnyValue::String(service.into()))),
                kv("host.name", Some(AnyValue::String("host-1".into()))),
            ])
        })
        .to_vec();
    let records: Vec<_> = (0..360_000u64)
        .map(|n| {
            let mut r = record(DAY + n * STEP, &resources[usize::try_from(n).unwrap() % 3]);
            r.severity_number = if n % 20 == 0 { 17 } else { 9 };
            r.body = Some(AnyValue::String(format!("{n:0>8} {}", "x".repeat(111))));
            r.attributes = vec![
                kv("http.status", Some(AnyValue::Int(200))),
                kv("path", Some(AnyValue::String("/v1/items".into()))),
                kv("user", Some(AnyValue::String(format!("u{}", n % 50)))),
            ];
            r
        })
        .collect();
    for batch in records.chunks(1000) {
        store.append(batch).unwrap();
    }
    let last = records.last().unwrap().time_unix_nano;

    for (filtered, label) in [(true, "service+severity"), (false, "no filters")] {
        for seconds in [60, 300, 3600] {
            let mut query = log_count_query(last + 1 - seconds * 1_000_000_000, last + 1, &[]);
            if filtered {
                query.query.service = Some("api".into());
                query.query.min_severity_number = Some(17);
                query.by = vec!["service.name".into()];
            }
            let mut millis = Vec::new();
            let mut matched = 0;
            for _ in 0..3 {
                let started = std::time::Instant::now();
                let groups = store.reader().count_logs(&query, || false).unwrap();
                millis.push(started.elapsed().as_secs_f64() * 1000.0);
                matched = groups.iter().map(|g| g.count).sum::<u64>();
            }
            millis.sort_by(f64::total_cmp);
            println!(
                "{label}: window {seconds}s, rows {}, matched {matched}, median {:.1} ms",
                seconds * 100,
                millis[1]
            );
        }
    }
}

fn with_tags(time: u64, resource: &Arc<[KeyValue]>, attributes: Vec<KeyValue>) -> Point {
    Point {
        attributes,
        ..metric("m", time, resource, PointValue::Gauge(Number::Int(3)))
    }
}

fn text(value: &str) -> Option<AnyValue> {
    Some(AnyValue::String(value.into()))
}

fn tag_summary(tags: &telemetry::MetricTags) -> Vec<(String, telemetry::TagKind, u64)> {
    tags.tags
        .iter()
        .map(|t| (t.key.clone(), t.kind, t.value_count))
        .collect()
}

#[test]
fn metric_tags_count_a_series_once_across_days() {
    use telemetry::TagKind::{Point, Resource};
    let dir = stored(
        "tags_days",
        vec![
            gauge("m", 10, &attrs("svc")),
            gauge("m", DAY + 10, &attrs("svc")),
        ],
    );
    let reader = SqliteStore::open(&dir).unwrap();
    let tags = reader
        .metric_tags("m", 0..2 * DAY, 20, 1 << 20, || false)
        .unwrap();
    assert_eq!(tags.series, 1);
    assert_eq!(
        tag_summary(&tags),
        [("a".into(), Point, 1), ("service.name".into(), Resource, 1)]
    );
}

#[test]
fn metric_tags_keep_resource_and_point_apart() {
    use telemetry::TagKind::{Point, Resource};
    let resource: Arc<[KeyValue]> = Arc::from(vec![kv("k", text("r"))]);
    let dir = stored(
        "tags_kinds",
        vec![with_tags(10, &resource, vec![kv("k", text("p"))])],
    );
    let tags = SqliteStore::open(&dir)
        .unwrap()
        .metric_tags("m", 0..DAY, 20, 1 << 20, || false)
        .unwrap();
    assert_eq!(
        tag_summary(&tags),
        [("k".into(), Resource, 1), ("k".into(), Point, 1)]
    );
}

#[test]
fn metric_tags_list_most_series_first_and_cap_values() {
    let resource = attrs("svc");
    let point = |b: i64, a: &str| {
        with_tags(
            10,
            &resource,
            vec![kv("a", text(a)), kv("b", Some(AnyValue::Int(b)))],
        )
    };
    let dir = stored(
        "tags_cap",
        vec![point(1, "x"), point(2, "x"), point(3, "z"), point(4, "y")],
    );
    let tags = SqliteStore::open(&dir)
        .unwrap()
        .metric_tags("m", 0..DAY, 2, 1 << 20, || false)
        .unwrap();
    assert_eq!(tags.series, 4);
    let a = tags.tags.iter().find(|t| t.key == "a").unwrap();
    assert_eq!(a.value_count, 3);
    let listed: Vec<_> = a
        .values
        .iter()
        .map(|v| (v.value.clone(), v.series))
        .collect();
    assert_eq!(
        listed,
        [
            (AnyValue::String("x".into()), 2),
            (AnyValue::String("y".into()), 1)
        ]
    );
    assert_eq!(tags.tags[0].key, "b");
}

#[test]
fn metric_tags_of_unknown_metric_are_empty() {
    let dir = stored("tags_unknown", vec![gauge("m", 10, &attrs("svc"))]);
    let reader = SqliteStore::open(&dir).unwrap();
    assert_eq!(
        reader
            .metric_tags("other", 0..DAY, 20, 1 << 20, || false)
            .unwrap(),
        telemetry::MetricTags::default()
    );
    assert_eq!(
        reader
            .metric_tags("m", 5 * DAY..6 * DAY, 20, 1 << 20, || false)
            .unwrap(),
        telemetry::MetricTags::default()
    );
}

#[test]
fn metric_tags_refuse_to_outgrow_the_byte_budget() {
    let dir = stored("tags_budget", vec![gauge("m", 10, &attrs("svc"))]);
    let err = SqliteStore::open(&dir)
        .unwrap()
        .metric_tags("m", 0..DAY, 20, 1, || false)
        .unwrap_err();
    assert!(matches!(err, Error::Query(QueryError::InvalidQuery(_))));
}

#[test]
fn metric_without_attributes_has_a_series_and_no_tags() {
    let bare: Arc<[KeyValue]> = Arc::from(vec![]);
    let dir = stored("tags_bare", vec![with_tags(10, &bare, Vec::new())]);
    let tags = SqliteStore::open(&dir)
        .unwrap()
        .metric_tags("m", 0..DAY, 20, 1 << 20, || false)
        .unwrap();
    assert_eq!(tags.series, 1);
    assert!(tags.tags.is_empty());
}

#[test]
fn metric_tags_keep_large_ints_exact() {
    let big = (1i64 << 53) + 1;
    let dir = stored(
        "tags_big_int",
        vec![with_tags(
            10,
            &attrs("svc"),
            vec![kv("n", Some(AnyValue::Int(big)))],
        )],
    );
    let tags = SqliteStore::open(&dir)
        .unwrap()
        .metric_tags("m", 0..DAY, 20, 1 << 20, || false)
        .unwrap();
    let n = tags.tags.iter().find(|t| t.key == "n").unwrap();
    assert_eq!(n.values[0].value, AnyValue::Int(big));
}

#[test]
fn cancelled_metric_tags_are_empty() {
    let dir = stored("tags_cancelled", vec![gauge("m", 10, &attrs("svc"))]);
    let tags = SqliteStore::open(&dir)
        .unwrap()
        .metric_tags("m", 0..DAY, 20, 1 << 20, || true)
        .unwrap();
    assert_eq!(tags, telemetry::MetricTags::default());
}

const MAX: u64 = i64::MAX as u64;

fn at_max(tag: &str) -> LogRecord {
    LogRecord {
        observed_time_unix_nano: 0,
        ..tagged(MAX, tag)
    }
}

fn max_trace(trace: u8) -> Span {
    tspan(trace, 1, MAX, MAX, 0, &attrs("svc"))
}

fn scanned_times(store: &SqliteStore, range: Range<u64>) -> Vec<u64> {
    let found = store.scan(range).unwrap();
    found.iter().map(|r| r.time_unix_nano).collect()
}

fn name_list(names: Vec<telemetry::MetricName>) -> Vec<String> {
    names.into_iter().map(|m| m.name).collect()
}

#[test]
fn log_scan_at_i64_max_is_half_open() {
    let dir = temp_dir("window_log_scan");
    let mut store = SqliteStore::open(&dir).unwrap();
    store.append(&[tagged(1, "x"), at_max("x")]).unwrap();
    assert_eq!(scanned_times(&store, 0..MAX), [1]);
    assert_eq!(scanned_times(&store, 0..MAX + 1), [1, MAX]);
    assert_eq!(scanned_times(&store, 0..u64::MAX), [1, MAX]);
    assert!(scanned_times(&store, MAX + 1..u64::MAX).is_empty());
}

#[test]
fn metric_scan_above_i64_max_is_empty() {
    let dir = stored(
        "window_metric_scan",
        vec![
            gauge("m", 10, &attrs("svc")),
            gauge("m", MAX, &attrs("svc")),
        ],
    );
    let reader = SqliteStore::open(&dir).unwrap();
    assert!(reader.scan_metrics(MAX + 1..u64::MAX).unwrap().is_empty());
    assert_eq!(reader.scan_metrics(0..u64::MAX).unwrap().len(), 2);
    assert_eq!(reader.scan_metrics(0..MAX).unwrap().len(), 1);
}

#[test]
fn aggregate_bounds_rows_in_sql_at_i64_max() {
    let dir = stored(
        "window_aggregate",
        vec![
            gauge("m", MAX - 1, &attrs("svc")),
            gauge("m", MAX, &attrs("svc")),
        ],
    );
    let reader = SqliteStore::open(&dir).unwrap();
    let run = |start, end, step| {
        let query = metric_query(start, end, step, telemetry::Aggregation::Sum);
        reader.aggregate_metrics(&query, telemetry::DEFAULT_METRIC_LIMITS, 1, || false)
    };
    let inside = run(MAX - 1, MAX, 1).unwrap();
    assert_eq!(inside.groups.len(), 1);
    assert_eq!(first_values(&inside), [Some(3.0)]);
    let above = run(MAX + 1, u64::MAX, u64::MAX).unwrap();
    assert_eq!(above.timestamps_unix_nano, [MAX + 1]);
    assert!(above.groups.is_empty());
    assert!(matches!(
        run(MAX + 1, u64::MAX, 0),
        Err(Error::Query(QueryError::InvalidQuery(_)))
    ));
}

#[test]
fn cursor_above_the_window_is_absent() {
    let dir = temp_dir("window_cursor");
    let mut store = SqliteStore::open(&dir).unwrap();
    store
        .append(&[tagged(1, "c"), at_max("a"), at_max("b")])
        .unwrap();
    let above = Cursor {
        time_unix_nano: MAX + 1,
        sequence: 0,
    };
    let all = query(0, u64::MAX);
    let page = store.search(&all, 10, Some(above), DEFAULT_BUDGET, || false);
    assert_eq!(tags(&[page.unwrap()]), ["b", "a", "c"]);
    assert_eq!(tags(&pages(&store, &all, 1)), ["b", "a", "c"]);

    let (_dir, store) = trace_store("window_cursor_traces", vec![max_trace(1), max_trace(2)]);
    let all = tquery(0, u64::MAX);
    let page = store.search_traces(&all, 10, Some(above), DEFAULT_BUDGET, || false);
    assert_eq!(trace_ids(&[page.unwrap()]), [2, 1]);
    assert_eq!(
        trace_ids(&trace_pages(&store, &all, 1, DEFAULT_BUDGET)),
        [2, 1]
    );
}

#[test]
fn metric_names_and_tags_stop_at_the_last_storable_day() {
    let dir = stored("window_names_tags", vec![gauge("m", MAX, &attrs("svc"))]);
    let beyond = format!("{}.sqlite", day_name(MAX / DAY + 1));
    fs::write(dir.join("metrics").join(beyond), b"not a database").unwrap();
    let reader = SqliteStore::open(&dir).unwrap();
    let range = (MAX / DAY) * DAY..u64::MAX;
    let names = reader.metric_names(range.clone(), 10, || false).unwrap();
    assert_eq!(name_list(names), ["m"]);
    let found = reader
        .metric_tags("m", range, 20, 1 << 20, || false)
        .unwrap();
    assert_eq!(found.series, 1);
}

#[test]
fn a_midnight_bound_reads_one_day() {
    let dir = temp_dir("window_midnight");
    let mut store = SqliteStore::open(&dir).unwrap();
    store
        .append(&[tagged(DAY - 1, "x"), tagged(DAY, "x")])
        .unwrap();
    assert_eq!(scanned_times(&store, 0..DAY), [DAY - 1]);
    assert_eq!(scanned_times(&store, DAY..2 * DAY), [DAY]);
    assert_eq!(times(&pages(&store, &query(0, DAY), 10)), [DAY - 1]);
    let counts = store
        .count_logs(
            &LogCountQuery {
                query: query(0, DAY),
                by: Vec::new(),
            },
            || false,
        )
        .unwrap();
    assert_eq!(counts.iter().map(|c| c.count).sum::<u64>(), 1);
}

fn host_point(name: &str, time: u64, host: &str) -> Point {
    Point {
        attributes: vec![kv("host", Some(AnyValue::String(host.into())))],
        ..gauge(name, time, &attrs("svc"))
    }
}

#[test]
fn a_midnight_bound_reads_one_day_of_metrics() {
    let dir = stored(
        "window_midnight_metrics",
        vec![
            host_point("m", DAY - 1, "a"),
            host_point("m", DAY, "b"),
            host_point("n", DAY, "a"),
        ],
    );
    let reader = SqliteStore::open(&dir).unwrap();
    let hosts = |range| {
        let found = reader
            .metric_tags("m", range, 20, 1 << 20, || false)
            .unwrap();
        let host = found.tags.iter().find(|tag| tag.key == "host").unwrap();
        let values = host.values.iter().map(|v| v.value.clone());
        (found.series, values.collect::<Vec<_>>())
    };
    let host = |name: &str| vec![AnyValue::String(name.into())];
    assert_eq!(hosts(0..DAY), (1, host("a")));
    assert_eq!(hosts(DAY..2 * DAY), (1, host("b")));

    let mut query = metric_query(0, DAY, DAY, telemetry::Aggregation::Sum);
    query.by = vec!["host".into()];
    let result = reader
        .aggregate_metrics(&query, telemetry::DEFAULT_METRIC_LIMITS, 100, || false)
        .unwrap();
    assert_eq!(result.groups.len(), 1);
    assert_eq!(
        result.groups[0].labels,
        [("host".into(), Some(AnyValue::String("a".into())))]
    );
    let names = reader.metric_names(0..DAY, 10, || false).unwrap();
    assert_eq!(name_list(names), ["m"]);
}

#[test]
fn a_midnight_bound_reads_one_day_of_traces() {
    let r = attrs("svc");
    let spans = vec![
        tspan(1, 1, DAY - 1, DAY - 1, 0, &r),
        tspan(2, 1, DAY, DAY, 0, &r),
    ];
    let (_dir, store) = trace_store("window_midnight_traces", spans);
    let found = trace_pages(&store, &tquery(0, DAY), 10, DEFAULT_BUDGET);
    assert_eq!(trace_ids(&found), [1]);
}

#[test]
fn window_is_half_open_and_stops_at_i64_max() {
    for empty in [5..5, Range { start: 6, end: 5 }, MAX + 1..u64::MAX] {
        assert_eq!(Window::new(empty), None);
    }
    let wide = Window::new(0..u64::MAX).unwrap();
    assert_eq!(wide.last(), MAX);
    assert_eq!(wide.days(), 0..=MAX / DAY);
    assert_eq!(wide.sql(), (0, i64::MAX));
    assert_eq!(Window::new(0..MAX).unwrap().last(), MAX - 1);
    let top = Window::new(MAX..MAX + 1).unwrap();
    assert_eq!((top.last(), top.sql().0), (MAX, i64::MAX));
    let first_day = Window::new(0..DAY).unwrap();
    assert_eq!((first_day.days(), first_day.last()), (0..=0, DAY - 1));
    assert_eq!(Window::new(DAY..DAY + 1).unwrap().days(), 1..=1);
}

#[test]
fn cursor_days_are_capped_by_the_window() {
    let wide = Window::new(0..u64::MAX).unwrap();
    assert_eq!(wide.days_until(None), wide.days());
    assert_eq!(wide.days_until(Some(MAX)), 0..=MAX / DAY);
    assert_eq!(wide.days_until(Some(u64::MAX)), 0..=MAX / DAY);
    assert_eq!(wide.days_from(MAX), MAX / DAY..=MAX / DAY);
    let first = Window::new(0..DAY).unwrap();
    assert_eq!(first.days_until(Some(DAY)), 0..=0);
    assert_eq!(first.days_from(0), 0..=0);
    let three = Window::new(0..3 * DAY).unwrap();
    assert_eq!(three.days_until(Some(DAY - 1)), 0..=0);
    assert_eq!(three.days_until(Some(DAY)), 0..=1);
    assert_eq!(three.days_until(Some(DAY + 1)), 0..=1);
    assert_eq!(three.days_from(DAY - 1), 0..=2);
    assert_eq!(three.days_from(DAY), 1..=2);
    let later = Window::new(2 * DAY..3 * DAY).unwrap();
    assert!(later.days_until(Some(DAY)).is_empty());
    assert_eq!(later.days_from(DAY), 1..=2);
}

fn runner_store(reads: mpsc::Sender<ReadJob>) -> SqliteLogStore {
    let (jobs, _) = mpsc::channel(1);
    SqliteLogStore {
        jobs,
        reads,
        data_dir: Arc::from(Path::new(".")),
    }
}

fn started_store(name: &str) -> (TempDir, SqliteLogStore) {
    let dir = temp_dir(name);
    let store = SqliteLogStore::start(&dir).unwrap();
    (dir, store)
}

fn poll_once<T>(future: &mut std::pin::Pin<Box<impl Future<Output = T>>>) -> std::task::Poll<T> {
    future
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
}

const RUNNER_WAIT: Duration = Duration::from_secs(10);

/// Polls `future` until it is ready, failing the test once `deadline` has passed.
fn poll_until<T>(future: impl Future<Output = T>, deadline: std::time::Instant) -> T {
    let mut future = Box::pin(future);
    loop {
        if let std::task::Poll::Ready(value) = poll_once(&mut future) {
            return value;
        }
        assert!(std::time::Instant::now() < deadline, "the runner stalled");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_read_passes_a_query_error_through() {
    let (_dir, store) = started_store("runner_query_error");
    let err = block_on(
        store.read(|_, _| -> Result<(), Error> { Err(QueryError::InvalidQuery("x").into()) }),
    )
    .unwrap_err();
    assert!(matches!(err, QueryError::InvalidQuery("x")));
}

#[test]
fn an_interrupted_read_is_a_timeout() {
    let (_dir, store) = started_store("runner_interrupted");
    let err = block_on(store.read(|_, _| -> Result<(), Error> {
        Err(Error::Sqlite(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_INTERRUPT),
            None,
        )))
    }))
    .unwrap_err();
    assert!(matches!(err, QueryError::TimedOut));
}

#[test]
fn a_failed_read_keeps_its_cause() {
    let (_dir, store) = started_store("runner_cause");
    let err =
        block_on(store.read(|_, _| -> Result<(), Error> {
            Err(Error::Io(std::io::Error::other("disk gone")))
        }))
        .unwrap_err();
    assert!(matches!(err, QueryError::ReadFailed(_)));
    let source = std::error::Error::source(&err).unwrap();
    assert!(matches!(source.downcast_ref::<Error>(), Some(Error::Io(_))));
}

#[test]
fn an_abandoned_queued_read_never_runs() {
    use std::sync::atomic::{AtomicBool, Ordering};

    let (_dir, store) = started_store("runner_abandoned");
    let (go, wait) = std::sync::mpsc::channel::<()>();
    store
        .reads
        .try_send(Box::new(move |_| {
            let _ = wait.recv();
        }))
        .unwrap();
    let ran = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&ran);
    let mut abandoned = Box::pin(store.read(move |_, _| {
        flag.store(true, Ordering::SeqCst);
        Ok::<(), Error>(())
    }));
    assert!(poll_once(&mut abandoned).is_pending());
    drop(abandoned);
    go.send(()).unwrap();
    let deadline = std::time::Instant::now() + RUNNER_WAIT;
    poll_until(store.read(|_, _| Ok::<(), Error>(())), deadline).unwrap();
    assert!(!ran.load(Ordering::SeqCst));
}

#[test]
fn a_read_dropped_while_running_sees_cancelled() {
    let (_dir, store) = started_store("runner_dropped_running");
    let (started_tx, started_rx) = std::sync::mpsc::channel::<()>();
    let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
    let (seen_tx, seen_rx) = std::sync::mpsc::channel::<bool>();
    let mut running = Box::pin(store.read(move |_, cancelled| {
        started_tx.send(()).unwrap();
        go_rx.recv().unwrap();
        seen_tx.send(cancelled()).unwrap();
        Ok::<(), Error>(())
    }));
    assert!(poll_once(&mut running).is_pending());
    started_rx.recv_timeout(RUNNER_WAIT).unwrap();
    drop(running);
    go_tx.send(()).unwrap();
    assert!(seen_rx.recv_timeout(RUNNER_WAIT).unwrap());
}

#[test]
fn a_full_read_queue_is_unavailable() {
    let (reads, _queue) = mpsc::channel::<ReadJob>(1);
    reads.try_send(Box::new(|_: &SqliteStore| {})).unwrap();
    let store = runner_store(reads);
    let mut refused = Box::pin(store.read(|_, _| Ok::<(), Error>(())));
    assert!(matches!(
        poll_once(&mut refused),
        std::task::Poll::Ready(Err(QueryError::StorageUnavailable))
    ));
}

#[test]
fn a_read_on_a_stopped_reader_fails() {
    let (reads, queue) = mpsc::channel::<ReadJob>(1);
    let store = runner_store(reads);
    let mut pending = Box::pin(store.read(|_, _| Ok::<(), Error>(())));
    assert!(poll_once(&mut pending).is_pending());
    drop(queue);
    let err = block_on(pending).unwrap_err();
    assert!(matches!(err, QueryError::ReadFailed(_)));
    let source = std::error::Error::source(&err).unwrap();
    assert_eq!(source.to_string(), "reader stopped");
}

#[test]
fn a_panicking_read_stops_the_reader() {
    let (_dir, store) = started_store("runner_panic");
    let deadline = std::time::Instant::now() + RUNNER_WAIT;
    let panicking = store.read(|_, _| -> Result<(), Error> { panic!("boom") });
    let err = poll_until(panicking, deadline).unwrap_err();
    assert!(matches!(err, QueryError::ReadFailed(_)));
    while !store.reads.is_closed() {
        assert!(
            std::time::Instant::now() < deadline,
            "the reader outlived a panicking read"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    let mut next = Box::pin(store.read(|_, _| Ok::<(), Error>(())));
    assert!(matches!(
        poll_once(&mut next),
        std::task::Poll::Ready(Err(QueryError::StorageUnavailable))
    ));
}

fn metrics_file(dir: &Path, index: u64) -> PathBuf {
    dir.join("metrics")
        .join(format!("{}.{}", day_name(index), files::MAIN_EXT))
}

fn series_index_exists(dir: &Path, index: u64) -> bool {
    Connection::open(metrics_file(dir, index))
        .unwrap()
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name = 'series_name')",
            [],
            |row| row.get(0),
        )
        .unwrap()
}

fn drop_series_index(dir: &Path, index: u64) {
    Connection::open(metrics_file(dir, index))
        .unwrap()
        .execute_batch("DROP INDEX series_name")
        .unwrap();
}

fn start_indexed(dir: &Path) -> SqliteLogStore {
    let store = SqliteLogStore::start(dir).unwrap();
    block_on(store.index_old_series());
    store
}

fn query_plan(conn: &Connection, sql: &str, binds: &[&str]) -> Vec<String> {
    conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
        .unwrap()
        .query_map(rusqlite::params_from_iter(binds), |row| row.get(3))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

const COVERING_PLAN: [&str; 1] = ["SCAN series USING COVERING INDEX series_names_list"];

#[test]
fn series_reads_search_by_name_and_the_names_listing_reads_its_covering_index() {
    let dir = stored("series_plans", vec![gauge("m", 10, &attrs("svc"))]);
    let conn = Connection::open(metrics_file(&dir, 0)).unwrap();
    assert_eq!(
        query_plan(&conn, read::SERIES_NAMES_SQL, &[]),
        COVERING_PLAN
    );
    assert_eq!(
        query_plan(&conn, read::SERIES_AGGREGATE_SQL, &["m"]),
        ["SEARCH series USING INDEX series_name (name=?)"]
    );
    // Without ANALYZE statistics the planner picks the covering index for the tags read.
    assert_eq!(
        query_plan(&conn, read::SERIES_TAGS_SQL, &["m"]),
        ["SEARCH series USING INDEX series_names_list (name=?)"]
    );
}

#[test]
fn an_old_metrics_day_file_of_each_layout_gets_the_names_list_index_at_start() {
    for layout in [
        read::Layout::Bounds,
        read::Layout::Inline,
        read::Layout::Rowid,
    ] {
        let dir = temp_dir(&format!("names_list_backfill_{layout:?}"));
        match layout {
            read::Layout::Rowid => rowid_day(&dir, 0),
            read::Layout::Inline => inline_day(&dir, 0),
            read::Layout::Bounds => {}
        }
        SqliteStore::open(&dir)
            .unwrap()
            .append_metrics(&[gauge("m", 10, &attrs("svc"))])
            .unwrap();
        Connection::open(metrics_file(&dir, 0))
            .unwrap()
            .execute_batch("DROP INDEX IF EXISTS series_names_list")
            .unwrap();

        let _store = start_indexed(&dir);

        assert_eq!(day_layout(&dir, 0), layout);
        let conn = Connection::open(metrics_file(&dir, 0)).unwrap();
        assert_eq!(
            query_plan(&conn, read::SERIES_NAMES_SQL, &[]),
            COVERING_PLAN,
            "{layout:?}"
        );
    }
}

#[test]
fn an_old_metrics_day_file_gets_the_series_name_index_at_start() {
    let dir = stored(
        "series_backfill",
        vec![with_tags(10, &attrs("svc"), vec![kv("a", text("x"))])],
    );
    drop_series_index(&dir, 0);
    assert!(!series_index_exists(&dir, 0));
    let tags = |dir: &Path| {
        SqliteStore::open(dir)
            .unwrap()
            .metric_tags("m", 0..DAY, 20, 1 << 20, || false)
            .unwrap()
    };
    let before = tags(&dir);
    assert_eq!(before.series, 1);
    assert!(!before.tags.is_empty());

    let _store = start_indexed(&dir);

    assert!(series_index_exists(&dir, 0));
    assert_eq!(tags(&dir), before);
}

#[test]
fn an_unreadable_metrics_day_file_does_not_stop_the_backfill() {
    let dir = stored(
        "series_backfill_garbage",
        vec![gauge("m", DAY + 10, &attrs("svc"))],
    );
    drop_series_index(&dir, 1);
    fs::write(metrics_file(&dir, 0), b"not a database").unwrap();

    let store = start_indexed(&dir);

    write_points(&store, vec![gauge("m", 2 * DAY + 10, &attrs("svc"))]);
    assert!(series_index_exists(&dir, 1));
}

#[test]
fn a_half_built_metrics_day_file_is_skipped_by_the_series_backfill() {
    for tables in 1..3 {
        let dir = stored(
            &format!("series_backfill_half_built_{tables}"),
            vec![gauge("m", DAY + 10, &attrs("svc"))],
        );
        drop_series_index(&dir, 1);
        half_built_day(&dir, 0, tables);

        start_indexed(&dir);

        assert!(!series_index_exists(&dir, 0), "tables={tables}");
        assert!(series_index_exists(&dir, 1), "tables={tables}");
    }
}

#[test]
fn a_failed_series_name_index_does_not_fail_writes_to_that_day() {
    let dir = stored("series_index_fails", vec![gauge("m", 10, &attrs("svc"))]);
    drop_series_index(&dir, 0);
    Connection::open(metrics_file(&dir, 0))
        .unwrap()
        .execute_batch("DROP INDEX IF EXISTS series_names_list; CREATE TABLE series_name(x)")
        .unwrap();

    let store = start_indexed(&dir);
    assert!(names_list_index_exists(&dir, 0));

    for i in 0..=MAX_WRITE_FAILURES as u64 {
        let point = gauge("m", 20 + i, &attrs("svc"));
        block_on(telemetry::MetricStore::append(&store, vec![point])).unwrap();
    }
    assert_eq!(
        metrics_count(&dir, &day_name(0), "points"),
        i64::try_from(2 + MAX_WRITE_FAILURES).unwrap()
    );
    assert!(names_list_index_exists(&dir, 0));
}

fn names_list_index_exists(dir: &Path, index: u64) -> bool {
    Connection::open(metrics_file(dir, index))
        .unwrap()
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name = 'series_names_list')",
            [],
            |row| row.get(0),
        )
        .unwrap()
}

fn day_layout(dir: &Path, index: u64) -> read::Layout {
    read::layout(&Connection::open(metrics_file(dir, index)).unwrap())
        .unwrap()
        .unwrap()
}

fn inline_day(dir: &Path, index: u64) {
    drop(SqliteStore::open(dir).unwrap());
    Connection::open(metrics_file(dir, index))
        .unwrap()
        .execute_batch(INLINE_METRICS_SCHEMA)
        .unwrap();
}

fn rowid_day(dir: &Path, index: u64) {
    drop(SqliteStore::open(dir).unwrap());
    Connection::open(metrics_file(dir, index))
        .unwrap()
        .execute_batch(ROWID_METRICS_SCHEMA)
        .unwrap();
}

fn int_gauge(name: &str, time: u64, value: i64) -> Point {
    metric(
        name,
        time,
        &attrs("svc"),
        PointValue::Gauge(Number::Int(value)),
    )
}

#[test]
fn a_new_metrics_day_file_clusters_points_by_series() {
    let dir = stored("clustered_plans", vec![gauge("m", 10, &attrs("svc"))]);
    let conn = Connection::open(metrics_file(&dir, 0)).unwrap();
    assert_eq!(read::layout(&conn).unwrap(), Some(read::Layout::Bounds));
    let bounds = "SEARCH b USING INTEGER PRIMARY KEY (rowid=?) LEFT-JOIN";
    assert_eq!(
        query_plan(&conn, read::POINTS_IN_RANGE_SQL, &["1", "0", "5"]),
        [
            "SEARCH p USING PRIMARY KEY (series=? AND time>? AND time<?)",
            bounds
        ]
    );
    assert_eq!(
        query_plan(&conn, read::POINTS_BEFORE_SQL, &["1", "5"]),
        ["SEARCH p USING PRIMARY KEY (series=? AND time<?)", bounds]
    );
}

fn tie_store(name: &str, layout: read::Layout) -> TempDir {
    let dir = temp_dir(name);
    match layout {
        read::Layout::Rowid => rowid_day(&dir, 0),
        read::Layout::Inline => inline_day(&dir, 0),
        read::Layout::Bounds => {}
    }
    let batches = [
        vec![
            counter_point(5, 1),
            counter_point(10, 5),
            counter_point(20, 11),
            int_gauge("g", 10, 2),
            int_gauge("g", 20, 4),
        ],
        vec![
            counter_point(5, 2),
            counter_point(10, 9),
            int_gauge("g", 10, 9),
        ],
    ];
    for batch in batches {
        SqliteStore::open(&dir)
            .unwrap()
            .append_metrics(&batch)
            .unwrap();
    }
    dir
}

/// In range the first stored point wins; a tie before the range takes the last stored as the
/// reference (today's behaviour).
#[test]
fn equal_timestamps_read_the_same_from_every_layout() {
    let read = |dir: &Path, name: &str, aggregation| {
        let query = MetricQuery {
            name: name.into(),
            ..metric_query(10, 30, 20, aggregation)
        };
        first_values(&aggregate(dir, &query, 100).unwrap())
    };
    for layout in [
        read::Layout::Rowid,
        read::Layout::Inline,
        read::Layout::Bounds,
    ] {
        let dir = tie_store(&format!("ties_{layout:?}"), layout);
        assert_eq!(day_layout(&dir, 0), layout);
        assert_eq!(
            read(&dir, "g", telemetry::Aggregation::Avg),
            [Some(3.0)],
            "{layout:?}"
        );
        assert_eq!(
            read(&dir, "g", telemetry::Aggregation::Last),
            [Some(4.0)],
            "{layout:?}"
        );
        assert_eq!(
            read(&dir, "m", telemetry::Aggregation::Rate),
            [Some(450_000_000.0)],
            "{layout:?}"
        );
    }
}

#[test]
fn a_range_over_a_rowid_day_and_a_clustered_day_reads_both() {
    let dir = temp_dir("mixed_layouts");
    rowid_day(&dir, 0);
    let points = vec![
        int_gauge("g", 10, 2),
        int_gauge("g", 20, 4),
        int_gauge("g", DAY + 10, 6),
    ];
    SqliteStore::open(&dir)
        .unwrap()
        .append_metrics(&points)
        .unwrap();
    assert_eq!(day_layout(&dir, 0), read::Layout::Rowid);
    assert_eq!(day_layout(&dir, 1), read::Layout::Bounds);
    let query = MetricQuery {
        name: "g".into(),
        ..metric_query(0, 2 * DAY, 2 * DAY, telemetry::Aggregation::Avg)
    };
    assert_eq!(
        first_values(&aggregate(&dir, &query, 100).unwrap()),
        [Some(4.0)]
    );
    assert_eq!(read_points(&dir, 2 * DAY), points);
}

#[test]
fn a_rowid_day_file_keeps_its_layout_when_written() {
    let dir = temp_dir("rowid_kept");
    rowid_day(&dir, 0);
    SqliteStore::open(&dir)
        .unwrap()
        .append_metrics(&[gauge("m", 10, &attrs("svc"))])
        .unwrap();
    assert_eq!(day_layout(&dir, 0), read::Layout::Rowid);
    let index: bool = Connection::open(metrics_file(&dir, 0))
        .unwrap()
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name = 'points_series_time')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(index);
    assert_eq!(metrics_count(&dir, &day_name(0), "points"), 1);
}

#[test]
fn a_rate_in_a_clustered_day_takes_its_baseline_from_a_rowid_day() {
    let dir = temp_dir("baseline_rowid_day");
    rowid_day(&dir, 0);
    let points = vec![
        counter_point(DAY - 5 * SEC, 100),
        counter_point(DAY + 5 * SEC, 150),
        counter_point(DAY + 15 * SEC, 250),
    ];
    SqliteStore::open(&dir)
        .unwrap()
        .append_metrics(&points)
        .unwrap();
    assert_eq!(day_layout(&dir, 0), read::Layout::Rowid);
    assert_eq!(day_layout(&dir, 1), read::Layout::Bounds);
    let query = metric_query(DAY, DAY + 20 * SEC, 10 * SEC, telemetry::Aggregation::Rate);
    let result = aggregate(&dir, &query, 100).unwrap();
    assert_eq!(first_values(&result), vec![Some(5.0), Some(10.0)]);
}

fn bounds_point(time: u64, bounds: &[f64]) -> Point {
    histogram_point(
        time,
        Temporality::Delta,
        &[1, 2, 0][..=bounds.len()],
        bounds,
    )
}

#[test]
fn a_new_metrics_day_file_stores_each_set_of_bounds_once() {
    let points: Vec<Point> = (0..100)
        .map(|i| bounds_point(10 + i, &[0.5, 1.5]))
        .chain((0..50).map(|i| bounds_point(200 + i, &[10.0, 20.0])))
        .collect();
    let dir = stored("bounds_once", points.clone());
    assert_eq!(day_layout(&dir, 0), read::Layout::Bounds);
    assert_eq!(metrics_count(&dir, &day_name(0), "bounds"), 2);
    assert_eq!(
        metrics_count(&dir, &day_name(0), "points WHERE bounds IS NOT NULL"),
        150
    );
    let conn = Connection::open(metrics_file(&dir, 0)).unwrap();
    let values: Vec<Vec<u8>> = conn
        .prepare("SELECT value FROM points")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(values.len(), 150);
    for value in &values {
        assert!(
            wire::Histogram::decode(value.as_slice())
                .unwrap()
                .explicit_bounds
                .is_empty()
        );
    }
    let kind = telemetry::MetricKind::Histogram {
        temporality: Temporality::Delta,
    };
    let err = codec::read_value(
        "m",
        kind,
        rusqlite::types::Value::Blob(values[0].clone()),
        None,
    )
    .unwrap_err();
    assert!(
        matches!(err, Error::Query(QueryError::BucketMismatch(_))),
        "{err}"
    );
    assert_eq!(read_points(&dir, 1000), points);
}

#[test]
fn histogram_bounds_changing_mid_day_read_the_same_in_every_layout() {
    let points = vec![
        histogram_point(10 * SEC, Temporality::Delta, &[0, 10, 0], &[1.0, 2.0]),
        histogram_point(70 * SEC, Temporality::Delta, &[0, 10, 0], &[10.0, 20.0]),
    ];
    let query = metric_query(0, 120 * SEC, 60 * SEC, telemetry::Aggregation::P95);
    let mut results = Vec::new();
    for layout in [
        read::Layout::Rowid,
        read::Layout::Inline,
        read::Layout::Bounds,
    ] {
        let dir = temp_dir(&format!("bounds_mid_day_{layout:?}"));
        match layout {
            read::Layout::Rowid => rowid_day(&dir, 0),
            read::Layout::Inline => inline_day(&dir, 0),
            read::Layout::Bounds => {}
        }
        SqliteStore::open(&dir)
            .unwrap()
            .append_metrics(&points)
            .unwrap();
        assert_eq!(day_layout(&dir, 0), layout);
        assert_eq!(read_points(&dir, DAY), points);
        results.push(first_values(&aggregate(&dir, &query, 100).unwrap()));
    }
    assert_ne!(results[0][0], results[0][1]);
    assert_eq!(results[1], results[0]);
    assert_eq!(results[2], results[0]);
}

#[test]
fn a_histogram_with_inline_bounds_in_a_new_file_reads_back() {
    let stored_point = bounds_point(20, &[0.5, 1.5]);
    let dir = stored("bounds_inline_in_new_file", vec![stored_point.clone()]);
    assert_eq!(day_layout(&dir, 0), read::Layout::Bounds);
    let inline_point = bounds_point(10, &[10.0, 20.0]);
    let (value, _) = codec::value_to_sql(&inline_point.value, true);
    let conn = Connection::open(metrics_file(&dir, 0)).unwrap();
    let series: i64 = conn
        .query_row("SELECT id FROM series", [], |row| row.get(0))
        .unwrap();
    conn.execute(
        "INSERT INTO points(series, time, seq, start_time, flags, value)
         VALUES (?1, 10, 0, 9, 0, ?2)",
        rusqlite::params![series, value],
    )
    .unwrap();
    assert_eq!(
        read_points(&dir, 100),
        [inline_point.clone(), stored_point.clone()]
    );
    let query = metric_query(0, 100, 100, telemetry::Aggregation::P95);
    let reference = temp_dir("bounds_inline_in_new_file_reference");
    inline_day(&reference, 0);
    SqliteStore::open(&reference)
        .unwrap()
        .append_metrics(&[inline_point, stored_point])
        .unwrap();
    let expected = first_values(&aggregate(&reference, &query, 100).unwrap());
    assert_eq!(
        first_values(&aggregate(&dir, &query, 100).unwrap()),
        expected
    );
}

#[test]
fn older_layouts_get_an_empty_bounds_table_and_keep_their_layout() {
    let dir = temp_dir("bounds_older_layouts");
    rowid_day(&dir, 0);
    inline_day(&dir, 1);
    let points = vec![
        bounds_point(10, &[0.5, 1.5]),
        bounds_point(DAY + 10, &[0.5, 1.5]),
    ];
    SqliteStore::open(&dir)
        .unwrap()
        .append_metrics(&points)
        .unwrap();
    for (index, layout) in [(0, read::Layout::Rowid), (1, read::Layout::Inline)] {
        let name = day_name(index);
        assert_eq!(
            metrics_count(&dir, &name, "sqlite_schema WHERE name = 'bounds'"),
            1
        );
        assert_eq!(day_layout(&dir, index), layout);
        assert_eq!(metrics_count(&dir, &name, "bounds"), 0);
        assert_eq!(metrics_count(&dir, &name, "points"), 1);
    }
    assert_eq!(read_points(&dir, 2 * DAY), points);
}

fn table_names(conn: &Connection) -> Vec<String> {
    conn.prepare("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

fn dir_names(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn a_failed_day_file_setup_leaves_no_day_file() {
    let dir = temp_dir("failed_day_setup");
    let store = SqliteStore::open(&dir).unwrap();
    let path = metrics_file(&dir, 0);
    let result = files::create_day(&path, &[schema::METRICS_SCHEMA, "CREATE TABLE series(x)"]);
    assert!(result.is_err());
    assert!(!path.exists());
    assert!(path.with_extension("sqlite-new").exists());
    assert!(store.scan_metrics(0..DAY).unwrap().is_empty());
    assert!(store.metric_names(0..DAY, 10, || false).unwrap().is_empty());
}

#[test]
fn a_day_file_left_mid_setup_by_a_crash_reads_empty_then_gets_all_its_tables() {
    let dir = temp_dir("crashed_day_setup");
    let store = SqliteLogStore::start(&dir).unwrap();
    let path = metrics_file(&dir, 0);
    let leftover = path.with_extension("sqlite-new");
    fs::write(&leftover, b"half built").unwrap();
    let reader = SqliteStore::open(&dir).unwrap();
    assert!(reader.scan_metrics(0..DAY).unwrap().is_empty());
    assert!(
        reader
            .metric_names(0..DAY, 10, || false)
            .unwrap()
            .is_empty()
    );

    write_points(&store, vec![gauge("m", 10, &attrs("svc"))]);

    assert!(!leftover.exists());
    let tables = table_names(&Connection::open(&path).unwrap());
    assert_eq!(tables, ["batches", "bounds", "points", "series"]);
    assert!(series_index_exists(&dir, 0));
    assert!(names_list_index_exists(&dir, 0));
    assert_eq!(read_points(&dir, DAY).len(), 1);
}

#[test]
fn a_created_day_file_is_in_wal_mode_with_no_sidecars() {
    let dir = temp_dir("created_day_wal");
    drop(SqliteStore::open(&dir).unwrap());
    let path = metrics_file(&dir, 0);
    files::create_day(&path, &[schema::METRICS_SCHEMA, schema::BATCHES_SCHEMA]).unwrap();
    let names = dir_names(&dir.join("metrics"));
    assert_eq!(names, ["1970-01-01.sqlite"]);
    let reader =
        Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let mode: String = reader
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .unwrap();
    assert_eq!(mode, "wal");
}

fn half_built_day(dir: &Path, index: u64, tables: usize) {
    let path = metrics_file(dir, index);
    if tables == 0 {
        fs::write(path, b"").unwrap();
        return;
    }
    let statements: String = schema::METRICS_SCHEMA
        .split_inclusive(';')
        .take(tables)
        .collect();
    Connection::open(path)
        .unwrap()
        .execute_batch(&statements)
        .unwrap();
}

#[test]
fn a_half_built_metrics_day_file_contributes_nothing() {
    let points = vec![
        counter_point(10 * SEC, 100),
        counter_point(2 * DAY + 5 * SEC, 150),
        counter_point(2 * DAY + 15 * SEC, 250),
    ];
    let reference = stored("half_built_reference", points.clone());
    let reference_store = SqliteStore::open(&reference).unwrap();
    let sums = metric_query(0, 3 * DAY, DAY, telemetry::Aggregation::Sum);
    let rates = metric_query(
        2 * DAY,
        2 * DAY + 20 * SEC,
        10 * SEC,
        telemetry::Aggregation::Rate,
    );
    for tables in 0..3 {
        let dir = stored(&format!("half_built_{tables}"), points.clone());
        half_built_day(&dir, 1, tables);
        let store = SqliteStore::open(&dir).unwrap();
        assert_eq!(
            store.scan_metrics(0..3 * DAY).unwrap().len(),
            3,
            "tables={tables}"
        );
        assert_eq!(
            aggregate(&dir, &sums, 100).unwrap(),
            aggregate(&reference, &sums, 100).unwrap(),
            "tables={tables}"
        );
        assert_eq!(
            aggregate(&dir, &rates, 100).unwrap(),
            aggregate(&reference, &rates, 100).unwrap(),
            "tables={tables}"
        );
        let names = store.metric_names(0..3 * DAY, 10, || false).unwrap();
        assert_eq!(
            names,
            reference_store
                .metric_names(0..3 * DAY, 10, || false)
                .unwrap(),
            "tables={tables}"
        );
        assert_eq!(names.len(), 1, "tables={tables}");
        let tags = store
            .metric_tags("m", 0..3 * DAY, 20, 1 << 20, || false)
            .unwrap();
        assert_eq!(tags.series, 1, "tables={tables}");
        assert_eq!(
            tags,
            reference_store
                .metric_tags("m", 0..3 * DAY, 20, 1 << 20, || false)
                .unwrap(),
            "tables={tables}"
        );
    }
}

#[test]
fn a_half_built_metrics_day_file_is_completed_by_a_write() {
    for tables in 0..3 {
        let dir = temp_dir(&format!("half_built_completed_{tables}"));
        drop(SqliteStore::open(&dir).unwrap());
        half_built_day(&dir, 0, tables);
        let store = SqliteLogStore::start(&dir).unwrap();
        write_points(&store, vec![gauge("m", 10, &attrs("svc"))]);
        let listed = table_names(&Connection::open(metrics_file(&dir, 0)).unwrap());
        assert_eq!(
            listed,
            ["batches", "bounds", "points", "series"],
            "tables={tables}"
        );
        assert_eq!(day_layout(&dir, 0), read::Layout::Bounds, "tables={tables}");
        assert!(series_index_exists(&dir, 0), "tables={tables}");
        assert!(names_list_index_exists(&dir, 0), "tables={tables}");
        assert_eq!(read_points(&dir, DAY).len(), 1, "tables={tables}");
    }
}

fn logs_file(dir: &Path, index: u64) -> PathBuf {
    dir.join("logs")
        .join(format!("{}.{}", day_name(index), files::MAIN_EXT))
}

/// The two forms an older version left behind: no bytes, or only the database header in WAL mode.
fn leave_half_built(path: &Path, wal_header: bool) {
    if wal_header {
        let conn = Connection::open(path).unwrap();
        conn.pragma_update(None, "journal_mode", "wal").unwrap();
        drop(conn);
        assert!(fs::metadata(path).unwrap().len() > 0);
    } else {
        fs::write(path, b"").unwrap();
    }
}

#[test]
fn a_half_built_logs_day_file_contributes_nothing() {
    let reference = store_with("half_built_logs_reference", [10, 2 * DAY + 10]).0;
    let reference_store = SqliteStore::open(&reference).unwrap();
    for wal_header in [false, true] {
        let (dir, store) = store_with(&format!("half_built_logs_{wal_header}"), [10, 2 * DAY + 10]);
        leave_half_built(&logs_file(&dir, 1), wal_header);
        let all = query(0, 3 * DAY);
        let count = log_count_query(0, 3 * DAY, &[]);
        assert_eq!(
            store.scan(0..3 * DAY).unwrap().len(),
            2,
            "wal_header={wal_header}"
        );
        assert_eq!(
            times(&pages(&store, &all, 1)),
            [2 * DAY + 10, 10],
            "wal_header={wal_header}"
        );
        let counts = filters(&store, &all, UNLIMITED);
        assert_eq!(
            counts,
            filters(&reference_store, &all, UNLIMITED),
            "wal_header={wal_header}"
        );
        assert_eq!(counts.severity.total, 2, "wal_header={wal_header}");
        let counted = store.count_logs(&count, || false).unwrap();
        assert_eq!(
            counted,
            reference_store.count_logs(&count, || false).unwrap(),
            "wal_header={wal_header}"
        );
        assert!(!counted.is_empty(), "wal_header={wal_header}");
    }
}

#[test]
fn a_half_built_traces_day_file_contributes_nothing() {
    let resource = attrs("svc");
    let spans = || {
        vec![
            span(3, 2 * DAY + 10, &resource),
            span(2, 20, &resource),
            span(1, 10, &resource),
        ]
    };
    let reference = trace_store("half_built_traces_reference", spans()).0;
    let reference_store = SqliteStore::open(&reference).unwrap();
    let all = tquery(0, 3 * DAY);
    let expected = trace_pages(&reference_store, &all, 1, WIDE);
    for wal_header in [false, true] {
        let (dir, store) = trace_store(&format!("half_built_traces_{wal_header}"), spans());
        leave_half_built(&traces_file(&dir, 1), wal_header);
        let found = trace_pages(&store, &all, 1, WIDE);
        assert_eq!(found, expected, "wal_header={wal_header}");
        assert_eq!(trace_ids(&found), [3, 2, 1], "wal_header={wal_header}");
        let one = store.trace(&[1; 16], || false).unwrap().unwrap();
        assert_eq!(one.summary.span_count, 1, "wal_header={wal_header}");
        assert_eq!(
            store.scan_trace(&[1; 16]).unwrap().len(),
            1,
            "wal_header={wal_header}"
        );
    }
}

#[test]
fn a_half_built_logs_or_traces_day_file_is_completed_by_a_write() {
    for wal_header in [false, true] {
        let dir = temp_dir(&format!("half_built_logs_traces_completed_{wal_header}"));
        let mut store = SqliteStore::open(&dir).unwrap();
        leave_half_built(&logs_file(&dir, 0), wal_header);
        store.append(&[record(10, &attrs("svc"))]).unwrap();
        let listed = table_names(&Connection::open(logs_file(&dir, 0)).unwrap());
        assert_eq!(
            listed,
            ["batches", "logs", "receipts"],
            "wal_header={wal_header}"
        );
        assert_eq!(
            store.scan(0..DAY).unwrap().len(),
            1,
            "wal_header={wal_header}"
        );

        leave_half_built(&traces_file(&dir, 0), wal_header);
        store.append_traces(&[span(1, 10, &attrs("svc"))]).unwrap();
        let listed = table_names(&Connection::open(traces_file(&dir, 0)).unwrap());
        assert_eq!(listed, ["batches", "spans"], "wal_header={wal_header}");
        assert_eq!(
            store.scan_trace(&[1; 16]).unwrap().len(),
            1,
            "wal_header={wal_header}"
        );
    }
}

fn traces_file(dir: &Path, index: u64) -> PathBuf {
    dir.join("traces")
        .join(format!("{}.{}", day_name(index), files::MAIN_EXT))
}

#[test]
fn a_failed_traces_day_file_setup_leaves_no_day_file() {
    let dir = temp_dir("failed_traces_day_setup");
    let store = SqliteStore::open(&dir).unwrap();
    let path = traces_file(&dir, 0);
    let result = files::create_day(&path, &[schema::TRACES_SCHEMA, "CREATE TABLE spans(x)"]);
    assert!(result.is_err());
    assert!(!path.exists());
    assert!(path.with_extension("sqlite-new").exists());
    assert!(store.trace(&[1; 16], || false).unwrap().is_none());
}

#[test]
fn a_stored_span_creates_its_traces_day_file_through_the_shared_setup() {
    let dir = temp_dir("traces_day_setup");
    let store = SqliteLogStore::start(&dir).unwrap();
    let leftover = traces_file(&dir, 0).with_extension("sqlite-new");
    fs::write(&leftover, b"half built").unwrap();
    write_spans(&store, vec![span(1, 10, &attrs("svc"))]);

    let names = dir_names(&dir.join("traces"));
    assert_eq!(
        names,
        [
            "1970-01-01.sqlite",
            "1970-01-01.sqlite-shm",
            "1970-01-01.sqlite-wal"
        ]
    );
    let conn = Connection::open_with_flags(
        traces_file(&dir, 0),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let mode: String = conn
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .unwrap();
    assert_eq!(mode, "wal");
    let tables = table_names(&conn);
    assert_eq!(tables, ["batches", "spans"]);
    let reader = SqliteStore::open(&dir).unwrap();
    assert!(reader.trace(&[1; 16], || false).unwrap().is_some());
}

/// Every kind of value, then over a page of points of one Series at one time, in append order.
fn exported_points() -> Vec<Point> {
    let resource = attrs("svc");
    let histogram = |time, bounds: &[f64]| {
        metric(
            "h",
            time,
            &resource,
            PointValue::Histogram {
                histogram: telemetry::Histogram {
                    count: 3,
                    sum: Some(1.5),
                    min: Some(0.1),
                    max: None,
                    buckets: telemetry::Buckets::new(
                        "h",
                        if bounds.is_empty() {
                            vec![]
                        } else {
                            vec![1; bounds.len() + 1]
                        },
                        bounds.to_vec(),
                    )
                    .unwrap(),
                },
                temporality: Temporality::Delta,
            },
        )
    };
    let mut points = vec![
        histogram(30, &[0.5, 1.5]),
        histogram(20, &[1.0]),
        histogram(40, &[0.5, 1.5]),
        histogram(50, &[]),
        metric(
            "g",
            10,
            &resource,
            PointValue::Gauge(Number::Double(f64::NAN)),
        ),
        metric("g", 5, &resource, PointValue::Gauge(Number::Double(2.5))),
        sum_point("s", 10, 7, true, 1),
        summary_point(10, 4),
    ];
    points.extend((0..5000).map(|value| int_gauge("tie", 100, value)));
    points
}

/// The order a clustered day file keeps: by Series, then time, then append order.
fn clustered(mut points: Vec<Point>) -> Vec<Point> {
    points.sort_by_key(|point| {
        let resource = encode_sorted(&point.resource_attributes);
        let attributes = encode_sorted(&point.attributes);
        (
            series_id(point, &resource, &attributes),
            point.time_unix_nano,
        )
    });
    points
}

fn exported(dir: &Path) -> (u64, Vec<Point>) {
    let day = MetricDay::open(dir, 0).unwrap();
    let rows = day.identity().unwrap().rows;
    (rows, day.flat_map(Result::unwrap).collect())
}

// Compared as text, so that NaN equals itself.
fn assert_points(found: &[Point], expected: &[Point]) {
    assert_eq!(found.len(), expected.len());
    for (found, expected) in found.iter().zip(expected) {
        assert_eq!(format!("{found:?}"), format!("{expected:?}"));
    }
}

fn append_day(dir: &Path, points: &[Point]) {
    SqliteStore::open(dir)
        .unwrap()
        .append_metrics(points)
        .unwrap();
}

fn run_sql(dir: &Path, sql: &str) {
    Connection::open(metrics_file(dir, 0))
        .unwrap()
        .execute_batch(sql)
        .unwrap();
}

#[test]
fn an_exported_day_has_every_point_of_each_layout_in_stored_order() {
    for layout in [
        read::Layout::Rowid,
        read::Layout::Inline,
        read::Layout::Bounds,
    ] {
        let dir = temp_dir(&format!("export-{layout:?}"));
        match layout {
            read::Layout::Rowid => rowid_day(&dir, 0),
            read::Layout::Inline => inline_day(&dir, 0),
            read::Layout::Bounds => {}
        }
        let points = exported_points();
        append_day(&dir, &points);
        assert_eq!(day_layout(&dir, 0), layout);
        let expected = if layout == read::Layout::Rowid {
            points
        } else {
            clustered(points)
        };

        let day = MetricDay::open(&dir, 0).unwrap();
        let rows = day.identity().unwrap().rows;
        let pages: Vec<Vec<Point>> = day.map(Result::unwrap).collect();
        assert_eq!(pages[0].len(), 4096, "{layout:?}");
        assert!(pages.iter().all(|page| page.len() <= 4096), "{layout:?}");
        assert_eq!(rows, expected.len() as u64);
        assert_points(&pages.concat(), &expected);
    }
}

#[test]
fn an_older_day_file_is_exported_without_its_indexes_or_bounds_table() {
    let points = exported_points();

    let dir = temp_dir("export-oldest");
    rowid_day(&dir, 0);
    append_day(&dir, &points);
    run_sql(
        &dir,
        "DROP INDEX series_name; DROP INDEX series_names_list; DROP INDEX points_series_time;
         DROP TABLE bounds;",
    );
    assert_points(&exported(&dir).1, &points);

    let dir = temp_dir("export-extra-index");
    append_day(&dir, &points);
    run_sql(
        &dir,
        "CREATE INDEX points_series_time ON points(series, time)",
    );
    assert_points(&exported(&dir).1, &clustered(points));
}

/// Names and contents of the metrics directory.
fn snapshot(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fs::read_dir(dir.join("metrics"))
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            let name = entry.file_name().into_string().unwrap();
            (name, fs::read(entry.path()).unwrap())
        })
        .collect()
}

/// A day as a killed process leaves it: every row still in the `-wal`.
fn killed_day(dir: &Path, points: &[Point]) {
    let source = temp_dir(&format!("source-of-{}", dir.file_name().unwrap().display()));
    let mut store = SqliteStore::open(&source).unwrap();
    store.append_metrics(points).unwrap();
    fs::create_dir_all(dir.join("metrics")).unwrap();
    for name in snapshot(&source).keys() {
        let path = Path::new("metrics").join(name);
        fs::copy(source.join(&path), dir.join(&path)).unwrap();
    }
    assert!(snapshot(dir)["1970-01-01.sqlite-wal"].len() > 1);
}

#[test]
fn exporting_a_day_changes_none_of_its_files() {
    let points = vec![int_gauge("m", 1, 1), int_gauge("m", 2, 2)];
    let sidecar = |dir: &Path, ext| metrics_file(dir, 0).with_extension(ext);
    for case in [
        "no wal",
        "empty wal",
        "stale shm",
        "live wal",
        "read-only main",
    ] {
        let dir = temp_dir(&format!("export-unchanged-{}", case.replace(' ', "-")));
        if case == "live wal" {
            killed_day(&dir, &points);
        } else {
            append_day(&dir, &points);
            assert_eq!(names(&dir.join("metrics")), ["1970-01-01.sqlite"]);
        }
        match case {
            "empty wal" => fs::write(sidecar(&dir, "sqlite-wal"), []).unwrap(),
            "stale shm" => fs::write(sidecar(&dir, "sqlite-shm"), vec![7; 32768]).unwrap(),
            "read-only main" => {
                let mut permissions = fs::metadata(metrics_file(&dir, 0)).unwrap().permissions();
                permissions.set_readonly(true);
                fs::set_permissions(metrics_file(&dir, 0), permissions).unwrap();
            }
            _ => {}
        }
        let before = snapshot(&dir);

        assert_points(&exported(&dir).1, &points);
        let after = snapshot(&dir);
        assert_eq!(
            after.keys().collect::<Vec<_>>(),
            before.keys().collect::<Vec<_>>(),
            "{case}"
        );
        assert!(after == before, "{case}: a file changed");
    }
}

#[test]
fn an_export_reads_what_only_the_wal_holds() {
    let points = vec![int_gauge("m", 1, 1), int_gauge("m", 2, 2)];
    // The last case names the directory with two leading slashes.
    for (shm, slash) in [(true, ""), (false, ""), (true, "/")] {
        let dir = temp_dir(&format!("export wal ?#%25 {shm}{}", slash.len()));
        killed_day(&dir, &points);
        if !shm {
            fs::remove_file(metrics_file(&dir, 0).with_extension("sqlite-shm")).unwrap();
        }
        let mut before = snapshot(&dir);

        let named = PathBuf::from(format!("{slash}{}", dir.display()));
        let (rows, found) = exported(&named);
        assert_eq!(rows, 2, "shm: {shm}");
        assert_points(&found, &points);

        // Without a `-shm`, SQLite has to create one to read the `-wal`.
        let mut after = snapshot(&dir);
        if !shm {
            after.remove("1970-01-01.sqlite-shm");
            before.remove("1970-01-01.sqlite-shm");
        }
        assert!(after == before, "shm: {shm}: a file changed");
    }
}

#[test]
fn a_day_that_sqlite_would_change_or_misread_is_refused() {
    let points = vec![int_gauge("m", 1, 1), int_gauge("m", 2, 2)];
    for case in ["empty main", "empty main without shm", "journal"] {
        let dir = temp_dir(&format!("export-refused-{}", case.replace(' ', "-")));
        if case == "journal" {
            append_day(&dir, &points);
            let journal = metrics_file(&dir, 0).with_extension("sqlite-journal");
            fs::write(journal, b"unfinished").unwrap();
        } else {
            killed_day(&dir, &points);
            fs::write(metrics_file(&dir, 0), []).unwrap();
            if case == "empty main without shm" {
                fs::remove_file(metrics_file(&dir, 0).with_extension("sqlite-shm")).unwrap();
            }
        }
        let before = snapshot(&dir);

        let refused = MetricDay::open(&dir, 0).map(drop).is_err();
        let after = snapshot(&dir);
        assert_eq!(
            after.keys().collect::<Vec<_>>(),
            before.keys().collect::<Vec<_>>(),
            "{case}"
        );
        assert!(after == before, "{case}: a file changed");
        assert!(refused, "{case}: the day was opened");
    }
}

#[test]
fn a_page_of_large_series_stops_at_the_byte_bound() {
    let large = "x".repeat(64 << 10);
    let attributes = vec![kv("large", Some(AnyValue::String(large.clone())))];
    // The unit alone too: each large column must count on its own.
    for (case, name, unit, attributes) in [
        ("name", large.as_str(), "1", attributes),
        ("unit", "m", large.as_str(), Vec::new()),
    ] {
        let dir = temp_dir(&format!("export-large-{case}"));
        let points: Vec<Point> = (0..200)
            .map(|value| Point {
                unit: unit.into(),
                attributes: attributes.clone(),
                ..int_gauge(name, value, value.cast_signed())
            })
            .collect();
        append_day(&dir, &points);
        let row_bytes = name.len()
            + unit.len()
            + encode_attributes(&points[0].attributes).len()
            + encode_attributes(&points[0].resource_attributes).len();

        let pages: Vec<Vec<Point>> = MetricDay::open(&dir, 0)
            .unwrap()
            .map(Result::unwrap)
            .collect();
        for page in &pages {
            assert!(
                (page.len() - 1) * row_bytes < export::PAGE_BYTES,
                "{case}: a page of {} rows of {row_bytes} bytes",
                page.len()
            );
        }
        assert_points(&pages.concat(), &points);
    }
}

#[test]
fn a_point_without_its_series_makes_the_counts_differ() {
    let dir = temp_dir("export-orphan");
    append_day(&dir, &[int_gauge("kept", 1, 1), int_gauge("orphan", 2, 2)]);
    run_sql(&dir, "DELETE FROM series WHERE name = 'orphan'");

    let (rows, found) = exported(&dir);
    assert_eq!(rows, 2);
    assert_points(&found, &[int_gauge("kept", 1, 1)]);
}

#[test]
fn a_half_built_day_file_has_no_points() {
    let dir = temp_dir("export-half-built");
    drop(SqliteStore::open(&dir).unwrap());
    fs::write(metrics_file(&dir, 0), []).unwrap();

    assert_eq!(exported(&dir), (0, Vec::new()));
}

#[test]
fn a_populated_file_with_an_unusable_layout_still_counts_its_rows() {
    let dir = temp_dir("export-unusable");
    append_day(&dir, &[int_gauge("m", 1, 1), int_gauge("m", 2, 2)]);
    run_sql(&dir, "DROP TABLE series");

    assert_eq!(exported(&dir), (2, Vec::new()));
}

#[test]
fn day_files_lists_each_day_with_its_files_main_first() {
    for signal in [Signal::Logs, Signal::Metrics] {
        let dir = temp_dir(&format!("export-day-files-{}", signal.as_str()));
        assert!(crate::day_files(&dir, signal).unwrap().is_empty());
        assert!(!dir.exists());

        let files_dir = dir.join(signal.as_str());
        fs::create_dir_all(&files_dir).unwrap();
        put_bytes(&files_dir, "1970-01-02.sqlite", 5);
        put_bytes(&files_dir, "1970-01-01.sqlite-shm", 3);
        put_bytes(&files_dir, "1970-01-01.sqlite-wal", 2);
        put_bytes(&files_dir, "1970-01-01.sqlite", 1);
        put_bytes(&files_dir, "1970-01-01.sqlite.backup", 7);
        put_bytes(&files_dir, "1970-01-03.sqlite-wal", 7);

        let days: Vec<(u64, Vec<PathBuf>, u64)> = crate::day_files(&dir, signal)
            .unwrap()
            .into_iter()
            .map(|day| (day.day, day.files, day.bytes))
            .collect();
        let files = |names: &[&str]| names.iter().map(|name| files_dir.join(name)).collect();
        assert_eq!(
            days,
            [
                (
                    0,
                    files(&[
                        "1970-01-01.sqlite",
                        "1970-01-01.sqlite-wal",
                        "1970-01-01.sqlite-shm"
                    ]),
                    6
                ),
                (1, files(&["1970-01-02.sqlite"]), 5),
            ]
        );

        fs::create_dir(files_dir.join("1970-01-04.sqlite")).unwrap();
        assert!(day_file(&dir, signal, 3).is_err());
    }
}

fn exported_logs(dir: &Path) -> (u64, Vec<LogRecord>) {
    let day = LogDay::open(dir, 0).unwrap();
    let rows = day.identity().unwrap().rows;
    (rows, day.flat_map(Result::unwrap).collect())
}

#[test]
fn exported_logs_come_by_time_then_arrival() {
    let dir = temp_dir("export-logs-order");
    let resource = attrs("svc");
    let numbered = |time, flags| LogRecord {
        flags,
        ..record(time, &resource)
    };
    // Over a page at one time, then earlier times that arrive later.
    let mut records: Vec<_> = (0..5000).map(|i| numbered(100, i)).collect();
    records.extend((5000..5010).map(|i| numbered(u64::from(i % 3), i)));
    SqliteStore::open(&dir).unwrap().append(&records).unwrap();

    let day = LogDay::open(&dir, 0).unwrap();
    let rows = day.identity().unwrap().rows;
    let pages: Vec<Vec<LogRecord>> = day.map(Result::unwrap).collect();
    records.sort_by_key(|record| record.time_unix_nano);
    let found = pages.concat();
    assert_eq!(found.len(), records.len());
    assert!(found == records, "the records are in another order");
    assert_eq!(rows, 5010);
    assert_eq!(pages[0].len(), 4096);
    assert!(pages.iter().all(|page| page.len() <= 4096));
}

#[test]
fn a_logs_file_older_than_its_index_and_side_tables_is_exported() {
    let dir = temp_dir("export-logs-oldest");
    fs::create_dir_all(dir.join("logs")).unwrap();
    fs::copy(FIXTURE, dir.join("logs/1970-01-01.sqlite")).unwrap();

    let (rows, found) = exported_logs(&dir);
    let expected = fixture_records();
    assert_eq!(rows, 12);
    assert_eq!(found.len(), expected.len());
    let last = expected.len() - 1;
    assert_eq!(found[..last], expected[..last]);
    for (found, expected) in found.iter().zip(&expected) {
        assert_eq!(blobs(found), blobs(expected));
    }
}

#[test]
fn a_page_of_large_bodies_stops_at_the_byte_bound() {
    let dir = temp_dir("export-logs-large");
    let resource = attrs("svc");
    let body = "x".repeat(64 << 10);
    let records: Vec<_> = (0..200)
        .map(|time| LogRecord {
            body: Some(AnyValue::String(body.clone())),
            ..record(time, &resource)
        })
        .collect();
    SqliteStore::open(&dir).unwrap().append(&records).unwrap();

    let pages: Vec<Vec<LogRecord>> = LogDay::open(&dir, 0).unwrap().map(Result::unwrap).collect();
    for page in &pages {
        assert!(
            (page.len() - 1) * body.len() < export::PAGE_BYTES,
            "a page of {} rows",
            page.len()
        );
    }
    assert!(pages.concat() == records, "the records differ");
}

#[test]
fn the_page_query_of_logs_seeks_both_keys() {
    let dir = temp_dir("export-logs-plan");
    SqliteStore::open(&dir)
        .unwrap()
        .append(&[record(1, &attrs("svc"))])
        .unwrap();
    let conn = Connection::open(dir.join("logs/1970-01-01.sqlite")).unwrap();

    let plan = query_plan(&conn, &export::log_page_sql(), &["0", "0"]);
    assert!(
        plan.iter()
            .any(|step| step.contains("(time=? AND rowid>?)")),
        "{plan:?}"
    );
    assert!(
        !plan.iter().any(|step| step.contains("TEMP B-TREE")),
        "{plan:?}"
    );
}

#[test]
fn a_day_without_a_logs_table_has_no_rows() {
    let dir = temp_dir("export-logs-half-built");
    fs::create_dir_all(dir.join("logs")).unwrap();
    fs::write(dir.join("logs/1970-01-01.sqlite"), []).unwrap();

    assert_eq!(exported_logs(&dir), (0, Vec::new()));
}

fn exported_spans(dir: &Path) -> (u64, Vec<Vec<Span>>) {
    let day = TraceDay::open(dir, 0).unwrap();
    let rows = day.identity().unwrap().rows;
    (rows, day.map(Result::unwrap).collect())
}

#[test]
fn exported_spans_come_by_start_then_arrival() {
    for indexed in [true, false] {
        let dir = temp_dir(&format!("export-spans-order-{indexed}"));
        let resource = attrs("svc");
        let numbered = |start, flags| Span {
            flags,
            ..span(1, start, &resource)
        };
        // Over a page at one start, then earlier starts that arrive later.
        let mut spans: Vec<_> = (0..5000).map(|i| numbered(100, i)).collect();
        spans.extend((5000..5010).map(|i| numbered(u64::from(i % 3), i)));
        SqliteStore::open(&dir)
            .unwrap()
            .append_traces(&spans)
            .unwrap();
        if !indexed {
            drop_start_time_index(&dir, 0);
        }
        let files = || {
            let main = fs::read(traces_file(&dir, 0)).unwrap();
            (names(&dir.join("traces")), main)
        };
        let before = files();

        let (rows, pages) = exported_spans(&dir);
        spans.sort_by_key(|span| span.start_time_unix_nano);
        let found = pages.concat();
        assert_eq!(found.len(), spans.len(), "indexed: {indexed}");
        assert!(found == spans, "indexed: {indexed}: another order");
        assert_eq!(rows, 5010);
        assert_eq!(pages[0].len(), 4096);
        assert!(files() == before, "indexed: {indexed}: a file changed");
    }
}

#[test]
fn the_page_queries_of_spans_seek_both_keys() {
    let dir = temp_dir("export-spans-plan");
    SqliteStore::open(&dir)
        .unwrap()
        .append_traces(&[span(1, 1, &attrs("svc"))])
        .unwrap();
    let seeks = |seek: &str| {
        let mut day = TraceDay::open(&dir, 0).unwrap();
        day.next().unwrap().unwrap();
        let select = day.select.as_deref().unwrap();
        let plan = query_plan(&day.conn, select, &["0", "0"]);
        assert!(plan.iter().any(|step| step.contains(seek)), "{plan:?}");
        assert!(
            !plan
                .iter()
                .any(|step| step.contains("SCAN") || step.contains("TEMP B-TREE")),
            "{plan:?}"
        );
        day
    };
    drop(seeks("(start_time=? AND rowid>?)"));
    drop_start_time_index(&dir, 0);
    // A table of that name is not the index.
    Connection::open(traces_file(&dir, 0))
        .unwrap()
        .execute_batch("CREATE TABLE spans_start_time(x)")
        .unwrap();
    let day = TraceDay::open(&dir, 0).unwrap();
    day.identity().unwrap();
    let select = day.select.as_deref().unwrap();
    assert!(
        day.conn.prepare(select).is_err(),
        "the order is built before the first page"
    );
    let day = seeks("PRIMARY KEY ((start,span)>(?,?))");
    let temp_store: i64 = day
        .conn
        .query_row("PRAGMA temp_store", [], |row| row.get(0))
        .unwrap();
    assert_eq!(temp_store, 2, "the order is not built in memory");
}

#[test]
fn a_row_missing_from_the_index_is_counted() {
    let dir = temp_dir("export-spans-damaged-index");
    let resource = attrs("svc");
    let spans: Vec<_> = (1..4).map(|start| span(1, start, &resource)).collect();
    SqliteStore::open(&dir)
        .unwrap()
        .append_traces(&spans)
        .unwrap();
    drop_start_time_index(&dir, 0);
    // Built without one row, then declared whole.
    Connection::open(traces_file(&dir, 0))
        .unwrap()
        .execute_batch(
            "CREATE INDEX spans_start_time ON spans(start_time) WHERE start_time <> 2;
             PRAGMA writable_schema = ON;
             UPDATE sqlite_schema SET sql = 'CREATE INDEX spans_start_time ON spans(start_time)'
             WHERE name = 'spans_start_time';",
        )
        .unwrap();

    let (rows, pages) = exported_spans(&dir);
    assert_eq!(rows, 3);
    assert_eq!(pages.concat().len(), 2);
}

#[test]
fn a_day_without_a_spans_table_has_no_rows() {
    let dir = temp_dir("export-spans-half-built");
    fs::create_dir_all(dir.join("traces")).unwrap();
    fs::write(traces_file(&dir, 0), []).unwrap();

    assert_eq!(exported_spans(&dir), (0, Vec::new()));
}

fn identified<T>(day: Result<export::SqliteDay<T>, Error>) -> telemetry::DayIdentity {
    day.unwrap().identity().unwrap()
}

#[test]
fn a_day_is_identified_by_its_rows_times_and_batch_keys() {
    let stored = |content: u8| {
        let dir = temp_dir(&format!("export-identity-{content}"));
        let name = content.to_string();
        let (shared, resource) = (attrs("s3"), attrs(&name));
        let mut store = SqliteStore::open(&dir).unwrap();
        // Only the later Batch depends on the content. `s3` puts the key of the first below the
        // others in one signal and above them in another, so no single key tells the files apart.
        store.append(&[record(3, &shared)]).unwrap();
        store.append(&[record(7, &resource)]).unwrap();
        store.append_metrics(&[gauge("m", 3, &shared)]).unwrap();
        store.append_metrics(&[gauge(&name, 7, &resource)]).unwrap();
        store.append_traces(&[span(0, 3, &shared)]).unwrap();
        store.append_traces(&[span(content, 7, &resource)]).unwrap();
        [
            identified(LogDay::open(&dir, 0)),
            identified(MetricDay::open(&dir, 0)),
            identified(TraceDay::open(&dir, 0)),
        ]
    };
    for (first, second) in stored(1).into_iter().zip(stored(2)) {
        assert_eq!(
            (first.rows, first.oldest_unix_nano, first.newest_unix_nano),
            (2, 3, 7)
        );
        assert_ne!(first.batch_keys, second.batch_keys);
        let batch_keys = first.batch_keys;
        assert_eq!(
            telemetry::DayIdentity {
                batch_keys,
                ..second
            },
            first
        );
    }
}

#[test]
fn each_part_of_a_receipt_tells_log_days_apart() {
    let stored = |name: &str, body: &str, received| {
        let dir = temp_dir(&format!("export-identity-receipt-{name}"));
        let resource = attrs("svc");
        let untimed = LogRecord {
            body: Some(AnyValue::String(body.into())),
            ..record(0, &resource)
        };
        let mut store = SqliteStore::open(&dir).unwrap();
        store.append(&[record(3, &resource)]).unwrap();
        store.append_received(&[untimed], received).unwrap();
        store.append(&[record(9, &resource)]).unwrap();
        identified(LogDay::open(&dir, 0))
    };
    let first = stored("first", "one", 5);
    for other in [stored("content", "two", 5), stored("time", "one", 6)] {
        assert_ne!(first.batch_keys, other.batch_keys);
        let batch_keys = first.batch_keys;
        assert_eq!(
            telemetry::DayIdentity {
                batch_keys,
                ..other
            },
            first
        );
    }

    // Alone in its day, a record without a time also gives the day its times.
    let [first, second] = [5, 9].map(|received| {
        let dir = temp_dir(&format!("export-identity-untimed-{received}"));
        SqliteStore::open(&dir)
            .unwrap()
            .append_received(&[record(0, &attrs("svc"))], received)
            .unwrap();
        identified(LogDay::open(&dir, 0))
    });
    assert_ne!(first.batch_keys, second.batch_keys);
    assert_eq!((first.oldest_unix_nano, first.newest_unix_nano), (5, 5));
    assert_eq!((second.oldest_unix_nano, second.newest_unix_nano), (9, 9));
}

#[test]
fn a_receipt_is_not_taken_for_batch_keys() {
    let digest = |name: &str, keys: &str, receipts: &str| {
        let dir = temp_dir(&format!("export-identity-split-{name}"));
        SqliteStore::open(&dir)
            .unwrap()
            .append(&[record(3, &attrs("svc"))])
            .unwrap();
        let keys = match keys {
            "" => String::new(),
            keys => format!("INSERT INTO batches(key) VALUES {keys}"),
        };
        Connection::open(dir.join("logs/1970-01-01.sqlite"))
            .unwrap()
            .execute_batch(&format!("DELETE FROM batches; {keys}; {receipts}"))
            .unwrap();
        identified(LogDay::open(&dir, 0)).batch_keys
    };
    let insert = "INSERT INTO receipts(key, received) VALUES";
    assert_ne!(
        digest("keys", "(1), (2), (3)", ""),
        digest("receipt", "(1)", &format!("{insert} (2, 3)"))
    );
    assert_ne!(
        digest("two-receipts", "(1)", &format!("{insert} (2, 3), (4, 5)")),
        digest("one-receipt", "(1), (2), (3)", &format!("{insert} (4, 5)"))
    );
    assert_ne!(
        digest("negative-keys", "(-9), (-5), (1)", ""),
        digest("only-a-receipt", "", &format!("{insert} (-9, -5)"))
    );
}

#[test]
fn an_unchanged_day_keeps_its_identity() {
    let dir = temp_dir("export-identity-checkpoint");
    killed_day(&dir, &[int_gauge("m", 1, 1), int_gauge("m", 2, 2)]);
    let before = identified(MetricDay::open(&dir, 0));
    run_sql(&dir, "PRAGMA wal_checkpoint(TRUNCATE)");
    assert_eq!(identified(MetricDay::open(&dir, 0)), before);

    // As an older binary wrote it: opening it for writes adds what is missing.
    let dir = temp_dir("export-identity-older");
    SqliteStore::open(&dir)
        .unwrap()
        .append_traces(&[span(1, 1, &attrs("svc"))])
        .unwrap();
    drop_start_time_index(&dir, 0);
    Connection::open(traces_file(&dir, 0))
        .unwrap()
        .execute_batch("DROP TABLE batches")
        .unwrap();
    let before = identified(TraceDay::open(&dir, 0));
    SqliteStore::open(&dir)
        .unwrap()
        .ensure_open(Signal::Traces, "1970-01-01")
        .unwrap();
    assert!(start_time_index_exists(&dir, 0));
    let batches: i64 = Connection::open(traces_file(&dir, 0))
        .unwrap()
        .query_row("SELECT count(*) FROM batches", [], |row| row.get(0))
        .unwrap();
    assert_eq!(batches, 0);
    assert_eq!(identified(TraceDay::open(&dir, 0)), before);

    // A logs file from before the receipts table counts as one without receipts.
    let dir = temp_dir("export-identity-older-logs");
    SqliteStore::open(&dir)
        .unwrap()
        .append(&[record(3, &attrs("svc"))])
        .unwrap();
    Connection::open(dir.join("logs/1970-01-01.sqlite"))
        .unwrap()
        .execute_batch("DROP TABLE receipts")
        .unwrap();
    let before = identified(LogDay::open(&dir, 0));
    SqliteStore::open(&dir)
        .unwrap()
        .ensure_open(Signal::Logs, "1970-01-01")
        .unwrap();
    let receipts: i64 = Connection::open(dir.join("logs/1970-01-01.sqlite"))
        .unwrap()
        .query_row("SELECT count(*) FROM receipts", [], |row| row.get(0))
        .unwrap();
    assert_eq!(receipts, 0);
    assert_eq!(identified(LogDay::open(&dir, 0)), before);

    // The store stays open, so the receipt is still in the WAL.
    let dir = temp_dir("export-identity-receipt-checkpoint");
    let mut store = SqliteStore::open(&dir).unwrap();
    store
        .append_received(&[record(0, &attrs("svc"))], 5)
        .unwrap();
    let before = identified(LogDay::open(&dir, 0));
    Connection::open(dir.join("logs/1970-01-01.sqlite"))
        .unwrap()
        .execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
        .unwrap();
    assert_eq!(identified(LogDay::open(&dir, 0)), before);
}
