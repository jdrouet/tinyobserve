//! The one store of the binary: disk usage in `SQLite`, each signal in the engine of its
//! `storage` key.

use std::fs::{File, TryLockError};
use std::path::Path;
#[cfg(feature = "parquet")]
use std::sync::Arc;

use tinyobserve_telemetry::{
    self as telemetry, Cursor, DiskSpace, DiskUsage, Error, FilterCounts, LogCount, LogCountQuery,
    LogRecord, LogStore, MetricName, MetricQuery, MetricResult, MetricStore, MetricTags, Page,
    PartitionStore, Point, Query, QueryError, Signal, Span, StoredDay, StoredSize, Trace,
    TracePage, TraceQuery, TraceStore,
};
#[cfg(feature = "parquet")]
use tinyobserve_telemetry_parquet::{
    self as parquet, ParquetLogHandle, ParquetMetricHandle, ParquetTraceHandle,
};
use tinyobserve_telemetry_sqlite::SqliteLogStore;

use crate::config;

#[derive(Clone)]
pub struct Store {
    sqlite: SqliteLogStore,
    #[cfg(feature = "parquet")]
    parquet: Parquet,
}

/// The Parquet days are listed, measured and deleted whichever engine is selected.
#[cfg(feature = "parquet")]
#[derive(Clone)]
struct Parquet {
    root: Arc<Path>,
    /// Set when Parquet is the engine of the logs.
    logs: Option<ParquetLogHandle>,
    /// Set when Parquet is the engine of the metrics.
    metrics: Option<ParquetMetricHandle>,
    /// Set when Parquet is the engine of the traces.
    traces: Option<ParquetTraceHandle>,
}

/// The word for one item of a signal.
#[cfg(feature = "parquet")]
pub fn noun(signal: Signal) -> &'static str {
    match signal {
        Signal::Logs => "log",
        Signal::Metrics => "metric",
        Signal::Traces => "trace",
    }
}

pub fn unusable(data_dir: &Path, err: &dyn std::fmt::Display) -> anyhow::Error {
    anyhow::anyhow!("cannot use storage.data_dir {}: {err}", data_dir.display())
}

/// Takes the lock of the one process that may use `data_dir`. The file is never closed, so the
/// kernel releases it only when the process ends, after the last write of its storage threads.
pub fn lock(data_dir: &Path) -> anyhow::Result<()> {
    let file = File::options()
        .append(true)
        .create(true)
        .open(data_dir.join("lock"))
        .map_err(|err| unusable(data_dir, &err))?;
    match file.try_lock() {
        Ok(()) => {
            std::mem::forget(file);
            Ok(())
        }
        Err(TryLockError::WouldBlock) => Err(anyhow::anyhow!(
            "another tinyobserve process is using storage.data_dir {}",
            data_dir.display()
        )),
        Err(TryLockError::Error(err)) => Err(unusable(data_dir, &err)),
    }
}

impl Store {
    pub fn start(storage: &config::Storage) -> anyhow::Result<Self> {
        let data_dir: &Path = &storage.data_dir;
        let at = |err: &dyn std::fmt::Display| unusable(data_dir, err);
        let sqlite = SqliteLogStore::start(data_dir).map_err(|err| at(&err))?;
        #[cfg(feature = "parquet")]
        let parquet = Parquet {
            root: data_dir.into(),
            logs: (storage.logs == "parquet")
                .then(|| ParquetLogHandle::start(data_dir))
                .transpose()
                .map_err(|err| at(&err))?,
            metrics: (storage.metrics == "parquet")
                .then(|| ParquetMetricHandle::start(data_dir))
                .transpose()
                .map_err(|err| at(&err))?,
            traces: (storage.traces == "parquet")
                .then(|| ParquetTraceHandle::start(data_dir))
                .transpose()
                .map_err(|err| at(&err))?,
        };
        Ok(Self {
            sqlite,
            #[cfg(feature = "parquet")]
            parquet,
        })
    }

    #[cfg(feature = "parquet")]
    fn parquet_logs(&self) -> Option<&ParquetLogHandle> {
        self.parquet.logs.as_ref()
    }

    #[cfg(feature = "parquet")]
    fn parquet_metrics(&self) -> Option<&ParquetMetricHandle> {
        self.parquet.metrics.as_ref()
    }

    #[cfg(feature = "parquet")]
    fn parquet_traces(&self) -> Option<&ParquetTraceHandle> {
        self.parquet.traces.as_ref()
    }

    pub async fn index_old_series(&self) {
        self.sqlite.index_old_series().await;
    }

    /// Says how many days the engine that is not selected holds, if any.
    #[cfg(feature = "parquet")]
    pub async fn report_unselected_days(&self) {
        for signal in Signal::ALL {
            let noun = noun(signal);
            let (engine, days) = match self.converted_days(signal).await {
                // The converted days are queried from Parquet, so they are not hidden.
                Some(Ok(converted)) => {
                    let days = self.sqlite.stored_days(signal).await.map(|mut days| {
                        days.retain(|day| !converted.contains(&day.day));
                        days
                    });
                    ("sqlite", days)
                }
                Some(Err(err)) => {
                    eprintln!("listing the parquet {noun} days failed: {err}");
                    continue;
                }
                None => ("parquet", self.parquet_days(signal).await),
            };
            match days.map(|days| days.iter().filter(|day| day.has_main).count()) {
                Ok(0) => {}
                Ok(days) => eprintln!(
                    "{noun} days of the {engine} engine, which is not selected, kept until retention but not queried: {days}"
                ),
                Err(err) => eprintln!("listing the {engine} {noun} days failed: {err}"),
            }
        }
    }

    /// The converted days of `signal`, if Parquet is its engine.
    #[cfg(feature = "parquet")]
    async fn converted_days(&self, signal: Signal) -> Option<Result<Vec<u64>, QueryError>> {
        Some(match signal {
            Signal::Logs => self.parquet_logs()?.converted_days().await,
            Signal::Metrics => self.parquet_metrics()?.converted_days().await,
            Signal::Traces => self.parquet_traces()?.converted_days().await,
        })
    }

    pub async fn writer_stopped(&self) {
        #[cfg(feature = "parquet")]
        tokio::select! {
            () = self.sqlite.writer_stopped() => {}
            () = if_selected(self.parquet_logs().map(ParquetLogHandle::writer_stopped)) => {}
            () = if_selected(self.parquet_metrics().map(ParquetMetricHandle::writer_stopped)) => {}
            () = if_selected(self.parquet_traces().map(ParquetTraceHandle::writer_stopped)) => {}
        }
        #[cfg(not(feature = "parquet"))]
        self.sqlite.writer_stopped().await;
    }

    pub async fn reader_stopped(&self) {
        #[cfg(feature = "parquet")]
        tokio::select! {
            () = self.sqlite.reader_stopped() => {}
            () = if_selected(self.parquet_logs().map(ParquetLogHandle::reader_stopped)) => {}
            () = if_selected(self.parquet_metrics().map(ParquetMetricHandle::reader_stopped)) => {}
            () = if_selected(self.parquet_traces().map(ParquetTraceHandle::reader_stopped)) => {}
        }
        #[cfg(not(feature = "parquet"))]
        self.sqlite.reader_stopped().await;
    }

    /// Never resolves when there is no merger thread.
    pub async fn merger_stopped(&self) {
        #[cfg(feature = "parquet")]
        tokio::select! {
            () = if_selected(self.parquet_logs().map(ParquetLogHandle::merger_stopped)) => {}
            () = if_selected(self.parquet_metrics().map(ParquetMetricHandle::merger_stopped)) => {}
            () = if_selected(self.parquet_traces().map(ParquetTraceHandle::merger_stopped)) => {}
        }
        #[cfg(not(feature = "parquet"))]
        std::future::pending::<()>().await;
    }

    #[cfg(feature = "parquet")]
    async fn parquet_days(&self, signal: Signal) -> Result<Vec<StoredDay>, Error> {
        let handles = (
            self.parquet_logs(),
            self.parquet_metrics(),
            self.parquet_traces(),
        );
        match (signal, handles) {
            (Signal::Logs, (Some(logs), _, _)) => logs.stored_days().await,
            (Signal::Metrics, (_, Some(metrics), _)) => metrics.stored_days().await,
            (Signal::Traces, (_, _, Some(traces))) => traces.stored_days().await,
            _ => {
                let root = Arc::clone(&self.parquet.root);
                blocking(move || parquet::stored_days(&root, signal)).await
            }
        }
    }

    #[cfg(feature = "parquet")]
    async fn drop_parquet_day(&self, signal: Signal, day: u64) -> Result<(), Error> {
        let handles = (
            self.parquet_logs(),
            self.parquet_metrics(),
            self.parquet_traces(),
        );
        match (signal, handles) {
            (Signal::Logs, (Some(logs), _, _)) => logs.drop_day(day).await,
            (Signal::Metrics, (_, Some(metrics), _)) => metrics.drop_day(day).await,
            (Signal::Traces, (_, _, Some(traces))) => traces.drop_day(day).await,
            _ => {
                let root = Arc::clone(&self.parquet.root);
                blocking(move || parquet::drop_day(&root, signal, day)).await
            }
        }
    }
}

/// The stop of a thread of a selected engine; never resolves for the other.
#[cfg(feature = "parquet")]
async fn if_selected(stopped: Option<impl Future<Output = ()>>) {
    match stopped {
        Some(stopped) => stopped.await,
        None => std::future::pending().await,
    }
}

#[cfg(feature = "parquet")]
async fn blocking<T: Send + 'static>(
    run: impl FnOnce() -> Result<T, parquet::Error> + Send + 'static,
) -> Result<T, Error> {
    match tokio::task::spawn_blocking(run).await {
        Ok(result) => result.map_err(|err| Error::WriteFailed(err.into())),
        Err(err) => Err(Error::WriteFailed(err.into())),
    }
}

/// The days of either engine.
#[cfg(feature = "parquet")]
fn union(mut days: Vec<StoredDay>, other: Vec<StoredDay>) -> Vec<StoredDay> {
    for stored in other {
        match days.iter_mut().find(|day| day.day == stored.day) {
            Some(day) => day.has_main |= stored.has_main,
            None => days.push(stored),
        }
    }
    days
}

impl PartitionStore for Store {
    async fn stored_days(&self, signal: Signal) -> Result<Vec<StoredDay>, Error> {
        let sqlite = self.sqlite.stored_days(signal).await?;
        // Both or neither: the deletion rules are wrong on a part of the days.
        #[cfg(feature = "parquet")]
        let sqlite = union(sqlite, self.parquet_days(signal).await?);
        Ok(sqlite)
    }

    async fn drop_day(&self, signal: Signal, day: u64) -> Result<(), Error> {
        let sqlite = self.sqlite.drop_day(signal, day).await;
        #[cfg(feature = "parquet")]
        let sqlite = sqlite.and(self.drop_parquet_day(signal, day).await);
        sqlite
    }
}

impl StoredSize for Store {
    async fn stored_bytes(&self) -> Result<[u64; 3], QueryError> {
        #[cfg_attr(not(feature = "parquet"), allow(unused_mut))]
        let mut bytes = self.sqlite.stored_bytes().await?;
        #[cfg(feature = "parquet")]
        // The sizes are in the order of `Signal::ALL`.
        for (signal, total) in Signal::ALL.into_iter().zip(&mut bytes) {
            let root = Arc::clone(&self.parquet.root);
            match blocking(move || parquet::stored_bytes(&root, signal)).await {
                Ok(parquet) => *total += parquet,
                Err(err) => eprintln!("measuring the parquet {} days failed: {err}", noun(signal)),
            }
        }
        Ok(bytes)
    }
}

impl DiskSpace for Store {
    async fn usage(&self) -> Result<DiskUsage, Error> {
        self.sqlite.usage().await
    }
}

impl LogStore for Store {
    async fn append(&self, records: Vec<LogRecord>, received_unix_nano: u64) -> Result<(), Error> {
        #[cfg(feature = "parquet")]
        if let Some(parquet) = self.parquet_logs() {
            return LogStore::append(parquet, records, received_unix_nano).await;
        }
        LogStore::append(&self.sqlite, records, received_unix_nano).await
    }

    async fn scan(
        &self,
        query: Query,
        limit: usize,
        after: Option<Cursor>,
    ) -> Result<Page, QueryError> {
        #[cfg(feature = "parquet")]
        if let Some(parquet) = self.parquet_logs() {
            return parquet.scan(query, limit, after).await;
        }
        self.sqlite.scan(query, limit, after).await
    }

    async fn count(&self, query: LogCountQuery) -> Result<Vec<LogCount>, QueryError> {
        #[cfg(feature = "parquet")]
        if let Some(parquet) = self.parquet_logs() {
            return LogStore::count(parquet, query).await;
        }
        self.sqlite.count(query).await
    }

    async fn count_filters(&self, query: Query) -> Result<FilterCounts, QueryError> {
        #[cfg(feature = "parquet")]
        if let Some(parquet) = self.parquet_logs() {
            return LogStore::count_filters(parquet, query).await;
        }
        self.sqlite.count_filters(query).await
    }
}

impl TraceStore for Store {
    async fn append(&self, spans: Vec<Span>) -> Result<(), telemetry::Error> {
        #[cfg(feature = "parquet")]
        if let Some(parquet) = self.parquet_traces() {
            return parquet.append(spans).await;
        }
        TraceStore::append(&self.sqlite, spans).await
    }

    async fn search_traces(
        &self,
        query: TraceQuery,
        limit: usize,
        after: Option<Cursor>,
    ) -> Result<TracePage, QueryError> {
        #[cfg(feature = "parquet")]
        if let Some(parquet) = self.parquet_traces() {
            return parquet.search_traces(query, limit, after).await;
        }
        self.sqlite.search_traces(query, limit, after).await
    }

    async fn trace(&self, trace_id: Vec<u8>) -> Result<Option<Trace>, QueryError> {
        #[cfg(feature = "parquet")]
        if let Some(parquet) = self.parquet_traces() {
            return parquet.trace(trace_id).await;
        }
        self.sqlite.trace(trace_id).await
    }
}

impl MetricStore for Store {
    async fn append(&self, points: Vec<Point>) -> Result<(), Error> {
        #[cfg(feature = "parquet")]
        if let Some(parquet) = self.parquet_metrics() {
            return parquet.append(points).await;
        }
        MetricStore::append(&self.sqlite, points).await
    }

    async fn aggregate(&self, query: MetricQuery) -> Result<MetricResult, QueryError> {
        #[cfg(feature = "parquet")]
        if let Some(parquet) = self.parquet_metrics() {
            return parquet.aggregate(query).await;
        }
        self.sqlite.aggregate(query).await
    }

    async fn names(
        &self,
        start_unix_nano: u64,
        end_unix_nano: u64,
        limit: usize,
    ) -> Result<Vec<MetricName>, QueryError> {
        #[cfg(feature = "parquet")]
        if let Some(parquet) = self.parquet_metrics() {
            return parquet.names(start_unix_nano, end_unix_nano, limit).await;
        }
        self.sqlite
            .names(start_unix_nano, end_unix_nano, limit)
            .await
    }

    async fn tags(
        &self,
        name: String,
        start_unix_nano: u64,
        end_unix_nano: u64,
    ) -> Result<MetricTags, QueryError> {
        #[cfg(feature = "parquet")]
        if let Some(parquet) = self.parquet_metrics() {
            return parquet.tags(name, start_unix_nano, end_unix_nano).await;
        }
        self.sqlite.tags(name, start_unix_nano, end_unix_nano).await
    }
}

#[cfg(all(test, feature = "parquet"))]
mod tests {
    use super::*;

    fn days(days: &[(u64, bool)]) -> Vec<StoredDay> {
        let days = days.iter();
        days.map(|&(day, has_main)| StoredDay { day, has_main })
            .collect()
    }

    #[tokio::test]
    async fn parquet_bytes_add_to_the_size_of_their_signal() {
        let dir = std::env::temp_dir().join(format!("tinyobserve-sizes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let storage = config::Storage {
            data_dir: dir.clone(),
            logs: "sqlite".into(),
            metrics: "sqlite".into(),
            traces: "sqlite".into(),
        };
        let store = Store::start(&storage).unwrap();
        let before = store.stored_bytes().await.unwrap();
        for (folder, bytes) in [("logs", 3), ("metrics", 5), ("traces", 7)] {
            std::fs::create_dir_all(dir.join(folder)).unwrap();
            std::fs::write(dir.join(folder).join("2000-01-01.parquet"), vec![0; bytes]).unwrap();
        }
        let after = store.stored_bytes().await.unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(after, [before[0] + 3, before[1] + 5, before[2] + 7]);
    }

    #[test]
    fn a_day_of_either_engine_is_listed_once() {
        let both = union(
            days(&[(1, false), (2, true)]),
            days(&[(1, true), (3, false)]),
        );
        assert_eq!(both, days(&[(1, true), (2, true), (3, false)]));
    }
}
