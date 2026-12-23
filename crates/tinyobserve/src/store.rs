//! The one store of the binary: logs, traces and disk usage in `SQLite`, metrics in the engine of
//! `storage.metrics`.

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
use tinyobserve_telemetry_parquet::{self as parquet, ParquetMetricHandle};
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
    /// Set when Parquet is the selected engine.
    selected: Option<ParquetMetricHandle>,
}

impl Store {
    pub fn start(storage: &config::Storage) -> anyhow::Result<Self> {
        let data_dir: &Path = &storage.data_dir;
        let at = |err: &dyn std::fmt::Display| {
            anyhow::anyhow!("cannot use storage.data_dir {}: {err}", data_dir.display())
        };
        let sqlite = SqliteLogStore::start(data_dir).map_err(|err| at(&err))?;
        #[cfg(feature = "parquet")]
        let parquet = Parquet {
            root: data_dir.into(),
            selected: (storage.metrics == "parquet")
                .then(|| ParquetMetricHandle::start(data_dir))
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
    fn selected(&self) -> Option<&ParquetMetricHandle> {
        self.parquet.selected.as_ref()
    }

    pub async fn index_old_series(&self) {
        self.sqlite.index_old_series().await;
    }

    /// Says how many days the engine that is not selected holds, if any.
    #[cfg(feature = "parquet")]
    pub async fn report_unselected_days(&self) {
        let (engine, days) = if self.selected().is_some() {
            ("sqlite", self.sqlite.stored_days(Signal::Metrics).await)
        } else {
            ("parquet", self.parquet_days().await)
        };
        match days.map(|days| days.iter().filter(|day| day.has_main).count()) {
            Ok(0) => {}
            Ok(days) => eprintln!(
                "metric days of the {engine} engine, which is not selected, kept until retention but not queried: {days}"
            ),
            Err(err) => eprintln!("listing the {engine} metric days failed: {err}"),
        }
    }

    pub async fn writer_stopped(&self) {
        #[cfg(feature = "parquet")]
        if let Some(parquet) = self.selected() {
            tokio::select! {
                () = self.sqlite.writer_stopped() => {}
                () = parquet.writer_stopped() => {}
            }
            return;
        }
        self.sqlite.writer_stopped().await;
    }

    pub async fn reader_stopped(&self) {
        #[cfg(feature = "parquet")]
        if let Some(parquet) = self.selected() {
            tokio::select! {
                () = self.sqlite.reader_stopped() => {}
                () = parquet.reader_stopped() => {}
            }
            return;
        }
        self.sqlite.reader_stopped().await;
    }

    /// Never resolves when there is no merger thread.
    pub async fn merger_stopped(&self) {
        #[cfg(feature = "parquet")]
        if let Some(parquet) = self.selected() {
            return parquet.merger_stopped().await;
        }
        std::future::pending::<()>().await;
    }

    #[cfg(feature = "parquet")]
    async fn parquet_days(&self) -> Result<Vec<StoredDay>, Error> {
        if let Some(parquet) = self.selected() {
            return parquet.stored_days().await;
        }
        let root = Arc::clone(&self.parquet.root);
        blocking(move || parquet::stored_days(&root)).await
    }

    #[cfg(feature = "parquet")]
    async fn drop_parquet_day(&self, day: u64) -> Result<(), Error> {
        if let Some(parquet) = self.selected() {
            return parquet.drop_day(day).await;
        }
        let root = Arc::clone(&self.parquet.root);
        blocking(move || parquet::drop_day(&root, day)).await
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

/// A day of either engine. A listing that fails is logged, so that it does not hide the days of
/// the other engine.
#[cfg(feature = "parquet")]
fn union(
    sqlite: Result<Vec<StoredDay>, Error>,
    parquet: Result<Vec<StoredDay>, Error>,
) -> Result<Vec<StoredDay>, Error> {
    let (mut days, other) = match (sqlite, parquet) {
        (Ok(sqlite), Ok(parquet)) => (sqlite, parquet),
        (Ok(days), Err(err)) => {
            eprintln!("listing the parquet metric days failed: {err}");
            return Ok(days);
        }
        (Err(err), Ok(days)) => {
            eprintln!("listing the sqlite metric days failed: {err}");
            return Ok(days);
        }
        (Err(err), Err(_)) => return Err(err),
    };
    for stored in other {
        match days.iter_mut().find(|day| day.day == stored.day) {
            Some(day) => day.has_main |= stored.has_main,
            None => days.push(stored),
        }
    }
    Ok(days)
}

impl PartitionStore for Store {
    async fn stored_days(&self, signal: Signal) -> Result<Vec<StoredDay>, Error> {
        let sqlite = self.sqlite.stored_days(signal).await;
        #[cfg(feature = "parquet")]
        if signal == Signal::Metrics {
            return union(sqlite, self.parquet_days().await);
        }
        sqlite
    }

    async fn drop_day(&self, signal: Signal, day: u64) -> Result<(), Error> {
        let sqlite = self.sqlite.drop_day(signal, day).await;
        #[cfg(feature = "parquet")]
        if signal == Signal::Metrics {
            let parquet = self.drop_parquet_day(day).await;
            return sqlite.and(parquet);
        }
        sqlite
    }
}

impl StoredSize for Store {
    async fn stored_bytes(&self) -> Result<[u64; 3], QueryError> {
        #[cfg_attr(not(feature = "parquet"), allow(unused_mut))]
        let mut bytes = self.sqlite.stored_bytes().await?;
        #[cfg(feature = "parquet")]
        {
            let root = Arc::clone(&self.parquet.root);
            match blocking(move || parquet::stored_bytes(&root)).await {
                // In the order of `Signal::ALL`.
                Ok(parquet) => bytes[1] += parquet,
                Err(err) => eprintln!("measuring the parquet metric days failed: {err}"),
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
        LogStore::append(&self.sqlite, records, received_unix_nano).await
    }

    async fn scan(
        &self,
        query: Query,
        limit: usize,
        after: Option<Cursor>,
    ) -> Result<Page, QueryError> {
        self.sqlite.scan(query, limit, after).await
    }

    async fn count(&self, query: LogCountQuery) -> Result<Vec<LogCount>, QueryError> {
        self.sqlite.count(query).await
    }

    async fn count_filters(&self, query: Query) -> Result<FilterCounts, QueryError> {
        self.sqlite.count_filters(query).await
    }
}

impl TraceStore for Store {
    async fn append(&self, spans: Vec<Span>) -> Result<(), telemetry::Error> {
        TraceStore::append(&self.sqlite, spans).await
    }

    async fn search_traces(
        &self,
        query: TraceQuery,
        limit: usize,
        after: Option<Cursor>,
    ) -> Result<TracePage, QueryError> {
        self.sqlite.search_traces(query, limit, after).await
    }

    async fn trace(&self, trace_id: Vec<u8>) -> Result<Option<Trace>, QueryError> {
        self.sqlite.trace(trace_id).await
    }
}

impl MetricStore for Store {
    async fn append(&self, points: Vec<Point>) -> Result<(), Error> {
        #[cfg(feature = "parquet")]
        if let Some(parquet) = self.selected() {
            return parquet.append(points).await;
        }
        MetricStore::append(&self.sqlite, points).await
    }

    async fn aggregate(&self, query: MetricQuery) -> Result<MetricResult, QueryError> {
        #[cfg(feature = "parquet")]
        if let Some(parquet) = self.selected() {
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
        if let Some(parquet) = self.selected() {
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
        if let Some(parquet) = self.selected() {
            return parquet.tags(name, start_unix_nano, end_unix_nano).await;
        }
        self.sqlite.tags(name, start_unix_nano, end_unix_nano).await
    }
}

#[cfg(all(test, feature = "parquet"))]
mod tests {
    use super::*;

    fn days(days: &[(u64, bool)]) -> Result<Vec<StoredDay>, Error> {
        let days = days.iter();
        Ok(days
            .map(|&(day, has_main)| StoredDay { day, has_main })
            .collect())
    }

    #[test]
    fn a_day_of_either_engine_is_listed_and_a_failed_listing_hides_nothing() {
        let both = union(
            days(&[(1, false), (2, true)]),
            days(&[(1, true), (3, false)]),
        );
        assert_eq!(
            both.unwrap(),
            days(&[(1, true), (2, true), (3, false)]).unwrap()
        );
        let failed = || Err(Error::StorageUnavailable);
        let one = days(&[(1, true)]).unwrap();
        assert_eq!(union(failed(), days(&[(1, true)])).unwrap(), one);
        assert_eq!(union(days(&[(1, true)]), failed()).unwrap(), one);
        assert!(union(failed(), failed()).is_err());
    }
}
