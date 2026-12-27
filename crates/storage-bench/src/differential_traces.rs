//! The `SQLite` and Parquet trace adapters on the same random batches, in every state a Parquet
//! store goes through. The datasets stay below the `SQLite` search budget.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use tinyobserve_telemetry::{
    AnyValue, Cursor, KeyValue, Span, SpanEvent, SpanLink, TracePage, TraceQuery, TraceStore,
};
use tinyobserve_telemetry_parquet::ParquetTraceStore;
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

/// Xorshift, so that a failure is found again.
struct Random(u64);

impl Random {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }

    fn pick<T: Clone>(&mut self, items: &[T]) -> T {
        let at = self.below(items.len() as u64);
        items[usize::try_from(at).unwrap()].clone()
    }

    fn one_in(&mut self, n: u64) -> bool {
        self.below(n) == 0
    }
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

fn trace_ids() -> Vec<Vec<u8>> {
    let mut ids: Vec<Vec<u8>> = (1..40).map(|n| vec![n; 16]).collect();
    ids.push(vec![]);
    ids
}

fn times() -> [u64; 4] {
    [
        MIDNIGHT - DAY / 2,
        MIDNIGHT - 4 * SECOND,
        MIDNIGHT,
        MIDNIGHT + 3600 * SECOND,
    ]
}

fn attributes(random: &mut Random) -> Vec<KeyValue> {
    let values = [
        string("a"),
        string("1"),
        AnyValue::Int(1),
        AnyValue::Bool(true),
        AnyValue::Double(1.0),
        AnyValue::Bytes(vec![1]),
        AnyValue::Array(vec![string("a")]),
        AnyValue::Empty,
    ];
    let mut attributes = Vec::new();
    for key in ["k", "n"] {
        if random.one_in(2) {
            attributes.push(kv(key, random.pick(&values)));
        }
    }
    if random.one_in(10) {
        attributes.push(KeyValue {
            key: "k".into(),
            value: None,
        });
    }
    attributes
}

fn span(random: &mut Random, resources: &[Arc<[KeyValue]>]) -> Span {
    let trace_id = random.pick(&trace_ids());
    // Equal starts are frequent.
    let start = random.pick(&times()) + random.below(6) * SECOND;
    let span_id = vec![u8::try_from(random.below(12)).unwrap(); 8];
    let parent_span_id = match random.below(4) {
        0 => vec![],
        1 => vec![0; 8],
        _ => vec![u8::try_from(random.below(12)).unwrap(); 8],
    };
    let events = random.one_in(8).then(|| SpanEvent {
        time_unix_nano: start,
        name: "event".into(),
        attributes: attributes(random),
    });
    let links = random.one_in(8).then(|| SpanLink {
        trace_id: random.pick(&trace_ids()),
        span_id: span_id.clone(),
        trace_state: "s".into(),
        attributes: attributes(random),
        flags: 1,
    });
    Span {
        trace_id,
        span_id,
        parent_span_id,
        trace_state: random.pick(&["", "a=b"]).into(),
        flags: random.pick(&[0, 1, u32::MAX]),
        name: random.pick(&["get", "put", "délai", ""]).into(),
        kind: random.pick(&[0, 2, -1]),
        start_time_unix_nano: start,
        // Also before the start.
        end_time_unix_nano: start + random.below(5) * SECOND - 2 * SECOND,
        attributes: attributes(random),
        events: events.into_iter().collect(),
        links: links.into_iter().collect(),
        status_code: random.pick(&[0, 0, 0, 0, 0, 0, 1, 2]),
        status_message: random.pick(&["", "boom"]).into(),
        resource_attributes: random.pick(resources),
        scope_name: random.pick(&["", "scope"]).into(),
        scope_version: "1".into(),
    }
}

fn batch(random: &mut Random) -> Vec<Span> {
    let resources: [Arc<[KeyValue]>; 5] = [
        vec![kv("service.name", string("api"))].into(),
        vec![kv("service.name", string("worker")), kv("k", string("a"))].into(),
        vec![
            kv("service.name", AnyValue::Int(1)),
            kv("service.name", string("api")),
        ]
        .into(),
        vec![kv("service.name", AnyValue::Int(1))].into(),
        vec![].into(),
    ];
    (0..60).map(|_| span(random, &resources)).collect()
}

fn query(random: &mut Random) -> TraceQuery {
    let mut time = || random.pick(&times()) + random.below(7) * SECOND;
    let (a, b) = (time(), time());
    let (start_unix_nano, end_unix_nano) = if random.one_in(2) {
        (MIDNIGHT - DAY, MIDNIGHT + DAY)
    } else {
        (a.min(b), a.max(b))
    };
    let mut wanted = attributes(random);
    wanted.retain(|_| random.one_in(2));
    TraceQuery {
        start_unix_nano,
        end_unix_nano,
        service: random
            .one_in(3)
            .then(|| random.pick(&["api", "worker"]).into()),
        operation: random
            .one_in(4)
            .then(|| random.pick(&["get", "délai", ""]).into()),
        min_duration_nanos: random
            .one_in(4)
            .then(|| random.pick(&[0, 1, SECOND, 2 * SECOND])),
        attributes: wanted
            .into_iter()
            .filter_map(|kv| Some((kv.key, kv.value?)))
            .collect(),
        errors_only: random.one_in(5),
    }
}

struct Stores {
    runtime: Runtime,
    sqlite: SqliteLogStore,
    parquet: Option<ParquetTraceStore>,
    _sqlite_dir: TempDir,
    parquet_dir: TempDir,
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
            parquet: Some(ParquetTraceStore::open(&parquet_dir.0).unwrap()),
            _sqlite_dir: sqlite_dir,
            parquet_dir,
        }
    }

    fn parquet(&self) -> &ParquetTraceStore {
        self.parquet.as_ref().unwrap()
    }

    fn append(&self, spans: &[Span]) {
        let sqlite = TraceStore::append(&self.sqlite, spans.to_vec());
        self.runtime.block_on(sqlite).unwrap();
        self.parquet().append(spans.to_vec()).unwrap();
    }

    fn reopen(&mut self) {
        self.parquet = None;
        self.parquet = Some(ParquetTraceStore::open(&self.parquet_dir.0).unwrap());
    }

    fn page(&self, query: &TraceQuery, limit: usize, after: Option<Cursor>) -> TracePage {
        let sqlite = self.sqlite.search_traces(query.clone(), limit, after);
        let sqlite = self.runtime.block_on(sqlite).unwrap();
        let parquet = self.parquet().search_traces(query, limit, after).unwrap();
        assert_eq!(parquet, sqlite, "{query:?} limit {limit} after {after:?}");
        parquet
    }

    /// Compares every page, calling `between` after each.
    fn pages(&self, query: &TraceQuery, limit: usize, between: &mut dyn FnMut(&Self)) -> usize {
        let mut after = None;
        let mut traces = 0;
        loop {
            let page = self.page(query, limit, after);
            traces += page.traces.len();
            after = page.next;
            if after.is_none() {
                return traces;
            }
            between(self);
        }
    }

    fn lookup(&self, trace_id: &[u8]) -> usize {
        let sqlite = self.sqlite.trace(trace_id.to_vec());
        let sqlite = self.runtime.block_on(sqlite).unwrap();
        let parquet = self.parquet().trace(trace_id).unwrap();
        assert_eq!(parquet, sqlite, "trace {trace_id:?}");
        parquet.map_or(0, |trace| trace.spans.len())
    }

    fn compare(&self, state: &str, random: &mut Random) {
        let spans: usize = trace_ids().iter().map(|id| self.lookup(id)).sum();
        assert!(spans > 50, "{state}: the lookups find too little");
        self.lookup(&[200; 16]);
        let mut found = 0;
        for _ in 0..20 {
            let query = query(random);
            for limit in [1, 4, 100] {
                found += self.pages(&query, limit, &mut |_| {});
            }
            // A cursor that no page gave.
            let cursor = Cursor {
                time_unix_nano: random.pick(&times()) + random.below(8) * SECOND,
                sequence: random.pick(&[0, 1, 20, 100, u64::MAX]),
            };
            self.page(&query, 5, Some(cursor));
        }
        assert!(found > 100, "{state}: the queries match too little");
    }
}

#[test]
fn traces_answer_alike_in_every_state() {
    for seed in 1..=2 {
        let mut random = Random(seed * 0x9e37_79b9);
        let mut stores = Stores::new(&format!("traces-{seed}"));
        let first = batch(&mut random);
        stores.append(&[]);
        stores.append(&first);
        stores.append(&first);
        stores.compare("buffer", &mut random);
        stores.parquet().flush().unwrap();
        stores.compare("segments", &mut random);
        stores.append(&batch(&mut random));
        stores.parquet().flush().unwrap();
        stores.append(&batch(&mut random));
        stores.append(&first);
        stores.compare("overlapping segments and buffer", &mut random);
        stores.parquet().compact().unwrap();
        stores.compare("compacted", &mut random);
        let late = batch(&mut random);
        stores.append(&late);
        stores.compare("compacted and late rows", &mut random);
        stores.reopen();
        stores.append(&late);
        stores.append(&first);
        stores.compare("reopened and retried", &mut random);
    }
}

#[test]
fn pages_stay_alike_across_a_flush_and_a_compaction() {
    let mut random = Random(11);
    let stores = Stores::new("traces-paging");
    for n in 0..6 {
        stores.append(&batch(&mut random));
        if n % 2 == 0 {
            stores.parquet().flush().unwrap();
        }
    }
    let all = TraceQuery {
        start_unix_nano: 0,
        end_unix_nano: u64::MAX,
        service: None,
        operation: None,
        min_duration_nanos: None,
        attributes: vec![],
        errors_only: false,
    };
    let mut page = 0;
    let found = stores.pages(&all, 3, &mut |stores| {
        page += 1;
        match page {
            2 => stores.parquet().flush().unwrap(),
            5 => stores.parquet().compact().unwrap(),
            _ => {}
        }
    });
    assert_eq!(found, trace_ids().len());
}

#[test]
fn lookups_stop_at_the_same_span_and_byte_limits() {
    let mut random = Random(5);
    let stores = Stores::new("traces-truncated");
    let resources = [vec![kv("service.name", string("api"))].into()];
    // Trace 1 passes the 10,000 spans, trace 2 the 2 MiB.
    let mut spans: Vec<Span> = (0..10_100)
        .map(|_| Span {
            trace_id: vec![1; 16],
            events: vec![],
            links: vec![],
            attributes: vec![],
            ..span(&mut random, &resources)
        })
        .collect();
    spans.extend((0..60).map(|n| Span {
        trace_id: vec![2; 16],
        status_message: "x".repeat(50_000 + n),
        ..span(&mut random, &resources)
    }));
    stores.append(&spans);
    for flushed in [false, true] {
        assert_eq!(stores.lookup(&[1; 16]), 10_000, "{flushed}");
        let kept = stores.lookup(&[2; 16]);
        assert!(kept > 1 && kept < 60, "{flushed} {kept}");
        stores.parquet().flush().unwrap();
    }
}
