use std::collections::HashMap;
#[cfg(test)]
use std::fs;
#[cfg(test)]
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

#[cfg(test)]
use prost::Message;
use rusqlite::Connection;
use serde::Deserialize;
use tokio::sync::{mpsc, oneshot};

#[cfg(test)]
use crate::codec::{any_to_wire, encode_attributes, encode_sorted, series_id};
use crate::days::day_name;
#[cfg(test)]
use crate::days::{Window, day, day_index};
#[cfg(test)]
use crate::files::{SIDECAR_EXTS, statvfs_usage, usage_from_counters};
#[cfg(test)]
use crate::read::{Deadline, open_read_only};
use tinyobserve_telemetry::{
    self as telemetry, Cursor, FilterCounts, LogCount, LogCountQuery, LogRecord, MetricQuery,
    MetricResult, Page, Point, Query, QueryError, Signal, Span, Trace, TracePage, TraceQuery,
};
#[cfg(test)]
use tinyobserve_telemetry::{
    AnyValue, KeyValue, MetricLimits, Number, PointValue, SpanEvent, SpanLink, Temporality,
    TraceRoot, TraceSummary,
};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub data_dir: PathBuf,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Decode(#[from] prost::DecodeError),
    #[error(transparent)]
    OutOfRange(#[from] std::num::TryFromIntError),
    #[error(transparent)]
    Query(#[from] QueryError),
}

const NANOS_PER_DAY: u64 = 86_400_000_000_000;
const MAX_CACHED_FILES: usize = 4;
// Must stay at least the ingest in-flight limit, or accepted requests could be refused here.
const QUEUE_DEPTH: usize = 4;
// One executing job plus QUEUE_DEPTH queued jobs can all fail from one
// transient fault, so the limit sits above that.
const MAX_WRITE_FAILURES: usize = 6;
// Bounds how long an abandoned search can hold the reader thread, so it must stay
// at or below the API search timeout minimum of 1s.
const SEARCH_BUSY_TIMEOUT: Duration = Duration::from_secs(1);
/// Interrupts a read statement so a large scan, sort or aggregate cannot hold the reader
/// thread. Keep it aligned with the default API search timeout.
pub const STATEMENT_DEADLINE: Duration = Duration::from_secs(10);
/// Spans one trace lookup returns.
const MAX_TRACE_SPANS: usize = 10_000;
// API in-flight limit plus one alerting read, or accepted searches could be refused here.
const READ_QUEUE_DEPTH: usize = 5;
/// Points one metric query may read, baselines included.
pub const MAX_METRIC_ROWS: usize = 2_000_000;
/// Day files before the first day of a query that are searched for a baseline point.
const BASELINE_DAYS: u64 = 1;

/// Limits per `search` call, counted in stored bytes. They bound reading, not the response:
/// the API caps each encoded search and trace response itself.
#[derive(Debug, Clone, Copy)]
pub struct Budget {
    pub rows: usize,
    pub examined_bytes: usize,
    pub kept_bytes: usize,
}

pub const DEFAULT_BUDGET: Budget = Budget {
    rows: 50_000,
    examined_bytes: 32 << 20,
    kept_bytes: 2 << 20,
};

mod codec;
mod days;
mod files;
mod read;
mod schema;
// Stored blobs use the OTLP wire layout, so the tags here must never change.
mod wire;
mod write;

#[cfg(any(test, all(feature = "fault-injection", debug_assertions)))]
pub const PANIC_WRITER: &str = "tinyobserve-fault-panic-writer";
#[cfg(any(test, all(feature = "fault-injection", debug_assertions)))]
pub const FAIL_WRITE: &str = "tinyobserve-fault-fail-write";
#[cfg(all(feature = "fault-injection", debug_assertions))]
pub const FAKE_DISK_USAGE: &str = "tinyobserve-fault-disk-usage";

type Reply = oneshot::Sender<Result<(), Error>>;

fn reply_write(result: Result<(), Error>, failures: &mut usize, reply: Reply) -> bool {
    let keep_going = match &result {
        Ok(()) => {
            *failures = 0;
            true
        }
        Err(err) => {
            *failures += 1;
            if *failures < MAX_WRITE_FAILURES {
                eprintln!("write failed: {err}");
                true
            } else {
                eprintln!(
                    "storage writer stopped: {failures} consecutive write failures, last: {err}"
                );
                false
            }
        }
    };
    let _ = reply.send(result);
    keep_going
}

enum Job {
    Append(Vec<LogRecord>, u64, Reply),
    AppendMetrics(Vec<Point>, Reply),
    AppendTraces(Vec<Span>, Reply),
    Drop(Signal, u64, u64, Reply),
    DropOldest(u64, oneshot::Sender<Result<bool, Error>>),
}

type ReadJob = Box<dyn FnOnce(&SqliteStore) + Send>;

fn query_error(err: Error) -> QueryError {
    match err {
        Error::Query(err) => err,
        Error::Sqlite(rusqlite::Error::SqliteFailure(failure, _))
            if failure.code == rusqlite::ErrorCode::OperationInterrupted =>
        {
            QueryError::TimedOut
        }
        err => QueryError::ReadFailed(err.into()),
    }
}

#[derive(Clone)]
pub struct SqliteLogStore {
    jobs: mpsc::Sender<Job>,
    reads: mpsc::Sender<ReadJob>,
    data_dir: Arc<Path>,
}

impl SqliteLogStore {
    pub fn start(data_dir: &Path) -> Result<Self, Error> {
        Self::start_with(data_dir, STATEMENT_DEADLINE)
    }

    /// `start` with another read statement deadline; the tinyobserve binary always uses `start`.
    pub fn start_with(data_dir: &Path, statement_deadline: Duration) -> Result<Self, Error> {
        let mut store = SqliteStore::open(data_dir)?;
        store.statement_deadline = statement_deadline;
        let reader = store.reader();
        let (reads, mut read_queue) = mpsc::channel::<ReadJob>(READ_QUEUE_DEPTH);
        thread::Builder::new()
            .name("storage-reader".into())
            .spawn(move || {
                while let Some(job) = read_queue.blocking_recv() {
                    job(&reader);
                }
            })?;
        let (jobs, mut queue) = mpsc::channel::<Job>(QUEUE_DEPTH);
        thread::Builder::new().name("storage-writer".into()).spawn(move || {
            let mut failures = 0;
            let mut cap_refused = false;
            let mut indexed = false;
            while let Some(job) = queue.blocking_recv() {
                match job {
                    Job::Append(records, received, reply) => {
                        if !reply_write(
                            store.append_received(&records, received),
                            &mut failures,
                            reply,
                        ) {
                            break;
                        }
                    }
                    Job::AppendMetrics(points, reply) => {
                        if !reply_write(store.append_metrics(&points), &mut failures, reply) {
                            break;
                        }
                    }
                    Job::AppendTraces(spans, reply) => {
                        if !reply_write(store.append_traces(&spans), &mut failures, reply) {
                            break;
                        }
                    }
                    Job::Drop(signal, cutoff, now, reply) => {
                        let result = match store.drop_before(signal, cutoff, now) {
                            Ok(Dropped::Refused) => {
                                eprintln!(
                                    "retention refused for {}: every day file is expired, check the clock",
                                    signal.as_str()
                                );
                                Ok(())
                            }
                            Ok(Dropped::Days(_)) => Ok(()),
                            Err(err) => {
                                eprintln!("retention failed for {}: {err}", signal.as_str());
                                Err(err)
                            }
                        };
                        // Startup retention queues a Drop per signal; indexing here, before
                        // its reply, puts the index bytes in the disk cap's first reading.
                        if signal == Signal::Metrics && !indexed {
                            indexed = true;
                            store.index_old_series();
                        }
                        let _ = reply.send(result);
                    }
                    Job::DropOldest(now, reply) => {
                        let result = match store.drop_oldest(now) {
                            Ok(DroppedOldest::Day(day)) => {
                                cap_refused = false;
                                eprintln!("disk cap deleted {}", day_name(day));
                                Ok(true)
                            }
                            Ok(DroppedOldest::Nothing) => Ok(false),
                            Ok(DroppedOldest::Refused(day)) => {
                                if !cap_refused {
                                    eprintln!(
                                        "disk cap refused for {}: it is the newest stored day and more than 1 day behind today, check the clock",
                                        day_name(day)
                                    );
                                }
                                cap_refused = true;
                                Ok(false)
                            }
                            Err(err) => {
                                eprintln!("disk cap failed: {err}");
                                Err(err)
                            }
                        };
                        let _ = reply.send(result);
                    }
                }
            }
        })?;
        Ok(Self {
            jobs,
            reads,
            data_dir: Arc::from(data_dir),
        })
    }

    /// Resolves once the writer thread is gone.
    pub async fn writer_stopped(&self) {
        self.jobs.closed().await;
    }

    /// Queues `run` for the reader thread and waits for its result. `run` gets a probe that
    /// turns true once the caller stops waiting; a job whose caller is already gone is skipped.
    async fn read<T: Send + 'static>(
        &self,
        run: impl FnOnce(&SqliteStore, &dyn Fn() -> bool) -> Result<T, Error> + Send + 'static,
    ) -> Result<T, QueryError> {
        let (reply, answer) = oneshot::channel();
        let job: ReadJob = Box::new(move |reader| {
            if reply.is_closed() {
                return;
            }
            let result = run(reader, &|| reply.is_closed());
            let _ = reply.send(result);
        });
        self.reads
            .try_send(job)
            .map_err(|_| QueryError::StorageUnavailable)?;
        answer
            .await
            .map_err(|_| QueryError::ReadFailed("reader stopped".into()))?
            .map_err(query_error)
    }

    /// Resolves once the reader thread is gone.
    pub async fn reader_stopped(&self) {
        self.reads.closed().await;
    }
}

impl telemetry::LogStore for SqliteLogStore {
    async fn append(
        &self,
        records: Vec<LogRecord>,
        received_unix_nano: u64,
    ) -> Result<(), telemetry::Error> {
        let (reply, committed) = oneshot::channel();
        self.jobs
            .try_send(Job::Append(records, received_unix_nano, reply))
            .map_err(|_| telemetry::Error::StorageUnavailable)?;
        match committed.await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(err)) => Err(telemetry::Error::WriteFailed(err.into())),
            Err(_) => Err(telemetry::Error::WriteFailed("writer stopped".into())),
        }
    }

    async fn scan(
        &self,
        query: Query,
        limit: usize,
        after: Option<Cursor>,
    ) -> Result<Page, QueryError> {
        self.read(move |reader, cancelled| {
            reader.search(&query, limit, after, DEFAULT_BUDGET, cancelled)
        })
        .await
    }

    async fn count(&self, query: LogCountQuery) -> Result<Vec<LogCount>, QueryError> {
        self.read(move |reader, cancelled| reader.count_logs(&query, cancelled))
            .await
    }

    async fn count_filters(&self, query: Query) -> Result<FilterCounts, QueryError> {
        self.read(move |reader, cancelled| reader.count_filters(&query, DEFAULT_BUDGET, cancelled))
            .await
    }
}

impl telemetry::MetricStore for SqliteLogStore {
    async fn append(&self, points: Vec<Point>) -> Result<(), telemetry::Error> {
        let (reply, committed) = oneshot::channel();
        self.jobs
            .try_send(Job::AppendMetrics(points, reply))
            .map_err(|_| telemetry::Error::StorageUnavailable)?;
        match committed.await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(err)) => Err(telemetry::Error::WriteFailed(err.into())),
            Err(_) => Err(telemetry::Error::WriteFailed("writer stopped".into())),
        }
    }

    async fn aggregate(&self, query: MetricQuery) -> Result<MetricResult, QueryError> {
        self.read(move |reader, cancelled| {
            reader.aggregate_metrics(
                &query,
                telemetry::DEFAULT_METRIC_LIMITS,
                MAX_METRIC_ROWS,
                cancelled,
            )
        })
        .await
    }

    async fn names(
        &self,
        start_unix_nano: u64,
        end_unix_nano: u64,
        limit: usize,
    ) -> Result<Vec<telemetry::MetricName>, QueryError> {
        self.read(move |reader, cancelled| {
            reader.metric_names(start_unix_nano..end_unix_nano, limit, cancelled)
        })
        .await
    }

    async fn tags(
        &self,
        name: String,
        start_unix_nano: u64,
        end_unix_nano: u64,
    ) -> Result<telemetry::MetricTags, QueryError> {
        self.read(move |reader, cancelled| {
            reader.metric_tags(
                &name,
                start_unix_nano..end_unix_nano,
                telemetry::MAX_TAG_VALUES,
                telemetry::DEFAULT_METRIC_LIMITS.bytes,
                cancelled,
            )
        })
        .await
    }
}

impl telemetry::TraceStore for SqliteLogStore {
    async fn append(&self, spans: Vec<Span>) -> Result<(), telemetry::Error> {
        let (reply, committed) = oneshot::channel();
        self.jobs
            .try_send(Job::AppendTraces(spans, reply))
            .map_err(|_| telemetry::Error::StorageUnavailable)?;
        match committed.await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(err)) => Err(telemetry::Error::WriteFailed(err.into())),
            Err(_) => Err(telemetry::Error::WriteFailed("writer stopped".into())),
        }
    }

    async fn search_traces(
        &self,
        query: TraceQuery,
        limit: usize,
        after: Option<Cursor>,
    ) -> Result<TracePage, QueryError> {
        self.read(move |reader, cancelled| {
            reader.search_traces(&query, limit, after, DEFAULT_BUDGET, cancelled)
        })
        .await
    }

    async fn trace(&self, trace_id: Vec<u8>) -> Result<Option<Trace>, QueryError> {
        self.read(move |reader, cancelled| reader.trace(&trace_id, cancelled))
            .await
    }
}

/// Outcome of `SqliteStore::drop_before`. `Refused` means every partition had expired,
/// so nothing was deleted.
#[derive(Debug, PartialEq, Eq)]
pub enum Dropped {
    Days(usize),
    Refused,
}

/// Outcome of `SqliteStore::drop_oldest`. `Refused` holds the newest stored day, which was
/// the oldest day before today and more than 1 day behind it, so nothing was deleted.
#[derive(Debug, PartialEq, Eq)]
pub enum DroppedOldest {
    Day(u64),
    Nothing,
    Refused(u64),
}

pub struct SqliteStore {
    root: PathBuf,
    // Held while files are opened, read or deleted, so a reader never sees a half-dropped day.
    files: Arc<Mutex<()>>,
    statement_deadline: Duration,
    // ponytail: bounded by clearing the whole cache past MAX_CACHED_FILES, use an LRU if reopen cost shows up
    connections: HashMap<(Signal, String), Connection>,
}

#[cfg(test)]
mod tests;
