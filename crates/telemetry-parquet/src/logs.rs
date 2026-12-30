//! Log storage, under `logs/`. Every record gets a sequence number per day at append, which
//! orders equal times and is its `Cursor`.

pub(crate) mod codec;
pub(crate) mod read;
pub(crate) mod segment;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs::File;
use std::path::{Path, PathBuf};

use parquet::file::reader::{FileReader, SerializedFileReader};
use tinyobserve_telemetry::{
    self as telemetry, Cursor, DayIdentity, FilterCounts, LogCount, LogCountQuery, LogRecord,
    LogStore, Page, Query, QueryError, Signal, day_name,
};

use crate::footer::Merged;
use crate::kind::{Inner, Kind};
use crate::store::ParquetHandle;
use crate::{
    Conversion, ConvertError, Error, FNV_OFFSET, NANOS_PER_DAY, ParquetStore, fnv, footer,
    query_error, rows,
};
use codec::{Buffered, Encoder, Receipts, Record};
use segment::LogWriter;

/// The log store.
pub type ParquetLogStore = ParquetStore<Logs>;

/// The log store for async callers. Its threads end once every clone is dropped.
pub type ParquetLogHandle = ParquetHandle<Logs>;

const SECOND: u64 = 1_000_000_000;
/// Identical records with no time received within this window are one delivery (ADR 0016).
const RETRY_WINDOW: u64 = 60 * SECOND;
/// Receipts this much older than the newest one of their day are forgotten. A clock that steps
/// back further than that can store a retried record twice.
const RECEIPT_LIFE: u64 = 600 * SECOND;
const RECEIPTS_KEY: &str = "tinyobserve.receipts";
#[derive(Clone, Default)]
pub struct Logs;

/// What a day keeps of everything stored in it.
#[derive(Default)]
pub struct State {
    /// Keys of every stored Batch part.
    keys: HashSet<u64>,
    /// `(content, receipt time)` of the records stored without a time.
    receipts: BTreeSet<(u64, u64)>,
    newest_receipt: u64,
    pruned_at: u64,
    last_sequence: u64,
}

impl State {
    fn receipt(&mut self, content: u64, received: u64) {
        self.receipts.insert((content, received));
        self.newest_receipt = self.newest_receipt.max(received);
    }

    fn seen(&self, content: u64, received: u64) -> bool {
        let lo = (content, received.saturating_sub(RETRY_WINDOW));
        let hi = (content, received.saturating_add(RETRY_WINDOW));
        self.receipts.range(lo..=hi).next().is_some()
    }

    /// Now and then, as it walks every receipt.
    fn prune(&mut self) {
        if self.newest_receipt >= self.pruned_at.saturating_add(RETRY_WINDOW) {
            let oldest = self.newest_receipt.saturating_sub(RECEIPT_LIFE);
            self.receipts.retain(|&(_, at)| at >= oldest);
            self.pruned_at = self.newest_receipt;
        }
    }
}

/// The rows, Batch keys and receipts of the current WAL.
#[derive(Default)]
pub struct Buffer {
    pub(crate) rows: Vec<Buffered>,
    keys: Vec<u64>,
    receipts: Vec<(u64, u64)>,
}

pub struct Footer {
    keys: Vec<u64>,
    receipts: Vec<(u64, u64)>,
    last_sequence: u64,
}

pub struct Limits {
    /// Record bytes a page keeps.
    pub(crate) kept_bytes: usize,
    /// Column bytes a search or a filter count examines.
    pub(crate) examined_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            kept_bytes: 2 << 20,
            examined_bytes: 256 << 20,
        }
    }
}

/// The footer entries of `receipts`, without those too old to ever match.
fn receipts_blob(receipts: &[(u64, u64)]) -> Vec<u8> {
    let newest = receipts.iter().map(|&(_, at)| at).max().unwrap_or(0);
    let oldest = newest.saturating_sub(RECEIPT_LIFE);
    let kept = receipts.iter().filter(|&&(_, at)| at >= oldest);
    Receipts::encode(kept.copied())
}

fn finish(writer: LogWriter, footer: &Footer, merged: Option<Merged>) -> Result<File, Error> {
    writer.finish(
        [
            (footer::BATCH_KEYS_KEY, footer::keys(footer.keys.clone())),
            (RECEIPTS_KEY, receipts_blob(&footer.receipts)),
            (
                footer::SEQUENCE_KEY,
                footer.last_sequence.to_le_bytes().to_vec(),
            ),
        ],
        merged,
    )
}

impl Kind for Logs {
    const SIGNAL: Signal = Signal::Logs;
    const SEGMENT_PAGE_ROWS: usize = 1024;
    const COMPACT_PAGE_ROWS: usize = 1024;
    const GROUP_ROWS: usize = 8192;
    const GROUP_BYTES: usize = 16 * 1024 * 1024;

    type Batch = (Vec<LogRecord>, u64);
    type Record = Record;
    type Buffer = Buffer;
    type State = State;
    type Footer = Footer;
    type Probe = ();
    type Limits = Limits;

    fn load(state: &mut State, path: &Path) -> Result<Option<Merged>, Error> {
        let file = File::open(path)?;
        let reader = SerializedFileReader::new(file.try_clone()?)?;
        let metadata = reader.metadata();
        let (keys, merged) = footer::keys_and_merged(metadata, &file, Signal::Logs)?;
        state.keys.extend(keys);
        let receipts: Receipts = footer::embedded(metadata, &file, RECEIPTS_KEY, Signal::Logs)?;
        for (content, received) in receipts.pairs() {
            // The files of a day come in any order.
            if received.saturating_add(RECEIPT_LIFE) >= state.newest_receipt {
                state.receipt(content, received);
            }
        }
        state.prune();
        let sequence = footer::sequence(metadata, &file, Signal::Logs)?;
        state.last_sequence = state.last_sequence.max(sequence);
        Ok(merged)
    }

    /// Duplicates are told apart as the `SQLite` adapter does (ADR 0016).
    fn append(inner: &mut Inner<Self>, (records, received): Self::Batch) -> Result<(), Error> {
        let mut by_day: BTreeMap<u64, Vec<LogRecord>> = BTreeMap::new();
        for record in records {
            let time = match record.time_unix_nano {
                0 => received,
                time => time,
            };
            by_day.entry(time / NANOS_PER_DAY).or_default().push(record);
        }
        // Records without a time are filed under the receipt day, and a delivery of the same
        // content may be in the neighbouring one.
        let near = [
            received.saturating_sub(RETRY_WINDOW),
            received,
            received.saturating_add(RETRY_WINDOW),
        ]
        .map(|time| day_name(time / NANOS_PER_DAY));
        for (day, records) in by_day {
            let name = day_name(day);
            let seen = |content| {
                near.iter().any(|day| {
                    let day = inner.days.get(day);
                    day.is_some_and(|day| day.state.seen(content, received))
                })
            };
            let mut encoder = Encoder::default();
            let mut rows = Vec::with_capacity(records.len());
            let mut untimed_rows = Vec::with_capacity(records.len());
            let mut receipts = Vec::new();
            let mut here = HashSet::new();
            let mut key = FNV_OFFSET;
            let mut timed = false;
            for record in records {
                let untimed = record.time_unix_nano == 0;
                let (mut row, content) = encoder.row(record);
                // Of the Batch alone: a record without a time is hashed with none.
                key = fnv(key, &content.to_le_bytes());
                if untimed {
                    if !here.insert(content) || seen(content) {
                        continue;
                    }
                    receipts.push(content);
                    row.time = received;
                } else {
                    timed = true;
                }
                untimed_rows.push(untimed);
                rows.push(row);
            }
            let state = inner.days.get(&name).map(|day| &day.state);
            let duplicate = timed && state.is_some_and(|state| state.keys.contains(&key));
            if duplicate {
                let mut untimed = untimed_rows.into_iter();
                rows.retain(|_| untimed.next() == Some(true));
            }
            if rows.is_empty() {
                continue;
            }
            let record = Record {
                key: (timed && !duplicate).then_some(key),
                first_sequence: state.map_or(0, |state| state.last_sequence) + 1,
                resources: encoder.into_resources(),
                rows,
                receipts,
                received,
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
            buffer.rows.push(row);
        }
        if let Some(key) = record.key {
            state.keys.insert(key);
            buffer.keys.push(key);
        }
        for content in record.receipts {
            state.receipt(content, record.received);
            buffer.receipts.push((content, record.received));
        }
        state.prune();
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
        let mut rows: Vec<&Buffered> = buffer.rows.iter().collect();
        rows.sort_unstable_by_key(|row| row.position());
        let mut writer = LogWriter::create(path, page_rows, group_rows, group_bytes)?;
        for row in rows {
            writer.push(row.clone())?;
        }
        let footer = Footer {
            keys: buffer.keys.clone(),
            receipts: buffer.receipts.clone(),
            last_sequence: buffer
                .rows
                .iter()
                .map(|row| row.sequence)
                .max()
                .unwrap_or(0),
        };
        finish(writer, &footer, None)
    }

    fn footer(state: &State) -> Footer {
        Footer {
            keys: state.keys.iter().copied().collect(),
            receipts: state.receipts.iter().copied().collect(),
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
        let mut writer = LogWriter::create(path, page_rows, group_rows, group_bytes)?;
        let paths = inputs.iter().map(|(_, path)| path.as_path());
        rows::merge::<read::Filter>(paths, |row| writer.push(row))?;
        finish(writer, footer, Some(merged))
    }
}

impl ParquetStore<Logs> {
    /// Stores a Batch. On `Ok` it is durable, and a retry of it is not stored again. A record
    /// without a time takes `received_unix_nano`.
    pub fn append(&self, records: Vec<LogRecord>, received_unix_nano: u64) -> Result<(), Error> {
        self.append_batch((records, received_unix_nano))
    }

    /// Stores the day of index `day` from another store, which identifies it as `source` and yields
    /// all of its records in `batches`, in the order equal times keep. They are numbered after
    /// those the day holds. A day is stored once. The caller appends nothing meanwhile.
    pub fn convert_day<E: std::error::Error + 'static>(
        &self,
        day: u64,
        source: DayIdentity,
        batches: impl IntoIterator<Item = Result<Vec<LogRecord>, E>>,
    ) -> Result<Conversion, ConvertError<E>> {
        let name = day_name(day);
        let mut last = self.write(|inner| {
            let day = inner.days.get(&name);
            Ok(day.map_or(0, |day| day.state.last_sequence))
        })?;
        self.convert(day, source, batches, |_, records: Vec<LogRecord>| {
            let mut encoder = Encoder::default();
            let rows: Vec<_> = records.into_iter().map(|r| encoder.row(r).0).collect();
            let first_sequence = last + 1;
            last += rows.len() as u64;
            // No Batch key, as a page is not a Batch, and no receipts.
            Record {
                first_sequence,
                resources: encoder.into_resources(),
                rows,
                ..Record::default()
            }
        })
    }

    /// `LogStore::scan` on the calling thread. The port is on the handle.
    pub fn scan(
        &self,
        query: &Query,
        limit: usize,
        after: Option<Cursor>,
    ) -> Result<Page, QueryError> {
        read::scan(self, query, limit, after, &|| false).map_err(query_error)
    }

    /// `LogStore::count` on the calling thread.
    pub fn count(&self, query: &LogCountQuery) -> Result<Vec<LogCount>, QueryError> {
        read::count(self, query, &|| false).map_err(query_error)
    }

    /// `LogStore::count_filters` on the calling thread.
    pub fn count_filters(&self, query: &Query) -> Result<FilterCounts, QueryError> {
        read::count_filters(self, query, &|| false).map_err(query_error)
    }
}

impl LogStore for ParquetLogHandle {
    async fn append(
        &self,
        records: Vec<LogRecord>,
        received_unix_nano: u64,
    ) -> Result<(), telemetry::Error> {
        self.append_batch((records, received_unix_nano)).await
    }

    async fn scan(
        &self,
        query: Query,
        limit: usize,
        after: Option<Cursor>,
    ) -> Result<Page, QueryError> {
        self.read(move |store, cancelled| read::scan(store, &query, limit, after, cancelled))
            .await
    }

    async fn count(&self, query: LogCountQuery) -> Result<Vec<LogCount>, QueryError> {
        self.read(move |store, cancelled| read::count(store, &query, cancelled))
            .await
    }

    async fn count_filters(&self, query: Query) -> Result<FilterCounts, QueryError> {
        self.read(move |store, cancelled| read::count_filters(store, &query, cancelled))
            .await
    }
}
