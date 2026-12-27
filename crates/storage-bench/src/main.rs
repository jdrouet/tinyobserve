use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::json;
use tinyobserve_telemetry::{self as telemetry, LogRecord, Point, Span};
use tinyobserve_telemetry_otlp::{
    DecodeError, decode, decode_metrics, decode_traces, into_points, into_records, into_spans,
};
use tinyobserve_telemetry_sqlite::{STATEMENT_DEADLINE, SqliteLogStore};

#[cfg(all(test, feature = "parquet"))]
mod differential;
#[cfg(all(test, feature = "parquet"))]
mod differential_logs;
#[cfg(all(test, feature = "parquet"))]
mod differential_traces;
#[cfg(feature = "parquet")]
mod replay;
#[cfg(feature = "parquet")]
mod verify;

#[cfg(feature = "parquet")]
use tinyobserve_telemetry_parquet::{ParquetLogStore, ParquetMetricStore, ParquetTraceStore};

const USAGE: &str = "usage: tinyobserve-storage-bench --store logs|metrics|traces --scenario NAME \
                     --data DIR --db DIR --commit SHA [--engine sqlite|parquet] [--runs N] \
                     [--warmup N] [--merge-every N]\n       tinyobserve-storage-bench --scenario verify --db DIR \
                     --against DIR --data DIR|--from DIR --day DATE [--metric NAME]\n       \
                     tinyobserve-storage-bench --scenario replay --from DIR --day DATE \
                     --batch-points N --db DIR --commit SHA [--engine sqlite|parquet] \
                     [--merge-every N]\n       \
                     on a replayed store, --day DATE [--metric NAME] replaces --data DIR";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Store {
    Logs,
    Metrics,
    Traces,
}

impl Store {
    fn as_str(self) -> &'static str {
        match self {
            Self::Logs => "logs",
            Self::Metrics => "metrics",
            Self::Traces => "traces",
        }
    }

    fn scenarios(self) -> &'static [&'static str] {
        match self {
            Self::Logs => &["ingest", "text-search", "severity-counts"],
            Self::Metrics => &["ingest", "p95-by-service", "rate", "names"],
            Self::Traces => &["ingest", "search", "lookup"],
        }
    }
}

/// The storage adapter under test.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Engine {
    Sqlite,
    #[cfg(feature = "parquet")]
    Parquet,
}

impl Engine {
    fn as_str(self) -> &'static str {
        match self {
            Self::Sqlite => "sqlite",
            #[cfg(feature = "parquet")]
            Self::Parquet => "parquet",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Opts {
    store: Store,
    engine: Engine,
    /// The Parquet store `verify` compares with `db`.
    #[cfg(feature = "parquet")]
    against: Option<PathBuf>,
    #[cfg(feature = "parquet")]
    replayed: replay::Args,
    scenario: String,
    /// `None` only for a replayed store.
    data: Option<PathBuf>,
    db: PathBuf,
    commit: String,
    runs: usize,
    warmup: usize,
}

#[derive(Debug)]
enum Failure {
    Usage(String),
    Io(String),
}

impl From<std::io::Error> for Failure {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error.to_string())
    }
}

fn next_value(args: &mut impl Iterator<Item = String>, flag: &str) -> Result<String, String> {
    args.next().ok_or_else(|| format!("{flag} needs a value"))
}

fn number(flag: &str, value: &str) -> Result<usize, String> {
    value
        .parse()
        .map_err(|_| format!("{flag} needs a whole number, got {value}"))
}

fn parse(mut args: impl Iterator<Item = String>) -> Result<Opts, String> {
    let (mut store, mut scenario, mut data, mut db, mut commit) = (None, None, None, None, None);
    let (mut runs, mut warmup, mut engine) = (None, 1, Engine::Sqlite);
    #[cfg(feature = "parquet")]
    let (mut against, mut replayed) = (None, replay::Args::default());
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--store" => {
                store = Some(match next_value(&mut args, &flag)?.as_str() {
                    "logs" => Store::Logs,
                    "metrics" => Store::Metrics,
                    "traces" => Store::Traces,
                    other => {
                        return Err(format!("--store is logs, metrics or traces, got {other}"));
                    }
                });
            }
            "--engine" => {
                engine = match next_value(&mut args, &flag)?.as_str() {
                    "sqlite" => Engine::Sqlite,
                    #[cfg(feature = "parquet")]
                    "parquet" => Engine::Parquet,
                    #[cfg(not(feature = "parquet"))]
                    "parquet" => return Err("this build has no parquet engine".into()),
                    other => return Err(format!("--engine is sqlite or parquet, got {other}")),
                };
            }
            #[cfg(feature = "parquet")]
            "--against" => against = Some(PathBuf::from(next_value(&mut args, &flag)?)),
            #[cfg(feature = "parquet")]
            "--from" => replayed.from = Some(PathBuf::from(next_value(&mut args, &flag)?)),
            #[cfg(feature = "parquet")]
            "--day" => {
                let value = next_value(&mut args, &flag)?;
                replayed.day = Some(
                    replay::Day::parse(&value)
                        .ok_or_else(|| format!("--day is YYYY-MM-DD, got {value}"))?,
                );
            }
            #[cfg(feature = "parquet")]
            "--metric" => replayed.metric = Some(next_value(&mut args, &flag)?),
            #[cfg(feature = "parquet")]
            "--batch-points" => {
                let given = number(&flag, &next_value(&mut args, &flag)?)?;
                if given == 0 {
                    return Err("--batch-points must be at least 1".into());
                }
                replayed.batch_points = Some(given);
            }
            #[cfg(feature = "parquet")]
            "--merge-every" => {
                let given = number(&flag, &next_value(&mut args, &flag)?)?;
                if given == 0 {
                    return Err("--merge-every must be at least 1".into());
                }
                replayed.merge_every = Some(given);
            }
            "--scenario" => scenario = Some(next_value(&mut args, &flag)?),
            "--data" => data = Some(PathBuf::from(next_value(&mut args, &flag)?)),
            "--db" => db = Some(PathBuf::from(next_value(&mut args, &flag)?)),
            "--commit" => commit = Some(next_value(&mut args, &flag)?),
            "--runs" => {
                let given = number(&flag, &next_value(&mut args, &flag)?)?;
                if given == 0 {
                    return Err("--runs must be at least 1".into());
                }
                runs = Some(given);
            }
            "--warmup" => warmup = number(&flag, &next_value(&mut args, &flag)?)?,
            other => return Err(format!("unknown argument {other}")),
        }
    }
    let scenario = scenario.ok_or("--scenario is required")?;
    let verifying = cfg!(feature = "parquet") && scenario == "verify";
    let replaying = cfg!(feature = "parquet") && scenario == "replay";
    let store = match store {
        None if verifying || replaying => Store::Metrics,
        store => store.ok_or("--store is required")?,
    };
    let compacting = scenario == "compact";
    let replaying = replaying && store == Store::Metrics;
    if !(compacting || verifying || replaying || store.scenarios().contains(&scenario.as_str())) {
        return Err(format!(
            "{} has no scenario {scenario}, it has {}",
            store.as_str(),
            store.scenarios().join(", ")
        ));
    }
    if compacting {
        if engine == Engine::Sqlite {
            return Err("compact needs --engine parquet".into());
        }
        if runs.is_some_and(|runs| runs > 1) {
            return Err("compact takes --runs 1".into());
        }
        (runs, warmup) = (Some(1), 0);
    }
    #[cfg(feature = "parquet")]
    replayed.check(&scenario, store, engine, data.is_some(), runs)?;
    #[cfg(feature = "parquet")]
    let dayed = replayed.day.is_some();
    #[cfg(not(feature = "parquet"))]
    let dayed = false;
    if replaying {
        (runs, warmup) = (Some(1), 0);
    }
    if data.is_none() && !dayed {
        return Err("--data is required".into());
    }
    #[cfg(feature = "parquet")]
    if verifying != against.is_some() {
        return Err("verify needs --against, and only verify takes it".into());
    }
    Ok(Opts {
        store,
        engine,
        #[cfg(feature = "parquet")]
        against,
        #[cfg(feature = "parquet")]
        replayed,
        scenario,
        data,
        db: db.ok_or("--db is required")?,
        commit: match commit {
            None if verifying => String::new(),
            commit => commit.ok_or("--commit is required")?,
        },
        runs: runs.unwrap_or(5),
        warmup,
    })
}

/// Median, minimum and maximum; an even count takes the lower of the two middle samples plus half their gap.
fn stats(samples: &[u64]) -> (u64, u64, u64) {
    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    let middle = sorted.len() / 2;
    let median = if sorted.len() % 2 == 1 {
        sorted[middle]
    } else {
        sorted[middle - 1] + (sorted[middle] - sorted[middle - 1]) / 2
    };
    (median, sorted[0], sorted[sorted.len() - 1])
}

fn items_per_second(items: u64, median_nanos: u64) -> f64 {
    items as f64 * 1e9 / median_nanos as f64
}

fn nanos(duration: Duration) -> Result<u64, Failure> {
    u64::try_from(duration.as_nanos())
        .map_err(|_| Failure::Io("a duration overflows u64 nanoseconds".into()))
}

fn host() -> String {
    fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|name| name.trim().to_owned())
        .ok()
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "unknown".into())
}

fn report(opts: &Opts, samples: &[u64], items: u64, append_max: Option<u64>) -> serde_json::Value {
    let (median, min, max) = stats(samples);
    let throughput = ["ingest", "replay"]
        .contains(&opts.scenario.as_str())
        .then(|| items_per_second(items, median));
    json!({
        "store": opts.store.as_str(),
        "engine": opts.engine.as_str(),
        "scenario": opts.scenario,
        "runs": opts.runs,
        "warmup": opts.warmup,
        "unit": "ns",
        "median": median,
        "min": min,
        "max": max,
        "samples": samples,
        "items": items,
        "items_per_second": throughput,
        "append_max_ns": append_max,
        "commit": opts.commit,
        "host": host(),
    })
}

/// Lexical file-name order is time order in the dataset; directory listing order is not defined.
fn lexical(mut files: Vec<PathBuf>) -> Vec<PathBuf> {
    files.sort();
    files
}

fn discover(data: &Path, store: Store) -> Result<Vec<PathBuf>, Failure> {
    let dir = data.join(store.as_str());
    let at = |e: std::io::Error| Failure::Io(format!("{}: {e}", dir.display()));
    let mut files = Vec::new();
    for entry in fs::read_dir(&dir).map_err(at)? {
        let path = entry.map_err(at)?.path();
        if path.is_file() && path.extension().is_some_and(|ext| ext == "pb") {
            files.push(path);
        }
    }
    if files.is_empty() {
        return Err(Failure::Io(format!("{}: no .pb files", dir.display())));
    }
    Ok(lexical(files))
}

// Creating each directory without `_all` makes a competing run fail instead of sharing a store.
fn claim(db: &Path, runs: usize) -> Result<Vec<PathBuf>, Failure> {
    fs::create_dir_all(db).map_err(|e| Failure::Io(format!("{}: {e}", db.display())))?;
    let mut claimed = Vec::<PathBuf>::new();
    for run in 1..=runs {
        let dir = db.join(format!("run-{run}"));
        if let Err(e) = fs::create_dir(&dir) {
            for made in &claimed {
                if let Err(error) = fs::remove_dir(made) {
                    eprintln!("could not remove {}: {error}", made.display());
                }
            }
            return Err(match e.kind() {
                ErrorKind::AlreadyExists => {
                    Failure::Usage(format!("{} already exists", dir.display()))
                }
                _ => Failure::Io(format!("{}: {e}", dir.display())),
            });
        }
        claimed.push(dir);
    }
    Ok(claimed)
}

enum Batch {
    Logs(Vec<LogRecord>),
    Metrics(Vec<Point>),
    Traces(Vec<Span>),
}

impl Batch {
    fn load(store: Store, bytes: &[u8]) -> Result<Self, DecodeError> {
        Ok(match store {
            Store::Logs => Self::Logs(into_records(decode(bytes, false)?)?),
            Store::Metrics => Self::Metrics(into_points(decode_metrics(bytes, false)?)?.0),
            Store::Traces => Self::Traces(into_spans(decode_traces(bytes, false)?)?.0),
        })
    }

    fn len(&self) -> usize {
        match self {
            Self::Logs(items) => items.len(),
            Self::Metrics(items) => items.len(),
            Self::Traces(items) => items.len(),
        }
    }

    async fn append(self, backend: &Backend, received: u64) -> Result<(), telemetry::Error> {
        match backend {
            Backend::Sqlite(store) => match self {
                Self::Logs(items) => telemetry::LogStore::append(store, items, received).await,
                Self::Metrics(items) => telemetry::MetricStore::append(store, items).await,
                Self::Traces(items) => telemetry::TraceStore::append(store, items).await,
            },
            #[cfg(feature = "parquet")]
            Backend::ParquetMetrics(store) => match self {
                Self::Metrics(items) => store.append(items).map_err(write_failed),
                _ => unreachable!("the store holds metrics"),
            },
            #[cfg(feature = "parquet")]
            Backend::ParquetLogs(store) => match self {
                Self::Logs(items) => store.append(items, received).map_err(write_failed),
                _ => unreachable!("the store holds logs"),
            },
            #[cfg(feature = "parquet")]
            Backend::ParquetTraces(store) => match self {
                Self::Traces(items) => store.append(items).map_err(write_failed),
                _ => unreachable!("the store holds traces"),
            },
        }
    }
}

#[cfg(feature = "parquet")]
fn write_failed(err: tinyobserve_telemetry_parquet::Error) -> telemetry::Error {
    telemetry::Error::WriteFailed(err.into())
}

/// An open store of one engine.
enum Backend {
    Sqlite(SqliteLogStore),
    #[cfg(feature = "parquet")]
    ParquetMetrics(ParquetMetricStore),
    #[cfg(feature = "parquet")]
    ParquetLogs(ParquetLogStore),
    #[cfg(feature = "parquet")]
    ParquetTraces(ParquetTraceStore),
}

impl Backend {
    #[cfg_attr(not(feature = "parquet"), allow(unused_variables))]
    fn open(engine: Engine, store: Store, dir: &Path, deadline: Duration) -> Result<Self, Failure> {
        let at = |e: &dyn std::fmt::Display| Failure::Io(format!("{}: {e}", dir.display()));
        Ok(match engine {
            Engine::Sqlite => {
                Self::Sqlite(SqliteLogStore::start_with(dir, deadline).map_err(|e| at(&e))?)
            }
            #[cfg(feature = "parquet")]
            Engine::Parquet => match store {
                Store::Logs => Self::ParquetLogs(ParquetLogStore::open(dir).map_err(|e| at(&e))?),
                Store::Metrics => {
                    Self::ParquetMetrics(ParquetMetricStore::open(dir).map_err(|e| at(&e))?)
                }
                Store::Traces => {
                    Self::ParquetTraces(ParquetTraceStore::open(dir).map_err(|e| at(&e))?)
                }
            },
        })
    }

    /// Merges the days of a Parquet store that have `every` segments; `None` for `SQLite`.
    #[cfg(feature = "parquet")]
    fn merger(&self) -> Option<Merger<'_>> {
        Some(match self {
            Self::Sqlite(_) => return None,
            Self::ParquetMetrics(store) => Box::new(|every| store.merge_segments(every)),
            Self::ParquetLogs(store) => Box::new(|every| store.merge_segments(every)),
            Self::ParquetTraces(store) => Box::new(|every| store.merge_segments(every)),
        })
    }
}

#[cfg(feature = "parquet")]
type Merger<'a> =
    Box<dyn Fn(usize) -> Result<usize, tinyobserve_telemetry_parquet::Error> + Send + 'a>;

/// What one invocation timed.
struct Measured {
    samples: Vec<u64>,
    items: u64,
    /// The slowest single append, for ingest.
    append_max: Option<u64>,
    /// Fields only this scenario adds to the report.
    added: Vec<(&'static str, serde_json::Value)>,
}

/// The summed time of the `append` calls of every file in order, the items and the slowest call.
async fn append_files(
    store: Store,
    files: &[PathBuf],
    backend: &Backend,
) -> Result<(Duration, u64, Duration), Failure> {
    let (mut spent, mut count, mut slowest) = (Duration::ZERO, 0, Duration::ZERO);
    for file in files {
        let at = |e: &dyn std::fmt::Display| Failure::Io(format!("{}: {e}", file.display()));
        let bytes = fs::read(file).map_err(|e| at(&e))?;
        let batch = Batch::load(store, &bytes).map_err(|e| at(&e))?;
        count += batch.len() as u64;
        let received = nanos(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default(),
        )?;
        let started = Instant::now();
        batch.append(backend, received).await.map_err(|e| at(&e))?;
        let taken = started.elapsed();
        spent += taken;
        slowest = slowest.max(taken);
    }
    Ok((spent, count, slowest))
}

/// One sample per directory.
fn ingest(
    runtime: &tokio::runtime::Runtime,
    opts: &Opts,
    files: &[PathBuf],
    dirs: &[PathBuf],
) -> Result<Measured, Failure> {
    let (mut samples, mut items) = (Vec::new(), 0);
    let mut slowest = Duration::ZERO;
    #[cfg(feature = "parquet")]
    let mut merges = replay::Merges::default();
    for (index, dir) in dirs.iter().enumerate() {
        let backend = Backend::open(opts.engine, opts.store, dir, STATEMENT_DEADLINE)?;
        let append = || runtime.block_on(append_files(opts.store, files, &backend));
        #[cfg(feature = "parquet")]
        let appended = merges.during(&backend, opts.replayed.merge_every, append)?;
        #[cfg(not(feature = "parquet"))]
        let appended = append()?;
        let (spent, count, longest) = appended;
        slowest = slowest.max(longest);
        let sample = nanos(spent)?;
        eprintln!(
            "run {}/{}: {sample} ns for {count} items",
            index + 1,
            dirs.len()
        );
        samples.push(sample);
        items = count;
    }
    Ok(Measured {
        samples,
        items,
        append_max: Some(nanos(slowest)?),
        #[cfg(feature = "parquet")]
        added: merges.fields(opts.replayed.merge_every)?,
        #[cfg(not(feature = "parquet"))]
        added: Vec::new(),
    })
}

/// One timed compaction of an existing store; opening it is not timed.
#[cfg(feature = "parquet")]
fn compact(store: Store, db: &Path) -> Result<Measured, Failure> {
    let at =
        |e: tinyobserve_telemetry_parquet::Error| Failure::Io(format!("{}: {e}", db.display()));
    let spent = match store {
        Store::Logs => {
            let store = ParquetLogStore::open(db).map_err(at)?;
            let started = Instant::now();
            store.compact().map_err(at)?;
            started.elapsed()
        }
        Store::Metrics => {
            let store = ParquetMetricStore::open(db).map_err(at)?;
            let started = Instant::now();
            store.compact().map_err(at)?;
            started.elapsed()
        }
        Store::Traces => {
            let store = ParquetTraceStore::open(db).map_err(at)?;
            let started = Instant::now();
            store.compact().map_err(at)?;
            started.elapsed()
        }
    };
    Ok(Measured {
        samples: vec![nanos(spent)?],
        items: 0,
        append_max: None,
        added: Vec::new(),
    })
}

// ADR 0046: the default start of the dataset generator; every query window is derived from it.
const DATASET_START: u64 = 1_796_860_800;
const NANOS: u64 = 1_000_000_000;
const STEP_SECONDS: u64 = 60;

/// End of the dataset in seconds: the generator spends 30 s of metrics or 60 s of logs and traces per file.
fn window_end(store: Store, files: usize) -> u64 {
    let seconds_per_file = if store == Store::Metrics { 30 } else { 60 };
    DATASET_START + seconds_per_file * files as u64
}

fn trailing(start: u64, end: u64, seconds: u64) -> u64 {
    end.saturating_sub(seconds).max(start)
}

fn metric_query(scenario: &str, start: u64, end: u64) -> telemetry::MetricQuery {
    let p95 = scenario == "p95-by-service";
    telemetry::MetricQuery {
        name: if p95 {
            "http.server.request.duration"
        } else {
            "traefik_00"
        }
        .into(),
        start_unix_nano: trailing(start, end, 6 * 3600) * NANOS,
        end_unix_nano: end * NANOS,
        step_nanos: STEP_SECONDS * NANOS,
        attributes: vec![],
        by: if p95 {
            vec!["service.name".into()]
        } else {
            vec![]
        },
        aggregation: if p95 {
            telemetry::Aggregation::P95
        } else {
            telemetry::Aggregation::Rate
        },
    }
}

fn log_query(scenario: &str, start: u64, end: u64) -> telemetry::Query {
    telemetry::Query {
        start_unix_nano: start * NANOS,
        end_unix_nano: end * NANOS,
        service: None,
        min_severity_number: None,
        attributes: vec![],
        text: (scenario == "text-search").then(|| "accepted".into()),
    }
}

fn trace_query(start: u64, end: u64) -> telemetry::TraceQuery {
    telemetry::TraceQuery {
        start_unix_nano: trailing(start, end, 15 * 60) * NANOS,
        end_unix_nano: end * NANOS,
        service: None,
        operation: None,
        min_duration_nanos: None,
        attributes: vec![],
        errors_only: false,
    }
}

#[derive(Clone)]
enum Call {
    Aggregate(telemetry::MetricQuery),
    Names(u64, u64),
    Scan(telemetry::Query),
    CountFilters(telemetry::Query),
    Search(telemetry::TraceQuery),
    Lookup(Vec<u8>),
}

impl Call {
    fn new(scenario: &str, files: &[PathBuf], store: Store) -> Result<Self, Failure> {
        let (start, end) = (DATASET_START, window_end(store, files.len()));
        Ok(match scenario {
            "p95-by-service" | "rate" => Self::Aggregate(metric_query(scenario, start, end)),
            "names" => Self::Names(start * NANOS, end * NANOS),
            "text-search" => Self::Scan(log_query(scenario, start, end)),
            "severity-counts" => Self::CountFilters(log_query(scenario, start, end)),
            "search" => Self::Search(trace_query(start, end)),
            _ => Self::Lookup(first_trace_id(&files[0])?),
        })
    }

    /// The time of the port call alone and the items it returned.
    async fn run(self, backend: &Backend) -> Result<(Duration, u64), telemetry::QueryError> {
        let count = |len: usize| len as u64;
        #[cfg_attr(
            not(feature = "parquet"),
            allow(clippy::infallible_destructuring_match)
        )]
        let sqlite = match backend {
            Backend::Sqlite(sqlite) => sqlite,
            #[cfg(feature = "parquet")]
            Backend::ParquetMetrics(parquet) => return self.run_parquet(parquet).await,
            #[cfg(feature = "parquet")]
            Backend::ParquetLogs(parquet) => return self.run_parquet_logs(parquet).await,
            #[cfg(feature = "parquet")]
            Backend::ParquetTraces(parquet) => return self.run_parquet_traces(parquet).await,
        };
        Ok(match self {
            Self::Aggregate(q) => {
                let (result, spent) = timed(telemetry::MetricStore::aggregate(sqlite, q)).await?;
                (spent, count(result.groups.len()))
            }
            Self::Names(s, e) => {
                let limit = telemetry::MAX_NAMES + 1;
                let names = telemetry::MetricStore::names(sqlite, s, e, limit);
                let (names, spent) = timed(names).await?;
                (spent, count(names.len()))
            }
            Self::Scan(q) => {
                let scan = telemetry::LogStore::scan(sqlite, q, telemetry::DEFAULT_LIMIT, None);
                let (page, spent) = timed(scan).await?;
                (spent, count(page.records.len()))
            }
            Self::CountFilters(q) => {
                let (counts, spent) = timed(telemetry::LogStore::count_filters(sqlite, q)).await?;
                (spent, counts.severity.total)
            }
            Self::Search(q) => {
                let search = telemetry::TraceStore::search_traces(
                    sqlite,
                    q,
                    telemetry::DEFAULT_TRACE_LIMIT,
                    None,
                );
                let (page, spent) = timed(search).await?;
                (spent, count(page.traces.len()))
            }
            Self::Lookup(id) => {
                let (trace, spent) = timed(telemetry::TraceStore::trace(sqlite, id)).await?;
                (spent, count(trace.map_or(0, |trace| trace.spans.len())))
            }
        })
    }

    #[cfg(feature = "parquet")]
    async fn run_parquet(
        self,
        store: &ParquetMetricStore,
    ) -> Result<(Duration, u64), telemetry::QueryError> {
        let count = |len: usize| len as u64;
        Ok(match self {
            Self::Aggregate(q) => {
                let (result, spent) = timed(async { store.aggregate(&q) }).await?;
                (spent, count(result.groups.len()))
            }
            Self::Names(s, e) => {
                let names = async { store.names(s, e, telemetry::MAX_NAMES + 1) };
                let (names, spent) = timed(names).await?;
                (spent, count(names.len()))
            }
            _ => unreachable!("the store holds metrics"),
        })
    }

    #[cfg(feature = "parquet")]
    async fn run_parquet_logs(
        self,
        store: &ParquetLogStore,
    ) -> Result<(Duration, u64), telemetry::QueryError> {
        Ok(match self {
            Self::Scan(q) => {
                let scan = async { store.scan(&q, telemetry::DEFAULT_LIMIT, None) };
                let (page, spent) = timed(scan).await?;
                (spent, page.records.len() as u64)
            }
            Self::CountFilters(q) => {
                let (counts, spent) = timed(async { store.count_filters(&q) }).await?;
                (spent, counts.severity.total)
            }
            _ => unreachable!("the store holds logs"),
        })
    }

    #[cfg(feature = "parquet")]
    async fn run_parquet_traces(
        self,
        store: &ParquetTraceStore,
    ) -> Result<(Duration, u64), telemetry::QueryError> {
        Ok(match self {
            Self::Search(q) => {
                let search =
                    async { store.search_traces(&q, telemetry::DEFAULT_TRACE_LIMIT, None) };
                let (page, spent) = timed(search).await?;
                (spent, page.traces.len() as u64)
            }
            Self::Lookup(id) => {
                let (trace, spent) = timed(async { store.trace(&id) }).await?;
                (spent, trace.map_or(0, |trace| trace.spans.len()) as u64)
            }
            _ => unreachable!("the store holds traces"),
        })
    }
}

/// Times only the port call, so counting and dropping the response stay outside the sample.
async fn timed<T>(
    call: impl Future<Output = Result<T, telemetry::QueryError>>,
) -> Result<(T, Duration), telemetry::QueryError> {
    let started = Instant::now();
    let response = call.await;
    let spent = started.elapsed();
    Ok((response?, spent))
}

fn first_trace_id(file: &Path) -> Result<Vec<u8>, Failure> {
    let at = |e: &dyn std::fmt::Display| Failure::Io(format!("{}: {e}", file.display()));
    let bytes = fs::read(file).map_err(|e| at(&e))?;
    let spans = into_spans(decode_traces(&bytes, false).map_err(|e| at(&e))?)
        .map_err(|e| at(&e))?
        .0;
    spans
        .first()
        .map(|span| span.trace_id.clone())
        .ok_or_else(|| at(&"no spans"))
}

/// Runs `warmup` untimed calls, then `runs` calls; each returns its own timed duration and item
/// count. Returns the samples and the item count of the last call.
async fn measure<F, Fut>(
    runs: usize,
    warmup: usize,
    mut call: F,
) -> Result<(Vec<u64>, u64), Failure>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<(Duration, u64), Failure>>,
{
    for _ in 0..warmup {
        call().await?;
    }
    let (mut samples, mut items) = (Vec::new(), 0);
    for _ in 0..runs {
        let (spent, count) = call().await?;
        samples.push(nanos(spent)?);
        items = count;
    }
    Ok((samples, items))
}

/// dataset-gen starts every metrics Point at its `--start`, and the query windows assume the
/// default one.
fn check_dataset_start(data: &Path) -> Result<(), Failure> {
    let file = discover(data, Store::Metrics)?.swap_remove(0);
    let at = |e: &dyn std::fmt::Display| Failure::Io(format!("{}: {e}", file.display()));
    let bytes = fs::read(&file).map_err(|e| at(&e))?;
    let Batch::Metrics(points) = Batch::load(Store::Metrics, &bytes).map_err(|e| at(&e))? else {
        unreachable!("loaded as metrics")
    };
    match points
        .iter()
        .map(|point| point.start_time_unix_nano)
        .find(|start| *start != DATASET_START * NANOS)
    {
        Some(start) => Err(at(&format!(
            "generated with --start {}, the query windows need the default --start {DATASET_START}",
            start / NANOS
        ))),
        None => Ok(()),
    }
}

/// The call a query scenario makes, from the dataset or from the day of a replayed store.
fn scenario_call(opts: &Opts) -> Result<Call, Failure> {
    #[cfg(feature = "parquet")]
    if let Some(day) = &opts.replayed.day {
        return Ok(day.call(&opts.scenario, opts.replayed.metric.as_deref()));
    }
    let Some(data) = &opts.data else {
        unreachable!("parsed with --data or --day")
    };
    let files = discover(data, opts.store)?;
    check_dataset_start(data)?;
    Call::new(&opts.scenario, &files, opts.store)
}

async fn query(opts: &Opts, deadline: Duration) -> Result<Measured, Failure> {
    let call = scenario_call(opts)?;
    let backend = Backend::open(opts.engine, opts.store, &opts.db, deadline)?;
    let (samples, items) = measure(opts.runs, opts.warmup, || {
        let call = call.clone();
        let backend = &backend;
        async move {
            call.run(backend)
                .await
                .map_err(|e| Failure::Io(format!("{} {}: {e}", opts.store.as_str(), opts.scenario)))
        }
    })
    .await?;
    if items == 0 {
        return Err(Failure::Io(format!(
            "{} returned nothing: was --db ingested from this --data or --day?",
            opts.scenario
        )));
    }
    Ok(Measured {
        samples,
        items,
        append_max: None,
        added: Vec::new(),
    })
}

fn run(
    args: impl Iterator<Item = String>,
    stdout: &mut impl Write,
    deadline: Duration,
) -> Result<(), Failure> {
    let opts = parse(args).map_err(Failure::Usage)?;
    let ingesting = opts.scenario == "ingest";
    if !(ingesting || opts.scenario == "replay" || opts.db.is_dir()) {
        return Err(Failure::Usage(format!(
            "{} is not an existing directory",
            opts.db.display()
        )));
    }
    let runtime = tokio::runtime::Builder::new_current_thread().build()?;
    #[cfg(feature = "parquet")]
    if let Some(against) = &opts.against {
        let input = verify::Input::new(opts.data.as_deref(), &opts.replayed);
        let summary = runtime.block_on(verify::verify(input, &opts.db, against))?;
        writeln!(stdout, "{summary}")?;
        return Ok(());
    }
    let measured = match opts.scenario.as_str() {
        #[cfg(feature = "parquet")]
        "compact" => compact(opts.store, &opts.db)?,
        #[cfg(feature = "parquet")]
        "replay" => replay::replay(&runtime, &opts.replayed, opts.engine, &opts.db)?,
        _ => match &opts.data {
            Some(data) if ingesting => {
                let files = discover(data, opts.store)?;
                let dirs = claim(&opts.db, opts.runs)?;
                ingest(&runtime, &opts, &files, &dirs)?
            }
            _ => runtime.block_on(query(&opts, deadline))?,
        },
    };
    let mut report = report(
        &opts,
        &measured.samples,
        measured.items,
        measured.append_max,
    );
    for (field, value) in measured.added {
        report[field] = value;
    }
    writeln!(stdout, "{report}")?;
    Ok(())
}

fn exit_status(result: Result<(), Failure>, stderr: &mut impl Write) -> u8 {
    match result {
        Ok(()) => 0,
        Err(Failure::Usage(message)) => {
            let _ = writeln!(stderr, "{message}\n{USAGE}");
            2
        }
        Err(Failure::Io(message)) => {
            let _ = writeln!(stderr, "{message}");
            1
        }
    }
}

fn main() -> ExitCode {
    let result = run(
        std::env::args().skip(1),
        &mut std::io::stdout(),
        STATEMENT_DEADLINE,
    );
    ExitCode::from(exit_status(result, &mut std::io::stderr()))
}

#[cfg(test)]
mod tests {
    use prost::Message;
    use tinyobserve_telemetry::{
        Aggregation, LogStore, MetricQuery, MetricStore, Query, TraceQuery, TraceStore,
    };
    use tinyobserve_telemetry_otlp::{
        AnyValue, ExportLogsServiceRequest, ExportMetricsServiceRequest, ExportTraceServiceRequest,
        Histogram, HistogramDataPoint, InstrumentationScope, KeyValue, Metric, NumberDataPoint,
        Resource, ResourceLogs, ResourceMetrics, ResourceSpans, ScopeLogs, ScopeMetrics,
        ScopeSpans, Sum, any_value, metric, number_data_point,
    };

    use super::*;

    const START: u64 = 1_796_860_800;
    const NANOS: u64 = 1_000_000_000;
    const CUMULATIVE: i32 = 2;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(test: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("storage-bench-{}-{test}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn args(list: &[&str]) -> std::vec::IntoIter<String> {
        list.iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .into_iter()
    }

    fn string(value: &str) -> Option<AnyValue> {
        Some(AnyValue {
            value: Some(any_value::Value::StringValue(value.into())),
        })
    }

    fn resource() -> Option<Resource> {
        Some(Resource {
            attributes: vec![KeyValue {
                key: "service.name".into(),
                value: string("svc-a"),
            }],
        })
    }

    fn at(offset: u64) -> u64 {
        (START + offset) * NANOS
    }

    fn log_file(records: &[(u64, &str, i32)]) -> Vec<u8> {
        let log_records = records
            .iter()
            .map(
                |(offset, body, severity)| tinyobserve_telemetry_otlp::LogRecord {
                    time_unix_nano: at(*offset),
                    observed_time_unix_nano: at(*offset),
                    severity_number: *severity,
                    body: string(body),
                    ..Default::default()
                },
            )
            .collect();
        ExportLogsServiceRequest {
            resource_logs: vec![ResourceLogs {
                resource: resource(),
                scope_logs: vec![ScopeLogs {
                    scope: Some(InstrumentationScope::default()),
                    log_records,
                }],
            }],
        }
        .encode_to_vec()
    }

    fn histogram(k: u64, offset: u64, start: u64) -> HistogramDataPoint {
        HistogramDataPoint {
            start_time_unix_nano: at(start),
            time_unix_nano: at(offset),
            count: 2 * k + 4,
            sum: Some((2 * k + 4) as f64 * 0.5),
            bucket_counts: vec![k + 1, k + 2, 1],
            explicit_bounds: vec![0.1, 1.0],
            ..Default::default()
        }
    }

    fn metrics_resource(service: &str, metrics: Vec<Metric>) -> ResourceMetrics {
        ResourceMetrics {
            resource: Some(Resource {
                attributes: vec![KeyValue {
                    key: "service.name".into(),
                    value: string(service),
                }],
            }),
            scope_metrics: vec![ScopeMetrics {
                scope: Some(InstrumentationScope::default()),
                metrics,
            }],
        }
    }

    // File 0 holds the Points at +5, +15 and +25 seconds, file 1 those at +35, +45 and +55.
    fn metrics_file(file: u64, start: u64) -> Vec<u8> {
        let ks = (file * 3)..(file * 3 + 3);
        let offset = |k: u64| 5 + 10 * k;
        let duration = |service: &str| {
            metrics_resource(
                service,
                vec![Metric {
                    name: "http.server.request.duration".into(),
                    unit: "s".into(),
                    data: Some(metric::Data::Histogram(Histogram {
                        data_points: ks.clone().map(|k| histogram(k, offset(k), start)).collect(),
                        aggregation_temporality: CUMULATIVE,
                    })),
                }],
            )
        };
        let mut traefik = metrics_resource(
            "svc-a",
            vec![Metric {
                name: "traefik_00".into(),
                unit: "1".into(),
                data: Some(metric::Data::Sum(Sum {
                    data_points: ks
                        .clone()
                        .map(|k| NumberDataPoint {
                            start_time_unix_nano: at(start),
                            time_unix_nano: at(offset(k)),
                            value: Some(number_data_point::Value::AsDouble((k + 1) as f64 * 10.0)),
                            ..Default::default()
                        })
                        .collect(),
                    aggregation_temporality: CUMULATIVE,
                    is_monotonic: true,
                })),
            }],
        );
        let mut svc_a = duration("svc-a");
        svc_a.scope_metrics[0]
            .metrics
            .append(&mut traefik.scope_metrics[0].metrics);
        ExportMetricsServiceRequest {
            resource_metrics: vec![svc_a, duration("svc-b")],
        }
        .encode_to_vec()
    }

    fn span(trace: u8, id: u8, parent: Option<u8>, start: u64) -> tinyobserve_telemetry_otlp::Span {
        tinyobserve_telemetry_otlp::Span {
            trace_id: vec![trace; 16],
            span_id: vec![id; 8],
            parent_span_id: parent.map(|p| vec![p; 8]).unwrap_or_default(),
            name: format!("op-{id}"),
            start_time_unix_nano: at(start),
            end_time_unix_nano: at(start) + NANOS / 2,
            ..Default::default()
        }
    }

    fn traces_file(spans: Vec<tinyobserve_telemetry_otlp::Span>) -> Vec<u8> {
        ExportTraceServiceRequest {
            resource_spans: vec![ResourceSpans {
                resource: resource(),
                scope_spans: vec![ScopeSpans {
                    scope: Some(InstrumentationScope::default()),
                    spans,
                }],
            }],
        }
        .encode_to_vec()
    }

    /// Writes 000001.pb before 000000.pb, so creation order is not file-name order.
    fn dataset(root: &Path) -> PathBuf {
        let data = root.join("data");
        let sets = [
            (
                "logs",
                [
                    log_file(&[
                        (10, "connection accepted for user", 9),
                        (20, "session opened", 13),
                        (30, "port closed", 0),
                    ]),
                    log_file(&[(70, "ban scheduled", 17), (80, "reload done", 9)]),
                ],
            ),
            ("metrics", [metrics_file(0, 0), metrics_file(1, 0)]),
            (
                "traces",
                [
                    traces_file(vec![span(0x11, 1, None, 1), span(0x11, 2, Some(1), 2)]),
                    traces_file(vec![span(0x22, 3, None, 70)]),
                ],
            ),
        ];
        for (store, [first, second]) in sets {
            fs::create_dir_all(data.join(store)).unwrap();
            fs::write(data.join(store).join("000001.pb"), second).unwrap();
            fs::write(data.join(store).join("000000.pb"), first).unwrap();
        }
        data
    }

    fn ingest_args(store: &str, data: &Path, db: &Path, runs: &str) -> Vec<String> {
        [
            "--store",
            store,
            "--scenario",
            "ingest",
            "--data",
            data.to_str().unwrap(),
            "--db",
            db.to_str().unwrap(),
            "--commit",
            "abc123",
            "--runs",
            runs,
        ]
        .iter()
        .map(ToString::to_string)
        .collect()
    }

    fn execute(list: Vec<String>) -> Result<serde_json::Value, Failure> {
        let mut stdout = Vec::new();
        run(list.into_iter(), &mut stdout, STATEMENT_DEADLINE)?;
        let text = String::from_utf8(stdout).unwrap();
        assert_eq!(text.lines().count(), 1, "one JSON line: {text}");
        Ok(serde_json::from_str(&text).unwrap())
    }

    fn block_on<T>(future: impl Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(future)
    }

    async fn read_back(store: &str, dir: &Path) {
        let sqlite = SqliteLogStore::start(dir).unwrap();
        let (low, high) = (at(0), at(120));
        match store {
            "logs" => {
                let query = Query {
                    start_unix_nano: low,
                    end_unix_nano: high,
                    service: None,
                    min_severity_number: None,
                    attributes: vec![],
                    text: None,
                };
                let page = LogStore::scan(&sqlite, query, 100, None).await.unwrap();
                assert_eq!(page.records.len(), 5, "{}", dir.display());
            }
            "metrics" => {
                let names = MetricStore::names(&sqlite, low, at(60), 1001)
                    .await
                    .unwrap();
                let seen: Vec<(&str, u64)> =
                    names.iter().map(|n| (n.name.as_str(), n.series)).collect();
                assert_eq!(
                    seen,
                    [("http.server.request.duration", 2), ("traefik_00", 1)],
                    "{}",
                    dir.display()
                );
                let query = MetricQuery {
                    name: "traefik_00".into(),
                    start_unix_nano: low,
                    end_unix_nano: at(60),
                    step_nanos: 30 * NANOS,
                    attributes: vec![],
                    by: vec![],
                    aggregation: Aggregation::Max,
                };
                let result = MetricStore::aggregate(&sqlite, query).await.unwrap();
                assert_eq!(result.groups.len(), 1);
                assert!(result.groups[0].values.iter().all(Option::is_some));
                assert_eq!(result.groups[0].values.len(), 2);
            }
            _ => {
                let query = TraceQuery {
                    start_unix_nano: low,
                    end_unix_nano: high,
                    service: None,
                    operation: None,
                    min_duration_nanos: None,
                    attributes: vec![],
                    errors_only: false,
                };
                let page = TraceStore::search_traces(&sqlite, query, 20, None)
                    .await
                    .unwrap();
                assert_eq!(page.traces.len(), 2, "{}", dir.display());
                assert_eq!(page.traces.iter().map(|t| t.span_count).sum::<u64>(), 3);
            }
        }
    }

    #[test]
    fn stats_of_odd_and_even_samples() {
        assert_eq!(stats(&[5, 1, 3]), (3, 1, 5));
        assert_eq!(stats(&[4, 1, 3, 2]), (2, 1, 4));
        assert_eq!(stats(&[7]), (7, 7, 7));
    }

    #[test]
    fn items_per_second_divides_by_the_median() {
        assert!((items_per_second(1000, 500_000_000) - 2000.0).abs() < 1e-9);
    }

    #[test]
    fn lexical_orders_files_whatever_order_they_were_listed_in() {
        let listed = ["d/000002.pb", "d/000000.pb", "d/000010.pb", "d/000001.pb"]
            .map(PathBuf::from)
            .to_vec();
        let sorted = ["d/000000.pb", "d/000001.pb", "d/000002.pb", "d/000010.pb"]
            .map(PathBuf::from)
            .to_vec();
        assert_eq!(lexical(listed), sorted);
    }

    #[test]
    fn parse_accepts_every_option() {
        let all = parse(args(&[
            "--store",
            "metrics",
            "--scenario",
            "rate",
            "--data",
            "d",
            "--db",
            "b",
            "--commit",
            "abc",
            "--runs",
            "3",
            "--warmup",
            "0",
        ]));
        let expected = Opts {
            store: Store::Metrics,
            engine: Engine::Sqlite,
            #[cfg(feature = "parquet")]
            against: None,
            #[cfg(feature = "parquet")]
            replayed: replay::Args::default(),
            scenario: "rate".into(),
            data: Some(PathBuf::from("d")),
            db: PathBuf::from("b"),
            commit: "abc".into(),
            runs: 3,
            warmup: 0,
        };
        assert_eq!(all, Ok(expected));
        let defaults = parse(args(&[
            "--store",
            "logs",
            "--scenario",
            "ingest",
            "--data",
            "d",
            "--db",
            "b",
            "--commit",
            "abc",
        ]))
        .unwrap();
        assert_eq!((defaults.runs, defaults.warmup), (5, 1));
        for store in [Store::Logs, Store::Metrics, Store::Traces] {
            for scenario in store.scenarios() {
                let list = [
                    "--store",
                    store.as_str(),
                    "--scenario",
                    scenario,
                    "--data",
                    "d",
                    "--db",
                    "b",
                    "--commit",
                    "abc",
                ];
                assert!(parse(args(&list)).is_ok(), "{store:?} {scenario}");
            }
        }
    }

    #[test]
    fn parse_rejects_bad_arguments() {
        let full = [
            "--store",
            "logs",
            "--scenario",
            "ingest",
            "--data",
            "d",
            "--db",
            "b",
            "--commit",
            "c",
        ];
        let without = |flag: &str| {
            let at = full.iter().position(|a| *a == flag).unwrap();
            let mut list = full.to_vec();
            list.drain(at..=at + 1);
            list
        };
        let with = |extra: &[&'static str]| [&full[..], extra].concat();
        let cases: [(Vec<&str>, &str); 10] = [
            (without("--commit"), "--commit is required"),
            (without("--data"), "--data is required"),
            (without("--db"), "--db is required"),
            (
                [&without("--store")[..], &["--store", "spans"]].concat(),
                "--store is logs, metrics or traces",
            ),
            (
                [&without("--scenario")[..], &["--scenario", "rate"]].concat(),
                "logs has no scenario rate",
            ),
            (with(&["--runs", "0"]), "--runs must be at least 1"),
            (with(&["--runs", "x"]), "--runs needs a whole number"),
            (with(&["--warmup", "-1"]), "--warmup needs a whole number"),
            (with(&["--nope"]), "unknown argument --nope"),
            (with(&["--runs"]), "--runs needs a value"),
        ];
        for (list, message) in cases {
            let error = parse(args(&list)).unwrap_err();
            assert!(error.starts_with(message), "{list:?}: {error}");
        }
    }

    #[test]
    fn ingest_reports_items_per_store() {
        let dir = TempDir::new("items");
        let data = dataset(&dir.0);
        for (store, items) in [("logs", 5), ("metrics", 18), ("traces", 3)] {
            let db = dir.0.join(format!("db-{store}"));
            let report = execute(ingest_args(store, &data, &db, "2")).unwrap();
            assert_eq!(report["items"], items, "{store}");
            assert_eq!(report["store"], store);
            assert_eq!(report["scenario"], "ingest");
            assert_eq!(
                (report["runs"].clone(), report["warmup"].clone()),
                (2.into(), 1.into())
            );
            assert_eq!(report["unit"], "ns");
            assert_eq!(report["commit"], "abc123");
            assert!(!report["host"].as_str().unwrap().is_empty());
            let samples = report["samples"].as_array().unwrap();
            assert_eq!(samples.len(), 2);
            let (median, min, max) = (
                report["median"].as_u64().unwrap(),
                report["min"].as_u64().unwrap(),
                report["max"].as_u64().unwrap(),
            );
            assert!(min <= median && median <= max, "{min} {median} {max}");
            assert!(report["items_per_second"].as_f64().unwrap() > 0.0);
            for run in ["run-1", "run-2"] {
                block_on(read_back(store, &db.join(run)));
            }
        }
    }

    #[test]
    fn ingest_refuses_an_existing_run_dir() {
        let dir = TempDir::new("existing");
        let data = dataset(&dir.0);
        let db = dir.0.join("db");
        fs::create_dir_all(db.join("run-1")).unwrap();
        fs::write(db.join("run-1/keep"), b"x").unwrap();
        let result = execute(ingest_args("logs", &data, &db, "2"));
        assert!(matches!(result, Err(Failure::Usage(m)) if m.contains("run-1 already exists")));
        assert_eq!(fs::read(db.join("run-1/keep")).unwrap(), b"x");
        assert!(!db.join("run-2").exists());
    }

    #[test]
    fn ingest_rolls_back_its_claims() {
        let dir = TempDir::new("rollback");
        let data = dataset(&dir.0);
        let db = dir.0.join("db");
        fs::create_dir_all(db.join("run-2")).unwrap();
        let result = execute(ingest_args("logs", &data, &db, "2"));
        assert!(matches!(result, Err(Failure::Usage(m)) if m.contains("run-2 already exists")));
        assert!(!db.join("run-1").exists());
        assert!(db.join("run-2").is_dir());
    }

    #[test]
    fn ingest_without_input_files_claims_nothing() {
        let dir = TempDir::new("no-input");
        fs::create_dir_all(dir.0.join("data/logs")).unwrap();
        let db = dir.0.join("db");
        let result = execute(ingest_args("logs", &dir.0.join("data"), &db, "1"));
        assert!(matches!(result, Err(Failure::Io(m)) if m.contains("no .pb files")));
        assert!(!db.exists());
    }

    fn query_args(
        store: &str,
        scenario: &str,
        data: &Path,
        db: &Path,
        extra: &[&str],
    ) -> Vec<String> {
        [
            "--store",
            store,
            "--scenario",
            scenario,
            "--data",
            data.to_str().unwrap(),
            "--db",
            db.to_str().unwrap(),
            "--commit",
            "abc123",
        ]
        .iter()
        .chain(extra)
        .map(ToString::to_string)
        .collect()
    }

    fn ingested(dir: &TempDir) -> PathBuf {
        let data = dataset(&dir.0);
        for store in ["logs", "metrics", "traces"] {
            let db = dir.0.join(format!("db-{store}"));
            execute(ingest_args(store, &data, &db, "1")).unwrap();
        }
        data
    }

    #[test]
    fn window_end_uses_seconds_per_file() {
        assert_eq!(window_end(Store::Metrics, 2880), START + 86400);
        assert_eq!(window_end(Store::Logs, 1440), START + 86400);
        assert_eq!(window_end(Store::Traces, 15), START + 900);
        assert_eq!(window_end(Store::Metrics, 30), START + 900);
    }

    #[test]
    fn windows_at_exact_boundaries() {
        let day = START + 86400;
        for scenario in ["p95-by-service", "rate"] {
            let q = metric_query(scenario, START, day);
            assert_eq!(
                (q.start_unix_nano, q.end_unix_nano),
                (at(64800), at(86400)),
                "{scenario}"
            );
        }
        let q = trace_query(START, day);
        assert_eq!((q.start_unix_nano, q.end_unix_nano), (at(85500), at(86400)));
        let q = log_query("text-search", START, day);
        assert_eq!((q.start_unix_nano, q.end_unix_nano), (at(0), at(86400)));
        let small = START + 900;
        let q = metric_query("rate", START, small);
        assert_eq!((q.start_unix_nano, q.end_unix_nano), (at(0), at(900)));
        let q = trace_query(START, small);
        assert_eq!((q.start_unix_nano, q.end_unix_nano), (at(0), at(900)));
        let q = log_query("severity-counts", START, small);
        assert_eq!((q.start_unix_nano, q.end_unix_nano), (at(0), at(900)));
    }

    #[test]
    fn metric_query_fields() {
        let end = START + 60;
        let p95 = metric_query("p95-by-service", START, end);
        assert_eq!(p95.name, "http.server.request.duration");
        assert_eq!(p95.by, ["service.name"]);
        assert_eq!(p95.aggregation, Aggregation::P95);
        assert_eq!(p95.step_nanos, 60 * NANOS);
        assert!(p95.attributes.is_empty());
        assert_eq!((p95.start_unix_nano, p95.end_unix_nano), (at(0), at(60)));
        let rate = metric_query("rate", START, end);
        assert_eq!(rate.name, "traefik_00");
        assert!(rate.by.is_empty());
        assert_eq!(rate.aggregation, Aggregation::Rate);
        assert_eq!(rate.step_nanos, 60 * NANOS);
    }

    #[test]
    fn log_query_fields() {
        let end = START + 120;
        let text = log_query("text-search", START, end);
        assert_eq!(text.text.as_deref(), Some("accepted"));
        let counts = log_query("severity-counts", START, end);
        assert_eq!(counts.text, None);
        for q in [&text, &counts] {
            assert_eq!((q.start_unix_nano, q.end_unix_nano), (at(0), at(120)));
            assert_eq!(q.service, None);
            assert_eq!(q.min_severity_number, None);
            assert!(q.attributes.is_empty());
        }
    }

    #[test]
    fn each_query_scenario_returns_items() {
        let dir = TempDir::new("queries");
        let data = ingested(&dir);
        let cases = [
            ("metrics", "p95-by-service", 2),
            ("metrics", "rate", 1),
            ("metrics", "names", 2),
            ("logs", "text-search", 1),
            ("logs", "severity-counts", 5),
            ("traces", "search", 2),
            ("traces", "lookup", 2),
        ];
        for (store, scenario, items) in cases {
            let db = dir.0.join(format!("db-{store}/run-1"));
            let list = query_args(
                store,
                scenario,
                &data,
                &db,
                &["--runs", "2", "--warmup", "1"],
            );
            let report = execute(list).unwrap();
            assert_eq!(report["items"], items, "{store} {scenario}");
            assert_eq!(report["samples"].as_array().unwrap().len(), 2);
            assert_eq!(report["scenario"], scenario);
            assert!(report["items_per_second"].is_null());
        }
        let sqlite = SqliteLogStore::start(&dir.0.join("db-logs/run-1")).unwrap();
        let counts = block_on(LogStore::count_filters(
            &sqlite,
            log_query("severity-counts", START, START + 120),
        ))
        .unwrap();
        assert_eq!(counts.severity.at_least, [4, 4, 4, 2, 1, 0]);
    }

    #[test]
    fn measure_makes_warmup_then_timed_calls() {
        let cases: [(usize, usize, u64, Vec<u64>); 2] =
            [(1, 0, 1, vec![100]), (2, 1, 3, vec![200, 300])];
        for (runs, warmup, calls, samples) in cases {
            let counter = std::cell::Cell::new(0);
            let (taken, items) = block_on(measure(runs, warmup, || {
                counter.set(counter.get() + 1);
                let spent = Duration::from_nanos(counter.get() * 100);
                std::future::ready(Ok((spent, counter.get())))
            }))
            .unwrap();
            assert_eq!(counter.get(), calls, "{runs} {warmup}");
            assert_eq!(taken, samples, "{runs} {warmup}");
            assert_eq!(items, calls);
        }
    }

    #[test]
    fn ingest_ignores_a_directory_named_like_an_input_file() {
        let dir = TempDir::new("pb-dir");
        fs::create_dir_all(dir.0.join("data/logs/000000.pb")).unwrap();
        let db = dir.0.join("db");
        let result = execute(ingest_args("logs", &dir.0.join("data"), &db, "1"));
        assert!(matches!(&result, Err(Failure::Io(m)) if m.contains("no .pb files")));
        assert_eq!(exit_status(result.map(|_| ()), &mut Vec::new()), 1);
        assert!(!db.exists());
    }

    #[cfg(unix)]
    #[test]
    fn ingest_follows_a_symlinked_input_file() {
        let dir = TempDir::new("symlink");
        let logs = dir.0.join("data/logs");
        fs::create_dir_all(&logs).unwrap();
        fs::write(
            logs.join("000000.pb"),
            log_file(&[(10, "first", 9), (20, "second", 9)]),
        )
        .unwrap();
        let outside = dir.0.join("outside.pb");
        fs::write(
            &outside,
            log_file(&[(70, "a", 9), (80, "b", 9), (90, "c", 9)]),
        )
        .unwrap();
        std::os::unix::fs::symlink(&outside, logs.join("000001.pb")).unwrap();
        let db = dir.0.join("db");
        let report = execute(ingest_args("logs", &dir.0.join("data"), &db, "1")).unwrap();
        assert_eq!(report["items"], 5);
    }

    #[test]
    fn a_cold_invocation_takes_one_sample() {
        let dir = TempDir::new("cold");
        let data = ingested(&dir);
        let db = dir.0.join("db-metrics/run-1");
        let list = query_args(
            "metrics",
            "names",
            &data,
            &db,
            &["--runs", "1", "--warmup", "0"],
        );
        let report = execute(list).unwrap();
        assert_eq!(report["samples"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn query_with_nothing_found_fails() {
        let dir = TempDir::new("nothing");
        let data = ingested(&dir);
        let db = dir.0.join("db-logs/run-1");
        let mut stdout = Vec::new();
        let result = run(
            query_args("metrics", "rate", &data, &db, &["--runs", "1"]).into_iter(),
            &mut stdout,
            STATEMENT_DEADLINE,
        );
        assert!(stdout.is_empty());
        assert!(matches!(&result, Err(Failure::Io(m)) if m.contains("returned nothing")));
        assert_eq!(exit_status(result, &mut Vec::new()), 1);
    }

    #[test]
    fn a_dataset_with_another_start_is_refused() {
        let dir = TempDir::new("other-start");
        let data = dir.0.join("data");
        fs::create_dir_all(data.join("metrics")).unwrap();
        fs::create_dir_all(data.join("logs")).unwrap();
        fs::write(data.join("metrics/000000.pb"), metrics_file(0, 1)).unwrap();
        let logs = log_file(&[(11, "connection accepted", 9)]);
        fs::write(data.join("logs/000000.pb"), logs).unwrap();
        let db = dir.0.join("db");
        execute(ingest_args("logs", &data, &db, "1")).unwrap();
        let mut stdout = Vec::new();
        let result = run(
            query_args(
                "logs",
                "text-search",
                &data,
                &db.join("run-1"),
                &["--runs", "1"],
            )
            .into_iter(),
            &mut stdout,
            STATEMENT_DEADLINE,
        );
        assert!(stdout.is_empty());
        assert!(
            matches!(&result, Err(Failure::Io(m)) if m.contains("--start 1796860801") && m.contains("1796860800"))
        );
        assert_eq!(exit_status(result, &mut Vec::new()), 1);
    }

    #[test]
    fn a_query_past_the_deadline_prints_no_json_and_exits_1() {
        let dir = TempDir::new("deadline");
        let data = dir.0.join("data");
        fs::create_dir_all(data.join("metrics")).unwrap();
        fs::create_dir_all(data.join("logs")).unwrap();
        fs::write(data.join("metrics/000000.pb"), metrics_file(0, 0)).unwrap();
        let bodies: Vec<String> = (0..5000).map(|n| format!("record {n}")).collect();
        let records: Vec<(u64, &str, i32)> = bodies.iter().map(|b| (10, b.as_str(), 9)).collect();
        fs::write(data.join("logs/000000.pb"), log_file(&records)).unwrap();
        let db = dir.0.join("db");
        execute(ingest_args("logs", &data, &db, "1")).unwrap();
        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        // A zero deadline interrupts any statement past SQLite's first progress check.
        let result = run(
            query_args(
                "logs",
                "severity-counts",
                &data,
                &db.join("run-1"),
                &["--runs", "1", "--warmup", "0"],
            )
            .into_iter(),
            &mut stdout,
            Duration::ZERO,
        );
        let status = exit_status(result, &mut stderr);
        assert_eq!(status, 1);
        assert!(stdout.is_empty());
        assert_eq!(
            String::from_utf8(stderr).unwrap(),
            "logs severity-counts: storage read timed out\n"
        );
    }

    #[test]
    fn query_needs_an_existing_db() {
        let dir = TempDir::new("no-db");
        let data = dataset(&dir.0);
        let db = dir.0.join("missing");
        let result = execute(query_args("logs", "text-search", &data, &db, &[]));
        assert!(matches!(&result, Err(Failure::Usage(_))));
        assert_eq!(exit_status(result.map(|_| ()), &mut Vec::new()), 2);
        assert!(!db.exists());
    }

    fn usage_error(extra: &[&str]) -> String {
        let base = ["--data", "d", "--db", "b", "--commit", "c"];
        parse(args(&[&base[..], extra].concat())).unwrap_err()
    }

    #[cfg(not(feature = "parquet"))]
    #[test]
    fn a_build_without_the_feature_refuses_the_parquet_engine() {
        let engine = [
            "--store",
            "metrics",
            "--scenario",
            "rate",
            "--engine",
            "parquet",
        ];
        assert_eq!(usage_error(&engine), "this build has no parquet engine");
        let verify = ["--store", "metrics", "--scenario", "verify"];
        assert!(usage_error(&verify).starts_with("metrics has no scenario verify"));
    }

    #[cfg(feature = "parquet")]
    #[test]
    fn parse_rejects_engine_misuse() {
        let cases: [(&[&str], &str); 4] = [
            (
                &["--store", "metrics", "--scenario", "compact"],
                "compact needs --engine parquet",
            ),
            (
                &[
                    "--store",
                    "metrics",
                    "--scenario",
                    "compact",
                    "--engine",
                    "parquet",
                    "--runs",
                    "2",
                ],
                "compact takes --runs 1",
            ),
            (
                &["--store", "metrics", "--scenario", "rate", "--against", "p"],
                "verify needs --against",
            ),
            (
                &[
                    "--store",
                    "metrics",
                    "--scenario",
                    "rate",
                    "--engine",
                    "duck",
                ],
                "--engine is sqlite or parquet",
            ),
        ];
        for (extra, message) in cases {
            let error = usage_error(extra);
            assert!(error.starts_with(message), "{extra:?}: {error}");
        }
    }

    #[cfg(feature = "parquet")]
    #[test]
    fn parquet_log_scenarios_answer_as_sqlite() {
        let dir = TempDir::new("parquet-logs");
        let data = dataset(&dir.0);
        let parquet = ["--engine", "parquet"];
        for (db, extra) in [("sqlite", &[][..]), ("parquet", &parquet)] {
            let mut list = ingest_args("logs", &data, &dir.0.join(db), "1");
            list.extend(extra.iter().map(ToString::to_string));
            assert_eq!(execute(list).unwrap()["engine"], db);
        }
        let mut list = ingest_args("logs", &data, &dir.0.join("merged"), "1");
        list.extend(["--engine", "parquet", "--merge-every", "4"].map(String::from));
        assert_eq!(execute(list).unwrap()["merge_every"], 4);
        let (sqlite, store) = (dir.0.join("sqlite/run-1"), dir.0.join("parquet/run-1"));
        let items = |scenario: &str, db: &Path, extra: &[&str]| {
            let report = execute(query_args("logs", scenario, &data, db, extra)).unwrap();
            report["items"].clone()
        };
        let compare = || {
            for scenario in ["text-search", "severity-counts"] {
                let found = items(scenario, &store, &parquet);
                assert_eq!(found, items(scenario, &sqlite, &[]), "{scenario}");
            }
        };
        compare();
        execute(query_args("logs", "compact", &data, &store, &parquet)).unwrap();
        assert!(store.join("logs/2026-12-10.parquet").is_file());
        compare();
    }

    #[cfg(feature = "parquet")]
    #[test]
    fn parquet_trace_scenarios_answer_as_sqlite() {
        let dir = TempDir::new("parquet-traces");
        let data = dataset(&dir.0);
        let parquet = ["--engine", "parquet"];
        for (db, extra) in [("sqlite", &[][..]), ("parquet", &parquet)] {
            let mut list = ingest_args("traces", &data, &dir.0.join(db), "1");
            list.extend(extra.iter().map(ToString::to_string));
            assert_eq!(execute(list).unwrap()["engine"], db);
        }
        let mut list = ingest_args("traces", &data, &dir.0.join("merged"), "1");
        list.extend(["--engine", "parquet", "--merge-every", "4"].map(String::from));
        assert_eq!(execute(list).unwrap()["merge_every"], 4);
        let (sqlite, store) = (dir.0.join("sqlite/run-1"), dir.0.join("parquet/run-1"));
        let items = |scenario: &str, db: &Path, extra: &[&str]| {
            let report = execute(query_args("traces", scenario, &data, db, extra)).unwrap();
            report["items"].clone()
        };
        let compare = || {
            for (scenario, count) in [("search", 2), ("lookup", 2)] {
                let found = items(scenario, &store, &parquet);
                assert_eq!(found, count, "{scenario}");
                assert_eq!(found, items(scenario, &sqlite, &[]), "{scenario}");
            }
        };
        compare();
        execute(query_args("traces", "compact", &data, &store, &parquet)).unwrap();
        assert!(store.join("traces/2026-12-10.parquet").is_file());
        compare();
    }

    #[cfg(feature = "parquet")]
    #[test]
    fn parquet_scenarios_report_and_verify() {
        let dir = TempDir::new("parquet");
        let data = dataset(&dir.0);
        let parquet = ["--engine", "parquet"];
        for (db, extra) in [("sqlite", &[][..]), ("parquet", &parquet)] {
            let mut list = ingest_args("metrics", &data, &dir.0.join(db), "1");
            list.extend(extra.iter().map(ToString::to_string));
            let report = execute(list).unwrap();
            assert_eq!(report["engine"], db);
            assert!(report["append_max_ns"].as_u64().unwrap() <= report["max"].as_u64().unwrap());
            assert!(report.get("merges").is_none());
        }
        let mut list = ingest_args("metrics", &data, &dir.0.join("merged"), "1");
        list.extend(["--engine", "parquet", "--merge-every", "4"].map(String::from));
        let report = execute(list).unwrap();
        assert_eq!(report["merge_every"], 4);
        assert_eq!(report["merges"], 0, "too few Points for a segment");
        let (sqlite, store) = (dir.0.join("sqlite/run-1"), dir.0.join("parquet/run-1"));
        let verify = || {
            let list = [
                "--scenario",
                "verify",
                "--db",
                sqlite.to_str().unwrap(),
                "--against",
                store.to_str().unwrap(),
                "--data",
                data.to_str().unwrap(),
            ];
            execute(list.map(String::from).to_vec())
        };
        assert_eq!(verify().unwrap()["points"], 18);
        for (scenario, items) in [("p95-by-service", 2), ("rate", 1), ("names", 2)] {
            let list = query_args("metrics", scenario, &data, &store, &parquet);
            let report = execute(list).unwrap();
            assert_eq!(report["items"], items, "{scenario}");
            assert!(report["append_max_ns"].is_null());
        }
        let list = query_args("metrics", "compact", &data, &store, &parquet);
        let report = execute(list).unwrap();
        assert_eq!(
            (report["runs"].as_u64(), report["warmup"].as_u64()),
            (Some(1), Some(0))
        );
        assert_eq!(report["samples"].as_array().unwrap().len(), 1);
        assert!(report["items_per_second"].is_null());
        assert!(store.join("metrics/2026-12-10.parquet").is_file());
        assert_eq!(verify().unwrap()["points"], 18);

        // One Point more on one side only.
        let extra = Point {
            name: "traefik_00".into(),
            unit: "1".into(),
            resource_attributes: vec![].into(),
            attributes: vec![],
            start_time_unix_nano: 0,
            time_unix_nano: at(1),
            flags: 0,
            value: telemetry::PointValue::Gauge(telemetry::Number::Int(1)),
        };
        ParquetMetricStore::open(&store)
            .unwrap()
            .append(vec![extra])
            .unwrap();
        let error = verify().unwrap_err();
        assert!(
            matches!(&error, Failure::Io(m) if m.starts_with("verify: ")),
            "{error:?}"
        );
        assert_eq!(exit_status(Err(error), &mut Vec::new()), 1);

        // The stores now hold more than the files given as their source.
        fs::remove_file(data.join("metrics/000001.pb")).unwrap();
        fs::remove_dir_all(&store).unwrap();
        fs::create_dir_all(&store).unwrap();
        let Err(Failure::Io(message)) = verify() else {
            panic!("an empty store")
        };
        assert!(message.starts_with("verify: the Point count"), "{message}");
        let merged = dir.0.join("merged/run-1");
        let list = [
            "--scenario",
            "verify",
            "--db",
            sqlite.to_str().unwrap(),
            "--against",
            merged.to_str().unwrap(),
            "--data",
            data.to_str().unwrap(),
        ];
        let Err(Failure::Io(message)) = execute(list.map(String::from).to_vec()) else {
            panic!("more Points than the dataset")
        };
        assert_eq!(
            message,
            "verify: both stores scan 18 Points, the dataset holds 9"
        );
        let mut list = list.map(String::from).to_vec();
        list[5] = dir.0.join("absent").display().to_string();
        assert!(matches!(execute(list), Err(Failure::Usage(m)) if m.contains("directory")));
    }

    #[test]
    fn exit_status_maps_failures() {
        let mut stderr = Vec::new();
        assert_eq!(exit_status(Ok(()), &mut stderr), 0);
        assert_eq!(
            exit_status(Err(Failure::Usage("bad".into())), &mut stderr),
            2
        );
        assert_eq!(exit_status(Err(Failure::Io("disk".into())), &mut stderr), 1);
        let printed = String::from_utf8(stderr).unwrap();
        assert!(printed.contains("bad\nusage: tinyobserve-storage-bench"));
        assert!(printed.contains("disk\n"));
    }
}
