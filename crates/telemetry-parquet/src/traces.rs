//! Span storage, under `traces/`. A span is filed under the day of its start, and gets a
//! sequence number per day at append, which orders equal starts and is its `Cursor`.

mod codec;
mod index;
mod read;
mod segment;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashSet};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use parquet::file::reader::FileReader;
use tinyobserve_telemetry::{
    self as telemetry, Cursor, DayIdentity, QueryError, Signal, Span, Trace, TracePage, TraceQuery,
    TraceStore, day_name,
};

use crate::footer::Merged;
use crate::kind::{Inner, Kind};
use crate::store::ParquetHandle;
use crate::{
    Conversion, ConvertError, Error, FNV_OFFSET, NANOS_PER_DAY, ParquetStore, fnv, footer,
    query_error, rows,
};
use codec::{Buffered, Encoder, Record};
use segment::TraceWriter;

/// The trace store.
pub type ParquetTraceStore = ParquetStore<Traces>;

/// The trace store for async callers. Its threads end once every clone is dropped.
pub type ParquetTraceHandle = ParquetHandle<Traces>;

#[derive(Clone, Default)]
pub struct Traces;

/// What a day keeps of everything stored in it.
#[derive(Default)]
pub struct State {
    /// Keys of every stored Batch part.
    keys: HashSet<u64>,
    last_sequence: u64,
}

/// The rows and Batch keys of the current WAL.
#[derive(Default)]
pub struct Buffer {
    /// Shared, so that a read copies them cheaply.
    rows: Vec<Arc<Buffered>>,
    keys: Vec<u64>,
}

pub struct Footer {
    keys: Vec<u64>,
    last_sequence: u64,
}

#[derive(Clone, Copy)]
pub struct Limits {
    /// Span bytes a lookup returns.
    kept_bytes: usize,
    /// Spans a lookup returns.
    max_spans: usize,
    /// Bytes of columns and trace indexes a search examines.
    examined_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            kept_bytes: 2 << 20,
            max_spans: 10_000,
            examined_bytes: 256 << 20,
        }
    }
}

impl Kind for Traces {
    const SIGNAL: Signal = Signal::Traces;
    const SEGMENT_PAGE_ROWS: usize = 1024;
    const COMPACT_PAGE_ROWS: usize = 1024;
    const GROUP_ROWS: usize = 8192;
    const GROUP_BYTES: usize = 16 * 1024 * 1024;

    type Batch = Vec<Span>;
    type Record = Record;
    type Buffer = Buffer;
    type State = State;
    type Footer = Footer;
    type Probe = Arc<OnceLock<read::Probe>>;
    type Limits = Limits;

    fn load(state: &mut State, path: &Path) -> Result<Option<Merged>, Error> {
        let file = File::open(path)?;
        let reader = segment::open(file.try_clone()?, false)?;
        let metadata = reader.metadata();
        let (keys, merged) = footer::keys_and_merged(metadata, &file, Signal::Traces)?;
        state.keys.extend(keys);
        let sequence = footer::sequence(metadata, &file, Signal::Traces)?;
        state.last_sequence = state.last_sequence.max(sequence);
        Ok(merged)
    }

    /// Duplicates are told apart as the `SQLite` adapter does (ADR 0016).
    fn append(inner: &mut Inner<Self>, spans: Vec<Span>) -> Result<(), Error> {
        let mut by_day: BTreeMap<u64, Vec<Span>> = BTreeMap::new();
        for span in spans {
            let day = span.start_time_unix_nano / NANOS_PER_DAY;
            by_day.entry(day).or_default().push(span);
        }
        for (day, spans) in by_day {
            let name = day_name(day);
            let mut encoder = Encoder::default();
            let mut key = FNV_OFFSET;
            let rows = spans
                .into_iter()
                .map(|span| {
                    let (row, content) = encoder.row(span);
                    key = fnv(key, &content.to_le_bytes());
                    row
                })
                .collect();
            let state = inner.days.get(&name).map(|day| &day.state);
            if state.is_some_and(|state| state.keys.contains(&key)) {
                continue;
            }
            let record = Record {
                key: Some(key),
                first_sequence: state.map_or(0, |state| state.last_sequence) + 1,
                resources: encoder.into_resources(),
                rows,
            };
            inner.log(&name, record)?;
        }
        Ok(())
    }

    fn buffer(state: &mut State, buffer: &mut Buffer, record: Record) -> usize {
        let mut bytes: usize = record.resources.iter().map(prost::bytes::Bytes::len).sum();
        for (sequence, row) in (record.first_sequence..).zip(record.rows) {
            let resource = record.resources.get(row.resource as usize);
            let row = Buffered {
                sequence,
                resource: resource.cloned().unwrap_or_default(),
                row,
            };
            // The resource is shared, and counted once above.
            bytes += size_of::<Buffered>() + row.size() - row.resource.len();
            state.last_sequence = state.last_sequence.max(sequence);
            buffer.rows.push(Arc::new(row));
        }
        if let Some(key) = record.key {
            state.keys.insert(key);
            buffer.keys.push(key);
        }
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
        let mut rows = buffer.rows.clone();
        rows.sort_unstable_by_key(|row| row.position());
        let last_sequence = rows.iter().map(|row| row.sequence).max().unwrap_or(0);
        let mut writer = TraceWriter::create(path, page_rows, group_rows, group_bytes)?;
        for row in rows {
            writer.push(row)?;
        }
        let footer = Footer {
            keys: buffer.keys.clone(),
            last_sequence,
        };
        writer.finish(&footer, None)
    }

    fn footer(state: &State) -> Footer {
        Footer {
            keys: state.keys.iter().copied().collect(),
            last_sequence: state.last_sequence,
        }
    }

    fn merge(
        inputs: &[(Option<u64>, PathBuf)],
        footer: &Footer,
        merged: Merged,
        path: &Path,
        page_rows: usize,
        group_rows: usize,
        group_bytes: usize,
    ) -> Result<File, Error> {
        let mut writer = TraceWriter::create(path, page_rows, group_rows, group_bytes)?;
        let paths = inputs.iter().map(|(_, path)| path.as_path());
        rows::merge::<read::Scan>(paths, |row| writer.push(row))?;
        writer.finish(footer, Some(merged))
    }
}

impl ParquetStore<Traces> {
    /// Stores a Batch. On `Ok` it is durable, and a retry of it is not stored again.
    pub fn append(&self, spans: Vec<Span>) -> Result<(), Error> {
        self.append_batch(spans)
    }

    /// Stores the day of index `day` from another store, which identifies it as `source` and
    /// yields all of its spans in `batches`, in the order equal starts keep. They are numbered after those the
    /// day holds. A day is stored once. The caller appends nothing meanwhile.
    pub fn convert_day<E: std::error::Error + 'static>(
        &self,
        day: u64,
        source: DayIdentity,
        batches: impl IntoIterator<Item = Result<Vec<Span>, E>>,
    ) -> Result<Conversion, ConvertError<E>> {
        let name = day_name(day);
        let mut last = self.write(|inner| {
            let day = inner.days.get(&name);
            Ok(day.map_or(0, |day| day.state.last_sequence))
        })?;
        self.convert(day, source, batches, |_, spans: Vec<Span>| {
            let mut encoder = Encoder::default();
            let rows: Vec<_> = spans.into_iter().map(|s| encoder.row(s).0).collect();
            let first_sequence = last + 1;
            last += rows.len() as u64;
            // No Batch key, as a page is not a Batch.
            Record {
                first_sequence,
                resources: encoder.into_resources(),
                rows,
                ..Record::default()
            }
        })
    }

    /// `TraceStore::search_traces` on the calling thread. The port is on the handle.
    pub fn search_traces(
        &self,
        query: &TraceQuery,
        limit: usize,
        after: Option<Cursor>,
    ) -> Result<TracePage, QueryError> {
        read::search(self, query, limit, after, &|| false).map_err(query_error)
    }

    /// `TraceStore::trace` on the calling thread.
    pub fn trace(&self, trace_id: &[u8]) -> Result<Option<Trace>, QueryError> {
        read::lookup(self, trace_id, &|| false).map_err(query_error)
    }
}

impl TraceStore for ParquetTraceHandle {
    async fn append(&self, spans: Vec<Span>) -> Result<(), telemetry::Error> {
        self.append_batch(spans).await
    }

    async fn search_traces(
        &self,
        query: TraceQuery,
        limit: usize,
        after: Option<Cursor>,
    ) -> Result<TracePage, QueryError> {
        self.read(move |store, cancelled| read::search(store, &query, limit, after, cancelled))
            .await
    }

    async fn trace(&self, trace_id: Vec<u8>) -> Result<Option<Trace>, QueryError> {
        self.read(move |store, cancelled| read::lookup(store, &trace_id, cancelled))
            .await
    }
}
