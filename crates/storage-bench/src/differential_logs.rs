//! The `SQLite` and Parquet log adapters on the same batches, in every state a Parquet store
//! goes through. The datasets stay below the `SQLite` search budget.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use tinyobserve_telemetry::{
    AnyValue, Cursor, KeyValue, LogCount, LogCountQuery, LogRecord, LogStore, Page, Query, Severity,
};
use tinyobserve_telemetry_parquet::ParquetLogStore;
use tinyobserve_telemetry_sqlite::SqliteLogStore;
use tokio::runtime::Runtime;

const SECOND: u64 = 1_000_000_000;
const DAY: u64 = 86_400 * SECOND;
/// 2026-12-10T00:00:00Z.
const MIDNIGHT: u64 = 1_796_860_800 * SECOND;

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn temp_dir(name: &str) -> TempDir {
    let name = format!("tinyobserve-diff-{}-{name}", std::process::id());
    let dir = std::env::temp_dir().join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    TempDir(dir)
}

struct Stores {
    runtime: Runtime,
    sqlite: SqliteLogStore,
    parquet: Option<ParquetLogStore>,
    _sqlite_dir: TempDir,
    parquet_dir: TempDir,
}

fn string(value: &str) -> AnyValue {
    AnyValue::String(value.into())
}

fn kv(key: &str, value: AnyValue) -> KeyValue {
    KeyValue {
        key: key.into(),
        value: Some(value),
    }
}

impl Stores {
    fn new(name: &str) -> Self {
        let sqlite_dir = temp_dir(&format!("{name}-sqlite"));
        let parquet_dir = temp_dir(&format!("{name}-parquet"));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        Self {
            runtime,
            sqlite: SqliteLogStore::start(&sqlite_dir.0).unwrap(),
            parquet: Some(ParquetLogStore::open(&parquet_dir.0).unwrap()),
            _sqlite_dir: sqlite_dir,
            parquet_dir,
        }
    }

    fn parquet(&self) -> &ParquetLogStore {
        self.parquet.as_ref().unwrap()
    }

    fn append(&self, records: &[LogRecord], received: u64) {
        let sqlite = LogStore::append(&self.sqlite, records.to_vec(), received);
        self.runtime.block_on(sqlite).unwrap();
        self.parquet().append(records.to_vec(), received).unwrap();
    }

    fn reopen(&mut self) {
        self.parquet = None;
        self.parquet = Some(ParquetLogStore::open(&self.parquet_dir.0).unwrap());
    }

    fn page(&self, query: &Query, limit: usize, after: Option<Cursor>) -> Page {
        let sqlite = self.sqlite.scan(query.clone(), limit, after);
        let sqlite = self.runtime.block_on(sqlite).unwrap();
        let parquet = self.parquet().scan(query, limit, after).unwrap();
        assert_eq!(parquet, sqlite, "{query:?} limit {limit} after {after:?}");
        parquet
    }

    /// Compares every page, calling `between` after each.
    fn pages(&self, query: &Query, limit: usize, between: &mut dyn FnMut(&Self)) -> usize {
        let mut after = None;
        let mut records = 0;
        loop {
            let page = self.page(query, limit, after);
            records += page.records.len();
            after = page.next;
            if after.is_none() {
                return records;
            }
            between(self);
        }
    }

    fn compare(&self, state: &str) {
        let mut found = 0;
        for query in queries() {
            for limit in [1, 3, 100] {
                found += self.pages(&query, limit, &mut |_| {});
            }
            let filters = self.sqlite.count_filters(query.clone());
            let filters = self.runtime.block_on(filters).unwrap();
            let parquet = self.parquet().count_filters(&query).unwrap();
            assert_eq!(parquet, filters, "{state} {query:?}");
            for by in [vec![], vec!["service.name".into(), "host".into()]] {
                let count = LogCountQuery {
                    query: query.clone(),
                    by,
                };
                let sqlite = self.runtime.block_on(self.sqlite.count(count.clone()));
                let parquet = self.parquet().count(&count).unwrap();
                assert_eq!(
                    sorted(parquet),
                    sorted(sqlite.unwrap()),
                    "{state} {count:?}"
                );
            }
        }
        assert!(found > 200, "{state}: the queries match too little");
    }
}

/// The adapters see groups first in a different order, which nothing defines.
fn sorted(mut counts: Vec<LogCount>) -> Vec<LogCount> {
    counts.sort_by_key(|count| format!("{:?}", count.labels));
    counts
}

fn record(time: u64, body: Option<AnyValue>) -> LogRecord {
    LogRecord {
        time_unix_nano: time,
        observed_time_unix_nano: 3,
        severity_number: 9,
        severity_text: "info".into(),
        body,
        attributes: vec![],
        resource_attributes: vec![kv("service.name", string("api"))].into(),
        scope_name: "scope".into(),
        scope_version: "1".into(),
        trace_id: vec![1; 16],
        span_id: vec![],
        flags: 1,
    }
}

/// Records of every shape around midnight, with equal and out of order times.
fn batch(seed: u64) -> Vec<LogRecord> {
    let bodies = [
        Some(string("Request accepted")),
        Some(string("5 \u{212A}m")),
        Some(string("\u{130}STANBUL \u{394}elta")),
        Some(AnyValue::Int(7)),
        Some(AnyValue::Empty),
        Some(AnyValue::KeyValueList(vec![kv("k", string("accepted"))])),
        None,
        Some(string("")),
    ];
    let hosts: [Arc<[KeyValue]>; 3] = [
        vec![kv("service.name", string("api"))].into(),
        vec![
            kv("service.name", string("worker")),
            kv("host", string("a")),
        ]
        .into(),
        vec![kv("host", string("b"))].into(),
    ];
    (0..24)
        .map(|n| {
            let mixed = seed * 31 + n * 7;
            let offset = mixed % 9 * SECOND;
            let time = match n % 4 {
                0 => MIDNIGHT - DAY / 2 + offset,
                1 => MIDNIGHT - 4 * SECOND + offset,
                _ => MIDNIGHT + offset,
            };
            let pick = |len: usize| usize::try_from(mixed).unwrap() % len;
            let mut record = record(time, bodies[pick(bodies.len())].clone());
            record.severity_number = [0, 1, 9, 17, 21][pick(5)];
            record.resource_attributes = Arc::clone(&hosts[usize::try_from(n / 3 % 3).unwrap()]);
            if n % 5 == 0 {
                record.attributes = vec![kv("host", string("a")), kv("n", AnyValue::Int(1))];
            }
            record
        })
        .collect()
}

/// Records without a time, some equal to one another.
fn untimed(tag: &str) -> Vec<LogRecord> {
    ["boot", tag, "boot"]
        .map(|body| record(0, Some(string(body))))
        .into()
}

fn queries() -> Vec<Query> {
    let all = Query {
        start_unix_nano: MIDNIGHT - DAY,
        end_unix_nano: MIDNIGHT + DAY,
        service: None,
        min_severity_number: None,
        attributes: vec![],
        text: None,
    };
    let mut queries = vec![all.clone()];
    for text in ["ACCEPTED", "k", "i\u{307}", "\u{3b4}ELTA", "absent"] {
        queries.push(Query {
            text: Some(text.into()),
            ..all.clone()
        });
    }
    for attributes in [
        vec![("host".into(), string("a"))],
        vec![("host".into(), string("a")), ("n".into(), AnyValue::Int(1))],
    ] {
        queries.push(Query {
            attributes,
            ..all.clone()
        });
    }
    queries.push(Query {
        service: Some("worker".into()),
        min_severity_number: Some(Severity::Error.number()),
        ..all.clone()
    });
    queries.push(Query {
        end_unix_nano: MIDNIGHT,
        ..all.clone()
    });
    queries.push(Query {
        start_unix_nano: MIDNIGHT + 2 * SECOND,
        end_unix_nano: MIDNIGHT + 5 * SECOND,
        ..all
    });
    queries
}

#[test]
fn logs_answer_alike_in_every_state() {
    let mut stores = Stores::new("states");
    let received = MIDNIGHT + 10 * SECOND;
    stores.append(&[], received);
    stores.append(&batch(1), received);
    stores.append(&batch(1), received);
    stores.append(&untimed("u1"), received);
    stores.compare("buffer");
    stores.parquet().flush().unwrap();
    stores.compare("segments");
    stores.append(&batch(2), received);
    stores.parquet().flush().unwrap();
    stores.append(&batch(3), received);
    // Known Batch, records without a time within the window and after it.
    let mixed: Vec<LogRecord> = batch(1).into_iter().chain(untimed("u2")).collect();
    stores.append(&mixed, received + SECOND);
    stores.append(&mixed, received + 2 * SECOND);
    stores.append(&mixed, received + 200 * SECOND);
    // Retries across midnight.
    stores.append(&untimed("m"), MIDNIGHT - SECOND);
    stores.append(&untimed("m"), MIDNIGHT + SECOND);
    stores.append(&untimed("m"), MIDNIGHT + 100 * SECOND);
    stores.compare("overlapping segments and buffer");
    stores.parquet().compact().unwrap();
    stores.compare("compacted");
    stores.append(&batch(4), received);
    stores.append(&batch(2), received);
    stores.compare("compacted and late rows");
    stores.reopen();
    stores.compare("reopened");
    stores.append(&batch(3), received);
    stores.append(&untimed("u2"), received + 201 * SECOND);
    stores.compare("retried after reopening");
}

#[test]
fn pages_stay_alike_across_a_flush_and_a_compaction() {
    let stores = Stores::new("paging");
    for seed in 0..6 {
        stores.append(&batch(seed), MIDNIGHT);
        if seed % 2 == 0 {
            stores.parquet().flush().unwrap();
        }
    }
    let mut page = 0;
    let found = stores.pages(&queries()[0], 7, &mut |stores| {
        page += 1;
        match page {
            2 => stores.parquet().flush().unwrap(),
            5 => stores.parquet().compact().unwrap(),
            _ => {}
        }
    });
    assert_eq!(found, 6 * 24);
}

#[test]
fn pages_stop_at_the_same_kept_bytes() {
    let stores = Stores::new("kept");
    let big = "x".repeat(100 * 1024);
    let records: Vec<LogRecord> = (0..48)
        .map(|n| record(MIDNIGHT + n, Some(string(&big))))
        .collect();
    stores.append(&records, MIDNIGHT);
    for flushed in [false, true] {
        let first = stores.page(&queries()[0], 1000, None);
        assert!(
            first.records.len() < 48 && first.next.is_some(),
            "{flushed}"
        );
        assert_eq!(stores.pages(&queries()[0], 1000, &mut |_| {}), 48);
        stores.parquet().flush().unwrap();
    }
}
