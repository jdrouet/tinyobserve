//! Searches and lookups over a snapshot of the store. Results match the `SQLite` adapter's.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use parquet::file::reader::{FileReader, RowGroupReader, SerializedFileReader};
use prost::bytes::Bytes;
use tinyobserve_telemetry::{
    AnyValue, Cursor, KeyValue, Signal, Trace, TracePage, TraceQuery, TraceRoot, TraceSummary,
};

use super::codec::{self, Buffered};
use super::segment::{self, Values};
use super::{Limits, ParquetTraceStore, index};
use crate::rows::{CHUNK_ROWS, Cache, Rows, SEQUENCE, TIME};
use crate::walk::{DayData, Next, Position, Walk, before, resume};
use crate::wire::decode_attributes;
use crate::{Check, Error, NANOS_PER_DAY, footer, unreadable, watch, window};

/// Decoded column bytes a read keeps.
const CHUNK_CACHE_BYTES: usize = 8 << 20;
/// Spans of a lookup read at once.
const LOOKUP_ROWS: usize = 256;

fn corrupt(what: &'static str) -> Error {
    Error::Corrupt(Signal::Traces, what)
}

/// The filters of a search, as `TraceQuery::matches_span` applies them.
pub(crate) struct Scan {
    query: TraceQuery,
    /// Inclusive.
    window: (u64, u64),
    /// Whether a resource has the wanted service.
    services: Cache<bool>,
}

impl Scan {
    /// The columns the filters need besides the start.
    fn columns(&self) -> Vec<usize> {
        let query = &self.query;
        [
            (query.min_duration_nanos.is_some(), segment::DURATION),
            (query.operation.is_some(), segment::NAME),
            (query.service.is_some(), segment::RESOURCE),
            (!query.attributes.is_empty(), segment::ATTRIBUTES),
        ]
        .into_iter()
        .filter_map(|(used, column)| used.then_some(column))
        .collect()
    }

    /// Whether the filter of one of the `columns` holds.
    fn passes(&mut self, column: usize, stored: &Buffered) -> Result<bool, Error> {
        let row = &stored.row;
        let query = &self.query;
        Ok(match column {
            segment::DURATION => query
                .min_duration_nanos
                .is_none_or(|min| row.end.saturating_sub(row.start) >= min),
            segment::NAME => query
                .operation
                .as_ref()
                .is_none_or(|name| name.as_bytes() == row.name),
            segment::RESOURCE => {
                let Some(service) = &query.service else {
                    return Ok(true);
                };
                *self.services.get(&stored.resource, || {
                    let wanted = AnyValue::String(service.clone());
                    let attributes = decode_attributes(&stored.resource)?;
                    Ok(has(&attributes, "service.name", &wanted))
                })?
            }
            _ => {
                let attributes = decode_attributes(&row.attributes)?;
                let mut wanted = query.attributes.iter();
                wanted.all(|(key, value)| has(&attributes, key, value))
            }
        })
    }
}

fn has(attributes: &[KeyValue], key: &str, value: &AnyValue) -> bool {
    attributes
        .iter()
        .any(|kv| kv.key == key && kv.value.as_ref() == Some(value))
}

impl Rows for Scan {
    const SIGNAL: Signal = Signal::Traces;
    type Row = Arc<Buffered>;

    fn position(row: &Self::Row) -> Position {
        row.position()
    }

    fn size(row: &Self::Row) -> usize {
        row.size()
    }

    fn open(file: File) -> Result<SerializedFileReader<File>, Error> {
        segment::open(file, true)
    }

    fn whole(group: &dyn RowGroupReader, rows: &[usize]) -> Result<Vec<Self::Row>, Error> {
        let (rows, _) = segment::rows(group, rows, &segment::ALL_COLUMNS)?;
        Ok(rows.into_iter().map(Arc::new).collect())
    }

    fn matches(&mut self, row: &Self::Row) -> Result<bool, Error> {
        if !(self.window.0..=self.window.1).contains(&row.row.start) {
            return Ok(false);
        }
        for column in self.columns() {
            if !self.passes(column, row)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The walk has applied the time. Each filter reads only its column at the rows left.
    fn pick(
        &mut self,
        group: &dyn RowGroupReader,
        mut rows: Vec<usize>,
        examined: &mut usize,
    ) -> Result<Vec<usize>, Error> {
        for column in self.columns() {
            if rows.is_empty() {
                break;
            }
            let (read, bytes) = segment::rows(group, &rows, &[column])?;
            *examined += bytes;
            let mut kept = Vec::new();
            for (row, stored) in rows.into_iter().zip(&read) {
                if self.passes(column, stored)? {
                    kept.push(row);
                }
            }
            rows = kept;
        }
        Ok(rows)
    }

    fn read(
        &mut self,
        group: &dyn RowGroupReader,
        rows: &[usize],
    ) -> Result<(Vec<Self::Row>, usize), Error> {
        let (rows, examined) = segment::rows(group, rows, &[segment::TRACE_ID])?;
        Ok((rows.into_iter().map(Arc::new).collect(), examined))
    }
}

/// The rows of each day a walk takes.
type Days = Vec<(u64, DayData<Arc<Buffered>>)>;

/// What the store held when the read started.
struct Snapshot {
    /// Open handles outlive a later merge or removal. Those of every day, with its index.
    files: Vec<(u64, PathBuf, File, Arc<OnceLock<Probe>>)>,
    buffered: Vec<(u64, Vec<Arc<Buffered>>)>,
    deadline: std::time::Duration,
    limits: Limits,
}

impl Snapshot {
    /// Taken under one lock, so a flush is seen entirely or not at all.
    fn take(store: &ParquetTraceStore) -> Result<Self, Error> {
        let mut inner = store
            .inner
            .lock()
            .map_err(|_| Error::Refused(Signal::Traces))?;
        let day_index = |name: &str| crate::day_index(name).ok_or_else(|| corrupt("day name"));
        let mut files = Vec::new();
        // Every day name sorts between these bounds.
        for (day, segment, path) in inner.parquet_files("0", crate::ALL_DAYS)? {
            let file = File::open(&path)?;
            let index = day_index(&day)?;
            let probes = &mut inner.days.entry(day).or_default().probes;
            files.push((
                index,
                path,
                file,
                probes.entry(segment).or_default().clone(),
            ));
        }
        let mut buffered = Vec::new();
        for (name, state) in &inner.days {
            if !state.buffer.rows.is_empty() {
                buffered.push((day_index(name)?, state.buffer.rows.clone()));
            }
        }
        Ok(Self {
            files,
            buffered,
            deadline: inner.deadline,
            limits: inner.limits,
        })
    }

    /// What a walk from `top` down to the time `start` reads.
    fn days(&self, start: u64, top: Position) -> Result<Days, Error> {
        let mut days: BTreeMap<u64, DayData<Arc<Buffered>>> = BTreeMap::new();
        if start <= top.0 {
            let range = start / NANOS_PER_DAY..=top.0 / NANOS_PER_DAY;
            for (day, _, file, _) in &self.files {
                if range.contains(day) {
                    days.entry(*day).or_default().files.push(file.try_clone()?);
                }
            }
            for (day, rows) in &self.buffered {
                let rows: Vec<_> = rows
                    .iter()
                    .filter(|row| row.row.start >= start && row.position() <= top)
                    .cloned()
                    .collect();
                if !rows.is_empty() {
                    days.entry(*day).or_default().rows = rows;
                }
            }
        }
        Ok(days.into_iter().collect())
    }
}

/// What the probe of a file needs, read once.
pub struct Probe {
    /// Of the trace index.
    offset: u64,
    rows: u32,
    /// The first row of each group.
    firsts: Vec<usize>,
}

impl Probe {
    fn open(file: &File) -> Result<Self, Error> {
        let reader = segment::open(file.try_clone()?, false)?;
        let metadata = reader.metadata();
        let mut firsts = Vec::new();
        let mut rows = 0usize;
        for group in metadata.row_groups() {
            firsts.push(rows);
            rows = usize::try_from(group.num_rows())
                .ok()
                .and_then(|group| rows.checked_add(group))
                .ok_or_else(|| corrupt("row number"))?;
        }
        let rows = u32::try_from(rows).map_err(|_| corrupt("too many rows in a file"))?;
        let (offset, length) = footer::location(metadata, index::KEY, Signal::Traces)?;
        let fits = offset
            .checked_add(length as u64)
            .is_some_and(|end| file.metadata().is_ok_and(|meta| end <= meta.len()));
        if length as u64 != u64::from(rows) * 8 || !fits {
            return Err(corrupt("trace index length"));
        }
        Ok(Self {
            offset,
            rows,
            firsts,
        })
    }
}

/// One file of the snapshot, opened as far as the read needs it.
struct Table {
    path: PathBuf,
    file: File,
    /// Shared by the reads of the file.
    probe: Arc<OnceLock<Probe>>,
    /// With the page index, once a lookup hits.
    reader: Option<SerializedFileReader<File>>,
}

/// Where a span of a trace is.
enum At {
    Buffer(Arc<Buffered>),
    /// Row `row` of the file `table`.
    File {
        table: usize,
        row: usize,
    },
}

struct Found {
    position: Position,
    at: At,
}

/// The spans of traces, from every file and the buffer.
struct Spans<'a> {
    tables: Vec<Table>,
    buffered: Vec<Arc<Buffered>>,
    /// The buffered rows by trace id, built at the first lookup.
    by_trace: Option<HashMap<Bytes, Vec<usize>>>,
    /// Decoded chunks by (file, column, first row).
    chunks: HashMap<(usize, usize, usize), Rc<Values>>,
    cached_bytes: usize,
    /// Bytes of columns decoded and of trace indexes read.
    examined: usize,
    check: Check<'a>,
}

impl<'a> Spans<'a> {
    fn new(snapshot: Snapshot, check: Check<'a>) -> Self {
        Self {
            tables: snapshot
                .files
                .into_iter()
                .map(|(_, path, file, probe)| Table {
                    path,
                    file,
                    probe,
                    reader: None,
                })
                .collect(),
            buffered: snapshot
                .buffered
                .into_iter()
                .flat_map(|(_, rows)| rows)
                .collect(),
            by_trace: None,
            chunks: HashMap::new(),
            cached_bytes: 0,
            examined: 0,
            check,
        }
    }

    /// The 1024 rows of a column from `first`, which starts a chunk of its group.
    fn chunk(&mut self, table: usize, column: usize, first: usize) -> Result<Rc<Values>, Error> {
        if let Some(values) = self.chunks.get(&(table, column, first)) {
            return Ok(Rc::clone(values));
        }
        (self.check)()?;
        let Table { probe, reader, .. } = &self.tables[table];
        let (Some(probe), Some(reader)) = (probe.get(), reader) else {
            return Err(corrupt("file not open"));
        };
        let group = probe.firsts.partition_point(|&at| at <= first) - 1;
        let handle = reader.get_row_group(group)?;
        let len =
            usize::try_from(handle.metadata().num_rows()).map_err(|_| corrupt("row number"))?;
        let from = first - probe.firsts[group];
        let rows: Vec<usize> = (from..len.min(from + CHUNK_ROWS)).collect();
        let values = Rc::new(segment::values(handle.as_ref(), column, &rows)?);
        drop(handle);
        let bytes = values.len_bytes();
        self.examined += bytes;
        // One too large for the cache is decoded again by the next call.
        if bytes <= CHUNK_CACHE_BYTES {
            if self.cached_bytes + bytes > CHUNK_CACHE_BYTES {
                self.chunks.clear();
                self.cached_bytes = 0;
            }
            self.cached_bytes += bytes;
            self.chunks
                .insert((table, column, first), Rc::clone(&values));
        }
        Ok(values)
    }

    /// Sets `column` of the rows, whose places in ascending order of file and row are `places`.
    fn fill(
        &mut self,
        column: usize,
        places: &[(usize, usize, usize)],
        rows: &mut [Buffered],
    ) -> Result<(), Error> {
        let mut held: Option<((usize, usize), Rc<Values>)> = None;
        for &(table, row, at) in places {
            let probe = self.tables[table].probe.get();
            let firsts = &probe.ok_or_else(|| corrupt("file not open"))?.firsts;
            let group = firsts.partition_point(|&first| first <= row) - 1;
            let offset = (row - firsts[group]) % CHUNK_ROWS;
            let first = row - offset;
            let values = match held.take() {
                Some((of, values)) if of == (table, first) => values,
                _ => self.chunk(table, column, first)?,
            };
            values.set(offset, &mut rows[at], column);
            held = Some(((table, first), values));
        }
        Ok(())
    }

    /// The rows of the spans with their position and `columns`. A buffered one has every column.
    fn load(&mut self, found: &[Found], columns: &[usize]) -> Result<Vec<Arc<Buffered>>, Error> {
        (self.check)()?;
        let mut rows = Vec::new();
        let mut places = Vec::new();
        for span in found {
            if let At::File { table, row } = span.at {
                places.push((table, row, rows.len()));
                rows.push(Buffered::at(span.position));
            }
        }
        places.sort_unstable();
        for &column in columns {
            self.fill(column, &places, &mut rows)?;
        }
        let mut read = rows.into_iter();
        found
            .iter()
            .map(|span| match &span.at {
                At::Buffer(row) => Ok(Arc::clone(row)),
                At::File { .. } => read
                    .next()
                    .map(Arc::new)
                    .ok_or_else(|| corrupt("row number")),
            })
            .collect()
    }

    /// Adds the `rows` of a file that are of the trace: hashes collide.
    fn verify(
        &mut self,
        table: usize,
        rows: &[usize],
        trace_id: &[u8],
        found: &mut Vec<Found>,
    ) -> Result<(), Error> {
        let mut places: Vec<_> = (0..rows.len()).map(|at| (table, rows[at], at)).collect();
        let mut read: Vec<Buffered> = rows.iter().map(|_| Buffered::default()).collect();
        self.fill(segment::TRACE_ID, &places, &mut read)?;
        places.retain(|&(.., at)| read[at].row.trace_id == trace_id);
        self.fill(TIME, &places, &mut read)?;
        self.fill(SEQUENCE, &places, &mut read)?;
        found.extend(places.into_iter().map(|(table, row, at)| Found {
            position: read[at].position(),
            at: At::File { table, row },
        }));
        Ok(())
    }

    /// The spans of a trace in every file and the buffer, ascending.
    fn of(&mut self, trace_id: &[u8]) -> Result<Vec<Found>, Error> {
        let mut found = Vec::new();
        for table in 0..self.tables.len() {
            (self.check)()?;
            let entry = &mut self.tables[table];
            let probe = match entry.probe.get() {
                Some(probe) => probe,
                None => {
                    let probe = Probe::open(&entry.file).inspect_err(unreadable(&entry.path))?;
                    entry.probe.get_or_init(|| probe)
                }
            };
            let rows = index::candidates(
                &entry.file,
                probe.offset,
                probe.rows,
                trace_id,
                &mut self.examined,
                self.check,
            )
            .inspect_err(|err| {
                if matches!(err, Error::Io(_) | Error::Corrupt(..)) {
                    unreadable(&entry.path)(err);
                }
            })?;
            if rows.is_empty() {
                continue;
            }
            if entry.reader.is_none() {
                entry.reader = Some(segment::open(entry.file.try_clone()?, true)?);
            }
            // A trace can have most rows of a file, and a decoded row is large.
            for rows in rows.chunks(CHUNK_ROWS) {
                self.verify(table, rows, trace_id, &mut found)?;
            }
        }
        let buffered = &self.buffered;
        let by_trace = self.by_trace.get_or_insert_with(|| {
            let mut by_trace: HashMap<Bytes, Vec<usize>> = HashMap::new();
            for (at, row) in buffered.iter().enumerate() {
                by_trace
                    .entry(row.row.trace_id.clone())
                    .or_default()
                    .push(at);
            }
            by_trace
        });
        for &at in by_trace.get(trace_id).into_iter().flatten() {
            found.push(Found {
                position: buffered[at].position(),
                at: At::Buffer(Arc::clone(&buffered[at])),
            });
        }
        found.sort_unstable_by_key(|span| span.position);
        Ok(found)
    }

    /// The summary over every span of a trace, `None` without one.
    fn summary(&mut self, trace_id: &[u8], found: &[Found]) -> Result<Option<TraceSummary>, Error> {
        let Some(first) = found.first() else {
            return Ok(None);
        };
        let start = first.position.0;
        let (mut last, mut error, mut root) = (0, false, None);
        let mut ids = HashSet::new();
        let mut parents = Vec::new();
        let columns = [
            segment::DURATION,
            segment::STATUS_CODE,
            segment::SPAN_ID,
            segment::PARENT_SPAN_ID,
        ];
        for (chunk, spans) in found.chunks(CHUNK_ROWS).enumerate() {
            let rows = self.load(spans, &columns)?;
            for (at, stored) in rows.iter().enumerate() {
                let row = &stored.row;
                last = last.max(row.end);
                error |= row.status_code == 2;
                ids.insert(row.span_id.clone());
                if row.parent_span_id.iter().any(|&byte| byte != 0) {
                    parents.push(row.parent_span_id.clone());
                } else if root.is_none() {
                    root = Some(chunk * CHUNK_ROWS + at);
                }
            }
        }
        let root = match root {
            Some(at) => {
                let columns = [segment::NAME, segment::RESOURCE];
                let rows = self.load(&found[at..=at], &columns)?;
                let stored = rows.first().ok_or_else(|| corrupt("row number"))?;
                let attributes = decode_attributes(&stored.resource)?;
                let service =
                    attributes
                        .into_iter()
                        .find_map(|kv| match (kv.key.as_str(), kv.value) {
                            ("service.name", Some(AnyValue::String(service))) => Some(service),
                            _ => None,
                        });
                Some(TraceRoot {
                    service,
                    name: codec::text(&stored.row.name)?.to_owned(),
                })
            }
            None => None,
        };
        Ok(Some(TraceSummary {
            trace_id: trace_id.to_vec(),
            start_unix_nano: start,
            duration_nanos: last.saturating_sub(start),
            span_count: found.len() as u64,
            error,
            incomplete: root.is_none() || parents.iter().any(|parent| !ids.contains(parent)),
            root,
        }))
    }

    /// Whether a span at or above `cursor` matches, so an earlier page handled the trace.
    fn handled_above(
        &mut self,
        scan: &mut Scan,
        found: &[Found],
        cursor: Position,
    ) -> Result<bool, Error> {
        let above = &found[found.partition_point(|span| span.position < cursor)..];
        let columns = scan.columns();
        for spans in above.chunks(CHUNK_ROWS) {
            for row in self.load(spans, &columns)? {
                if scan.matches(&row)? {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
}

fn empty_page() -> TracePage {
    TracePage {
        traces: Vec::new(),
        cursors: Vec::new(),
        next: None,
    }
}

/// A cancelled read has no one to answer, so it answers with nothing.
pub(crate) fn search(
    store: &ParquetTraceStore,
    query: &TraceQuery,
    limit: usize,
    after: Option<Cursor>,
    cancelled: &dyn Fn() -> bool,
) -> Result<TracePage, Error> {
    match searched(store, query, limit, after, cancelled) {
        Err(Error::Cancelled) => Ok(empty_page()),
        result => result,
    }
}

fn searched(
    store: &ParquetTraceStore,
    query: &TraceQuery,
    limit: usize,
    after: Option<Cursor>,
    cancelled: &dyn Fn() -> bool,
) -> Result<TracePage, Error> {
    let mut page = empty_page();
    let Some((start, last)) = window(query.start_unix_nano..query.end_unix_nano) else {
        return Ok(page);
    };
    // A cursor past the range is from another one.
    let after = after
        .filter(|cursor| cursor.time_unix_nano <= last)
        .map(|cursor| (cursor.time_unix_nano, cursor.sequence));
    let top = match after {
        Some(after) => match before(after) {
            Some(top) => top,
            None => return Ok(page),
        },
        None => (last, u64::MAX),
    };
    let snapshot = Snapshot::take(store)?;
    let check = watch(snapshot.deadline, cancelled);
    let budget = snapshot.limits.examined_bytes;
    let scan = Scan {
        query: query.clone(),
        window: (start, last),
        services: Cache::default(),
    };
    let mut walk = Walk::over(scan, snapshot.days(start, top)?, start, top);
    let mut spans = Spans::new(snapshot, &check);
    let mut seen = HashSet::new();
    while let Some(next) = walk.peek(&check)? {
        match next {
            Next::Unread(position) => {
                // Only below `top` does resuming make progress.
                if walk.examined + spans.examined >= budget && position < top {
                    page.next = Some(resume(position));
                    break;
                }
                walk.read(usize::MAX)?;
            }
            Next::Row => {
                check()?;
                let Some(row) = walk.pop() else { break };
                let trace_id = row.row.trace_id.clone();
                if !seen.insert(trace_id.clone()) {
                    continue;
                }
                let found = spans.of(&trace_id)?;
                let handled = match after {
                    Some(cursor) => spans.handled_above(&mut walk.filter, &found, cursor)?,
                    None => false,
                };
                let (time_unix_nano, sequence) = row.position();
                let here = Cursor {
                    time_unix_nano,
                    sequence,
                };
                if !handled
                    && let Some(summary) = spans.summary(&trace_id, &found)?
                    && (!query.errors_only || summary.error)
                {
                    if page.traces.len() == limit {
                        page.next = page.cursors.last().copied();
                        break;
                    }
                    page.traces.push(summary);
                    page.cursors.push(here);
                }
                if walk.examined + spans.examined >= budget {
                    page.next = Some(here);
                    break;
                }
            }
        }
    }
    Ok(page)
}

/// The trace with its summary and its earliest spans, `None` when no span has the id.
pub(crate) fn lookup(
    store: &ParquetTraceStore,
    trace_id: &[u8],
    cancelled: &dyn Fn() -> bool,
) -> Result<Option<Trace>, Error> {
    match looked_up(store, trace_id, cancelled) {
        Err(Error::Cancelled) => Ok(None),
        result => result,
    }
}

fn looked_up(
    store: &ParquetTraceStore,
    trace_id: &[u8],
    cancelled: &dyn Fn() -> bool,
) -> Result<Option<Trace>, Error> {
    let snapshot = Snapshot::take(store)?;
    let check = watch(snapshot.deadline, cancelled);
    let limits = snapshot.limits;
    let mut spans = Spans::new(snapshot, &check);
    let found = spans.of(trace_id)?;
    let Some(summary) = spans.summary(trace_id, &found)? else {
        return Ok(None);
    };
    let mut resources: Cache<Arc<[KeyValue]>> = Cache::default();
    let mut kept = Vec::new();
    let mut bytes = 0;
    'spans: for batch in found.chunks(LOOKUP_ROWS) {
        for stored in spans.load(batch, &segment::ALL_COLUMNS)? {
            let size = stored.size();
            if !kept.is_empty()
                && (kept.len() == limits.max_spans || bytes + size > limits.kept_bytes)
            {
                break 'spans;
            }
            bytes += size;
            let resource = resources.get(&stored.resource, || {
                Ok(decode_attributes(&stored.resource)?.into())
            })?;
            kept.push(codec::span(&stored, Arc::clone(&resource))?);
        }
    }
    Ok(Some(Trace {
        summary,
        spans: kept,
    }))
}

#[cfg(test)]
mod tests {
    use tinyobserve_telemetry::Span;

    use super::*;
    use crate::tests::temp_dir;

    fn span(trace: u8, start: u64, bytes: usize) -> Span {
        Span {
            trace_id: vec![trace; 16],
            span_id: vec![1; 8],
            parent_span_id: vec![],
            trace_state: String::new(),
            flags: 0,
            name: "op".into(),
            kind: 0,
            start_time_unix_nano: start,
            end_time_unix_nano: start,
            attributes: vec![KeyValue {
                key: "k".into(),
                value: Some(AnyValue::String("x".repeat(bytes))),
            }],
            events: vec![],
            links: vec![],
            status_code: 0,
            status_message: String::new(),
            resource_attributes: Vec::new().into(),
            scope_name: "".into(),
            scope_version: "".into(),
        }
    }

    #[test]
    fn a_read_keeps_a_bounded_size_of_chunks_and_counts_what_it_decodes() {
        let dir = temp_dir("traces_cache");
        let store = ParquetTraceStore::open(&dir.0).unwrap();
        // Three chunks of 3 MB of attributes, then one that is larger than the cache.
        let small = (0..3072).map(|n| span(1, n, 3000));
        let large = (3072..4096).map(|n| span(1, n, 9000));
        store.append(small.chain(large).collect()).unwrap();
        store.flush().unwrap();
        let check = || Ok(());
        let mut spans = Spans::new(Snapshot::take(&store).unwrap(), &check);
        let found = spans.of(&[1; 16]).unwrap();
        for batch in found.chunks(LOOKUP_ROWS) {
            let rows = spans.load(batch, &[segment::ATTRIBUTES]).unwrap();
            assert!(rows.iter().all(|row| row.row.attributes.len() > 3000));
            assert!(spans.cached_bytes <= CHUNK_CACHE_BYTES);
            let held: usize = spans.chunks.values().map(|v| v.len_bytes()).sum();
            assert_eq!(held, spans.cached_bytes);
        }
        assert!(spans.examined > 3 * 3_000_000 + 9_000_000);
    }

    #[test]
    fn a_lookup_loads_the_page_index_only_of_the_files_with_the_trace() {
        let dir = temp_dir("traces_probe");
        let store = ParquetTraceStore::open(&dir.0).unwrap();
        for trace in [1, 2, 3] {
            store
                .append(vec![span(trace, u64::from(trace), 1)])
                .unwrap();
            store.flush().unwrap();
        }
        let check = || Ok(());
        let mut spans = Spans::new(Snapshot::take(&store).unwrap(), &check);
        assert_eq!(spans.of(&[2; 16]).unwrap().len(), 1);
        let loaded: Vec<bool> = spans.tables.iter().map(|t| t.reader.is_some()).collect();
        assert_eq!(loaded, [false, true, false]);
    }

    #[test]
    fn a_filter_reads_only_its_column_at_the_rows_left() {
        let dir = temp_dir("traces_columns");
        let store = ParquetTraceStore::open(&dir.0).unwrap();
        store
            .append((0..1000).map(|n| span(1, n, 1000)).collect())
            .unwrap();
        store.flush().unwrap();
        let examined = |min_duration_nanos, operation: &str| {
            let scan = Scan {
                query: TraceQuery {
                    start_unix_nano: 0,
                    end_unix_nano: 1000,
                    service: None,
                    operation: Some(operation.into()),
                    min_duration_nanos,
                    attributes: vec![("k".into(), AnyValue::Bool(true))],
                    errors_only: false,
                },
                window: (0, 999),
                services: Cache::default(),
            };
            let top = (999, u64::MAX);
            let days = Snapshot::take(&store).unwrap().days(0, top).unwrap();
            let mut walk = Walk::over(scan, days, 0, top);
            while walk.peek(&|| Ok(())).unwrap().is_some() {
                walk.read(usize::MAX).unwrap();
            }
            walk.examined
        };
        // Names and attributes of rows the duration has dropped stay unread.
        assert!(examined(Some(1), "op") < examined(None, "other"));
        assert!(examined(None, "other") < 100_000);
        assert!(examined(None, "op") > 1_000_000);
    }
}
