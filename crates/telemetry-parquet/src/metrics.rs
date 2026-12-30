//! Metric storage, under `metrics/`.

pub(crate) mod codec;
pub(crate) mod read;
pub(crate) mod segment;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use parquet::file::reader::{FileReader, SerializedFileReader};
use prost::Message;
use prost::bytes::Bytes;
use tinyobserve_telemetry::{
    self as telemetry, DayIdentity, KeyValue, MetricName, MetricQuery, MetricResult, MetricStore,
    MetricTags, Point, QueryError, Signal, day_name,
};

use crate::footer::Merged;
use crate::kind::{Inner, Kind};
use crate::store::ParquetHandle;
use crate::{Conversion, ConvertError, Error, NANOS_PER_DAY, ParquetStore, footer, query_error};
use codec::{Record, Row, Series};
use read::{Order, SegmentFile, SharedSeries, file_cursors, merge};
use segment::SegmentWriter;

/// The metric store.
pub type ParquetMetricStore = ParquetStore<Metrics>;

/// The metric store for async callers. Its threads end once every clone is dropped.
pub type ParquetMetricHandle = ParquetHandle<Metrics>;

#[derive(Clone, Default)]
pub struct Metrics;

pub struct Limits {
    /// Most points one aggregation reads.
    pub(crate) max_rows: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_rows: read::MAX_ROWS,
        }
    }
}

/// The Series, rows and Batch keys of the current WAL.
#[derive(Default)]
pub struct Buffer {
    /// Shared with the queries that read it.
    pub(crate) series: HashMap<i64, Arc<Series>>,
    pub(crate) rows: Vec<Row>,
    keys: Vec<u64>,
}

pub(crate) const fn corrupt(what: &'static str) -> Error {
    Error::Corrupt(Signal::Metrics, what)
}

/// The record of the Points of one day, without the Series that `buffer` already holds.
fn record(buffer: &Buffer, points: &[&Point]) -> Record {
    let mut resource: Option<(&Arc<[KeyValue]>, Vec<u8>)> = None;
    let mut rows = Vec::with_capacity(points.len());
    let mut new_series = Vec::new();
    let mut added = HashSet::new();
    for point in points {
        let cached = match resource.take() {
            Some(cached) if Arc::ptr_eq(cached.0, &point.resource_attributes) => cached,
            _ => (
                &point.resource_attributes,
                codec::encode_sorted(&point.resource_attributes),
            ),
        };
        let (row, attributes) = codec::encode_point(point, &cached.1);
        if !buffer.series.contains_key(&row.series) && added.insert(row.series) {
            new_series.push(codec::new_series(point, row.series, &cached.1, attributes));
        }
        rows.push(row);
        resource = Some(cached);
    }
    let mut record = Record {
        points: rows,
        ..Record::default()
    };
    // Taken before the Series are added, so it depends on the Batch alone.
    record.key = crate::hash(&record.encode_to_vec());
    record.series = new_series;
    record
}

impl Kind for Metrics {
    const SIGNAL: Signal = Signal::Metrics;
    const SEGMENT_PAGE_ROWS: usize = 1024;
    const COMPACT_PAGE_ROWS: usize = 4096;
    const GROUP_ROWS: usize = 64 * 1024;
    const GROUP_BYTES: usize = 8 * 1024 * 1024;

    type Batch = Vec<Point>;
    type Record = Record;
    type Buffer = Buffer;
    /// Keys of every stored Batch part.
    type State = HashSet<u64>;
    type Footer = Vec<u64>;
    type Probe = ();
    type Limits = Limits;

    fn load(keys: &mut HashSet<u64>, path: &Path) -> Result<Option<Merged>, Error> {
        let file = File::open(path)?;
        let reader = SerializedFileReader::new(file.try_clone()?)?;
        let (stored, merged) = footer::keys_and_merged(reader.metadata(), &file, Signal::Metrics)?;
        keys.extend(stored);
        Ok(merged)
    }

    fn append(inner: &mut Inner<Self>, points: Vec<Point>) -> Result<(), Error> {
        let mut by_day: BTreeMap<u64, Vec<&Point>> = BTreeMap::new();
        for point in &points {
            by_day
                .entry(point.time_unix_nano / NANOS_PER_DAY)
                .or_default()
                .push(point);
        }
        for (day, points) in by_day {
            let name = day_name(day);
            let state = inner.days.entry(name.clone()).or_default();
            let record = record(&state.buffer, &points);
            if state.state.contains(&record.key) {
                continue;
            }
            inner.log(&name, record)?;
        }
        Ok(())
    }

    fn buffer(keys: &mut HashSet<u64>, buffer: &mut Buffer, record: Record) -> usize {
        let mut bytes = 0;
        for series in record.series {
            bytes += size_of::<Series>()
                + series.name.len()
                + series.unit.len()
                + series.resource.len()
                + series.attributes.len();
            buffer.series.insert(series.id, Arc::new(series));
        }
        for row in &record.points {
            let blob = match &row.value {
                Some(codec::Value::Blob(blob)) => blob.len(),
                _ => 0,
            };
            bytes += size_of::<Row>() + blob + row.bounds.as_ref().map_or(0, Bytes::len);
        }
        buffer.rows.extend(record.points);
        keys.insert(record.key);
        buffer.keys.push(record.key);
        bytes
    }

    fn is_empty(buffer: &Buffer) -> bool {
        buffer.rows.is_empty()
    }

    fn write_segment(
        buffer: &Buffer,
        path: &Path,
        page_rows: usize,
        group_rows: usize,
        group_bytes: usize,
    ) -> Result<File, Error> {
        let Buffer { series, rows, keys } = buffer;
        let mut ordered: Vec<&Series> = series.values().map(AsRef::as_ref).collect();
        ordered.sort_unstable_by_key(|series| (&series.name, series.id));
        let ranks: HashMap<i64, usize> = ordered.iter().map(|s| s.id).zip(0..).collect();
        // The index comes last, so equal times keep their arrival order.
        let mut sorted = Vec::with_capacity(rows.len());
        for (index, row) in rows.iter().enumerate() {
            let rank = ranks
                .get(&row.series)
                .ok_or(corrupt("row without a Series"))?;
            sorted.push((*rank, row.time, index));
        }
        sorted.sort_unstable();
        let mut writer = SegmentWriter::create(path, page_rows, group_rows, group_bytes)?;
        for (rank, _, index) in sorted {
            writer.push(ordered[rank], rows[index].clone())?;
        }
        writer.finish(keys, None)
    }

    fn footer(keys: &HashSet<u64>) -> Vec<u64> {
        keys.iter().copied().collect()
    }

    fn merge(
        inputs: &[(Option<u64>, PathBuf)],
        keys: &Vec<u64>,
        merged: Merged,
        path: &Path,
        page_rows: usize,
        group_rows: usize,
        group_bytes: usize,
    ) -> Result<File, Error> {
        let mut shared = SharedSeries::new();
        let mut files = inputs
            .iter()
            .map(|(_, path)| SegmentFile::open(File::open(path)?, None, &mut shared))
            .collect::<Result<Vec<_>, Error>>()?;
        // The order of the rows in every input, so their readers only move forward.
        let mut ordered: Vec<&Series> = shared.values().collect();
        ordered.sort_by(|a, b| (&a.name, a.id).cmp(&(&b.name, b.id)));
        let mut writer = SegmentWriter::create(path, page_rows, group_rows, group_bytes)?;
        let order = Order::Forward {
            start: 0,
            last: u64::MAX,
        };
        for series in ordered {
            let kind = codec::metric_kind(series)?;
            let cursors = file_cursors(&mut files, series.id, kind)?;
            merge(cursors, order, &|| Ok(()), |row| {
                writer.push(series, row)?;
                Ok(true)
            })?;
        }
        writer.finish(keys, Some(merged))
    }
}

impl ParquetStore<Metrics> {
    /// Stores a Batch. On `Ok` it is durable, and an exact retry is not stored again.
    pub fn append(&self, points: Vec<Point>) -> Result<(), Error> {
        self.append_batch(points)
    }

    /// Stores the day of index `day` from another store, which identifies it as `source` and
    /// yields all of its Points in `batches`. A day is stored once. The caller appends nothing meanwhile.
    pub fn convert_day<E: std::error::Error + 'static>(
        &self,
        day: u64,
        source: DayIdentity,
        batches: impl IntoIterator<Item = Result<Vec<Point>, E>>,
    ) -> Result<Conversion, ConvertError<E>> {
        self.convert(day, source, batches, |buffer, points: Vec<Point>| {
            record(buffer, &points.iter().collect::<Vec<_>>())
        })
    }

    /// `MetricStore::aggregate` on the calling thread. The port is on the handle.
    pub fn aggregate(&self, query: &MetricQuery) -> Result<MetricResult, QueryError> {
        read::aggregate(self, query, &|| false).map_err(query_error)
    }

    /// `MetricStore::names` on the calling thread.
    pub fn names(
        &self,
        start_unix_nano: u64,
        end_unix_nano: u64,
        limit: usize,
    ) -> Result<Vec<MetricName>, QueryError> {
        let range = start_unix_nano..end_unix_nano;
        read::names(self, range, limit, &|| false).map_err(query_error)
    }

    /// `MetricStore::tags` on the calling thread.
    pub fn tags(
        &self,
        name: &str,
        start_unix_nano: u64,
        end_unix_nano: u64,
    ) -> Result<MetricTags, QueryError> {
        let range = start_unix_nano..end_unix_nano;
        read::tags(self, name, range, &|| false).map_err(query_error)
    }

    /// Every Point with a time in `start..end`, ordered by time, signed Series id and arrival.
    pub fn scan_metrics(&self, start: u64, end: u64) -> Result<Vec<Point>, Error> {
        read::scan(self, start..end)
    }
}

impl MetricStore for ParquetMetricHandle {
    async fn append(&self, points: Vec<Point>) -> Result<(), telemetry::Error> {
        self.append_batch(points).await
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
