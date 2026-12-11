//! Benchmark-only store: the `SQLite` store, except that OTLP metric and log appends may go to Parquet.

use std::path::Path;
use std::sync::Arc;

use tinyobserve_telemetry::{
    Cursor, Error, FilterCounts, LogCount, LogCountQuery, LogRecord, LogStore, MetricName,
    MetricQuery, MetricResult, MetricStore, MetricTags, Page, Point, Query, QueryError, Span,
    Trace, TracePage, TraceQuery, TraceStore,
};
use tinyobserve_telemetry_parquet::ParquetSink;
use tinyobserve_telemetry_sqlite::SqliteLogStore;

#[derive(Clone)]
pub struct ExperimentStore {
    sqlite: SqliteLogStore,
    parquet: Option<Arc<ParquetSink>>,
}

impl ExperimentStore {
    /// Picks the variant from `TINYOBSERVE_EXPERIMENT_STORE`: `sqlite` (default), `sqlite-normal`,
    /// `parquet-wal` or `parquet-memory`.
    pub fn new(sqlite: SqliteLogStore, data_dir: &Path) -> anyhow::Result<Self> {
        let variant = std::env::var("TINYOBSERVE_EXPERIMENT_STORE").unwrap_or_default();
        let parquet = match variant.as_str() {
            "" | "sqlite" | "sqlite-normal" => None,
            "parquet-wal" => Some(true),
            "parquet-memory" => Some(false),
            other => anyhow::bail!("unknown TINYOBSERVE_EXPERIMENT_STORE {other:?}"),
        };
        eprintln!(
            "experiment store: {}",
            if variant.is_empty() {
                "sqlite"
            } else {
                &variant
            }
        );
        let parquet = parquet
            .map(|wal| ParquetSink::start(data_dir, wal).map(Arc::new))
            .transpose()?;
        Ok(Self { sqlite, parquet })
    }
}

impl LogStore for ExperimentStore {
    async fn append(&self, records: Vec<LogRecord>, received_unix_nano: u64) -> Result<(), Error> {
        match &self.parquet {
            Some(sink) => sink.append_logs(records, received_unix_nano).await,
            None => LogStore::append(&self.sqlite, records, received_unix_nano).await,
        }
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

impl MetricStore for ExperimentStore {
    async fn append(&self, points: Vec<Point>) -> Result<(), Error> {
        match &self.parquet {
            Some(sink) => sink.append_metrics(points).await,
            None => MetricStore::append(&self.sqlite, points).await,
        }
    }

    async fn aggregate(&self, query: MetricQuery) -> Result<MetricResult, QueryError> {
        self.sqlite.aggregate(query).await
    }

    async fn names(
        &self,
        start_unix_nano: u64,
        end_unix_nano: u64,
        limit: usize,
    ) -> Result<Vec<MetricName>, QueryError> {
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
        self.sqlite.tags(name, start_unix_nano, end_unix_nano).await
    }
}

impl TraceStore for ExperimentStore {
    async fn append(&self, spans: Vec<Span>) -> Result<(), Error> {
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
