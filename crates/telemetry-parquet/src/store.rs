//! The handle that puts the store behind the port: a writer, a reader and a merger thread.

use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc as commands};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tinyobserve_telemetry::{
    self as telemetry, MetricName, MetricQuery, MetricResult, MetricStore, MetricTags, Point,
    QueryError, StoredDay,
};
use tokio::sync::{mpsc, oneshot};

use crate::{Error, NANOS_PER_DAY, ParquetMetricStore, query_error, read, stored_days};

// Those of the SQLite adapter.
pub(crate) const QUEUE_DEPTH: usize = 4;
pub(crate) const READ_QUEUE_DEPTH: usize = 5;
/// Segments of a day at which they are merged.
const MERGE_AT: usize = 4;
const HOUR: u64 = 3_600 * 1_000_000_000;
/// Time of day from which the days before are compacted.
const COMPACT_FROM: u64 = HOUR;
const RETRY_AFTER: u64 = HOUR / 6;
/// How often the merger looks at the clock.
const TICK: Duration = Duration::from_mins(1);

/// Unix time in nanoseconds.
pub(crate) type Clock = fn() -> u64;

type Reply = oneshot::Sender<Result<(), Error>>;
type ReadJob = Box<dyn FnOnce(&ParquetMetricStore) + Send>;

pub(crate) enum Command {
    Flushed,
    Drop(u64, Reply),
}

fn system_clock() -> u64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    u64::try_from(now.as_nanos()).unwrap_or(u64::MAX)
}

/// The metric store for async callers. Its threads end once every clone is dropped.
#[derive(Clone)]
pub struct ParquetMetricHandle {
    pub(crate) jobs: mpsc::Sender<(Vec<Point>, Reply)>,
    pub(crate) reads: mpsc::Sender<ReadJob>,
    pub(crate) commands: commands::Sender<Command>,
    /// The merger holds the receiver until its thread ends.
    merger: mpsc::Sender<Infallible>,
    root: Arc<Path>,
}

impl ParquetMetricHandle {
    /// Opens the store under `root` and starts its threads.
    pub fn start(root: &Path) -> Result<Self, Error> {
        let store = Arc::new(ParquetMetricStore::open(root)?);
        Self::spawn(store, root.to_owned(), system_clock)
    }

    pub(crate) fn spawn(
        store: Arc<ParquetMetricStore>,
        root: PathBuf,
        clock: Clock,
    ) -> Result<Self, Error> {
        let (commands, received) = commands::channel();
        let mut merger = Merger::new(Arc::clone(&store), clock);
        let (alive, running) = mpsc::channel(1);
        thread::Builder::new()
            .name("storage-merger".into())
            .spawn(move || {
                let _running = running;
                merger.run(&received);
            })?;
        let (reads, mut read_queue) = mpsc::channel::<ReadJob>(READ_QUEUE_DEPTH);
        let reader = Arc::clone(&store);
        thread::Builder::new()
            .name("storage-reader".into())
            .spawn(move || {
                while let Some(job) = read_queue.blocking_recv() {
                    job(&reader);
                }
            })?;
        let (jobs, mut queue) = mpsc::channel::<(Vec<Point>, Reply)>(QUEUE_DEPTH);
        let flushed = commands.clone();
        thread::Builder::new()
            .name("storage-writer".into())
            .spawn(move || {
                while let Some((points, reply)) = queue.blocking_recv() {
                    let result = store.append_flushing(&points);
                    match &result {
                        // The process ends with the writer, and starts again from the disk.
                        Err(err) => eprintln!("storage writer stopped: write failed: {err}"),
                        Ok(true) => _ = flushed.send(Command::Flushed),
                        Ok(false) => {}
                    }
                    let failed = result.is_err();
                    let _ = reply.send(result.map(drop));
                    if failed {
                        break;
                    }
                }
            })?;
        Ok(Self {
            jobs,
            reads,
            commands,
            merger: alive,
            root: root.into(),
        })
    }

    /// Resolves once the writer thread is gone.
    pub async fn writer_stopped(&self) {
        self.jobs.closed().await;
    }

    /// Resolves once the reader thread is gone.
    pub async fn reader_stopped(&self) {
        self.reads.closed().await;
    }

    /// Resolves once the merger thread is gone.
    pub async fn merger_stopped(&self) {
        self.merger.closed().await;
    }

    /// Each stored day, ascending. Waits while the read queue is full: a refused listing would
    /// skip a retention pass.
    pub async fn stored_days(&self) -> Result<Vec<StoredDay>, telemetry::Error> {
        let root = Arc::clone(&self.root);
        let (reply, listed) = oneshot::channel();
        let job: ReadJob = Box::new(move |_| {
            let _ = reply.send(stored_days(&root));
        });
        self.reads
            .send(job)
            .await
            .map_err(|_| telemetry::Error::StorageUnavailable)?;
        answered(listed.await, "reader stopped")
    }

    /// Deletes a day, after the merge in progress.
    pub async fn drop_day(&self, day: u64) -> Result<(), telemetry::Error> {
        let (reply, dropped) = oneshot::channel();
        self.commands
            .send(Command::Drop(day, reply))
            .map_err(|_| telemetry::Error::StorageUnavailable)?;
        answered(dropped.await, "merger stopped")
    }

    /// Queues `run` for the reader thread and waits for its result. `run` gets a probe that
    /// turns true once the caller stops waiting; a job whose caller is already gone is skipped.
    pub(crate) async fn read<T: Send + 'static>(
        &self,
        run: impl FnOnce(&ParquetMetricStore, &dyn Fn() -> bool) -> Result<T, Error> + Send + 'static,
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
}

fn answered<T>(
    reply: Result<Result<T, Error>, oneshot::error::RecvError>,
    stopped: &'static str,
) -> Result<T, telemetry::Error> {
    match reply {
        Ok(result) => result.map_err(|err| telemetry::Error::WriteFailed(err.into())),
        Err(_) => Err(telemetry::Error::WriteFailed(stopped.into())),
    }
}

impl MetricStore for ParquetMetricHandle {
    async fn append(&self, points: Vec<Point>) -> Result<(), telemetry::Error> {
        let (reply, committed) = oneshot::channel();
        self.jobs
            .try_send((points, reply))
            .map_err(|_| telemetry::Error::StorageUnavailable)?;
        answered(committed.await, "writer stopped")
    }

    async fn aggregate(&self, query: MetricQuery) -> Result<MetricResult, QueryError> {
        self.read(move |store, cancelled| read::aggregate(store, &query, cancelled))
            .await
    }

    async fn names(
        &self,
        start_unix_nano: u64,
        end_unix_nano: u64,
        limit: usize,
    ) -> Result<Vec<MetricName>, QueryError> {
        self.read(move |store, cancelled| {
            read::names(store, start_unix_nano..end_unix_nano, limit, cancelled)
        })
        .await
    }

    async fn tags(
        &self,
        name: String,
        start_unix_nano: u64,
        end_unix_nano: u64,
    ) -> Result<MetricTags, QueryError> {
        self.read(move |store, cancelled| {
            read::tags(store, &name, start_unix_nano..end_unix_nano, cancelled)
        })
        .await
    }
}

/// Merges after flushes, compacts once a day and deletes days.
pub(crate) struct Merger {
    store: Arc<ParquetMetricStore>,
    clock: Clock,
    /// The day whose compaction of the days before it succeeded.
    compacted: Option<u64>,
    retry_at: u64,
}

impl Merger {
    pub(crate) fn new(store: Arc<ParquetMetricStore>, clock: Clock) -> Self {
        Self {
            store,
            clock,
            compacted: None,
            retry_at: 0,
        }
    }

    /// Compacts the days before today, once a day and also after a late start.
    pub(crate) fn tick(&mut self) {
        let now = (self.clock)();
        let today = now / NANOS_PER_DAY;
        if now % NANOS_PER_DAY < COMPACT_FROM
            || self.compacted == Some(today)
            || now < self.retry_at
        {
            return;
        }
        match self.store.compact_before(today) {
            Ok(()) => self.compacted = Some(today),
            Err(err) => {
                eprintln!("daily compaction failed: {err}");
                self.retry_at = now.saturating_add(RETRY_AFTER);
            }
        }
    }

    /// Ends once the store is failed, which ends the process: with the disk gate closed, no
    /// append would find it out.
    pub(crate) fn run(&mut self, received: &commands::Receiver<Command>) {
        // Nothing compacts before the first command or tick, and nothing right after a deletion:
        // on a full disk a compaction fails, and the days queued at start have to go first.
        while !self.store.failed() {
            match received.recv_timeout(TICK) {
                // A failed merge is tried again after the next flush.
                Ok(Command::Flushed) => {
                    if let Err(err) = self.store.merge_segments(MERGE_AT) {
                        eprintln!("merge failed: {err}");
                    }
                }
                Ok(Command::Drop(day, reply)) => {
                    let result = self.store.drop_day(day);
                    if let Err(err) = &result {
                        eprintln!("retention failed for metrics: {err}");
                    }
                    let _ = reply.send(result);
                    continue;
                }
                Err(commands::RecvTimeoutError::Timeout) => {}
                Err(commands::RecvTimeoutError::Disconnected) => break,
            }
            if !self.store.failed() {
                self.tick();
            }
        }
    }
}
