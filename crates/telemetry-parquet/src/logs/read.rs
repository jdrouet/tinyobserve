//! Queries over the day file, segments and buffer of each day, newest first by
//! (time, sequence). Results match the `SQLite` adapter's.

use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::sync::Arc;

use parquet::data_type::{ByteArrayType, Int32Type, Int64Type};
use parquet::file::reader::{FileReader, RowGroupReader, SerializedFileReader};
use parquet::file::statistics::Statistics;
use tinyobserve_telemetry::{
    AnyValue, Cursor, FilterCounter, FilterCounts, KeyValue, LogCount, LogCountQuery, LogCounter,
    Page, Query, Signal, day_name,
};

use super::Limits;
use super::codec::{self, Buffered};
use super::segment::{self, ALL_COLUMNS, CHUNK_ROWS, Columns, column, corrupt, required};
use crate::wire::decode_attributes;
use crate::{Check, Error, NANOS_PER_DAY, ParquetLogStore, watch, window};

/// Encoded bytes of the decoded resources a read keeps, so that a resource per record does not
/// fill the memory.
const CACHED_BYTES: usize = 4 << 20;
/// What an entry counts for besides its encoding.
const ENTRY_BYTES: usize = 256;

/// `(time, sequence)`.
type Position = (u64, u64);

/// The greatest position before `(time, sequence)`.
fn before((time, sequence): Position) -> Option<Position> {
    match sequence.checked_sub(1) {
        Some(sequence) => Some((time, sequence)),
        None => Some((time.checked_sub(1)?, u64::MAX)),
    }
}

/// The cursor that resumes with `position` included.
fn resume((time_unix_nano, sequence): Position) -> Cursor {
    Cursor {
        time_unix_nano,
        sequence: sequence.saturating_add(1),
    }
}

/// What a resource says of the filters.
struct Resource {
    attributes: Arc<[KeyValue]>,
    service: bool,
    /// The attribute filters that the record itself has to satisfy.
    unmet: Vec<usize>,
}

fn has(attributes: &[KeyValue], (key, value): &(String, AnyValue)) -> bool {
    attributes
        .iter()
        .any(|kv| kv.key == *key && kv.value.as_ref() == Some(value))
}

/// The filters of a query, column by column, as `Query::matches` applies them.
struct Filter {
    min_severity: Option<i32>,
    service: Option<(String, AnyValue)>,
    attributes: Vec<(String, AnyValue)>,
    /// Lowercase.
    text: Option<String>,
    /// Decoded resources, by their encoding.
    resources: HashMap<Vec<u8>, Arc<Resource>>,
    cached_bytes: usize,
    scratch: Vec<u8>,
}

impl Filter {
    fn new(query: &Query) -> Self {
        Self {
            min_severity: query.min_severity_number,
            service: query
                .service
                .clone()
                .map(|name| ("service.name".into(), AnyValue::String(name))),
            attributes: query.attributes.clone(),
            text: query.text.as_deref().map(str::to_lowercase),
            resources: HashMap::new(),
            cached_bytes: 0,
            scratch: Vec::new(),
        }
    }

    fn severity(&self, number: i32) -> bool {
        self.min_severity
            .is_none_or(|min| number != 0 && number >= min)
    }

    fn resource(&mut self, encoded: &[u8]) -> Result<Arc<Resource>, Error> {
        if let Some(found) = self.resources.get(encoded) {
            return Ok(Arc::clone(found));
        }
        let attributes: Arc<[KeyValue]> = decode_attributes(encoded)?.into();
        let resource = Arc::new(Resource {
            service: self
                .service
                .as_ref()
                .is_none_or(|wanted| has(&attributes, wanted)),
            unmet: (0..self.attributes.len())
                .filter(|&i| !has(&attributes, &self.attributes[i]))
                .collect(),
            attributes,
        });
        self.cached_bytes += encoded.len() + ENTRY_BYTES;
        if self.cached_bytes > CACHED_BYTES {
            self.resources.clear();
            self.cached_bytes = encoded.len() + ENTRY_BYTES;
        }
        self.resources
            .insert(encoded.to_vec(), Arc::clone(&resource));
        Ok(resource)
    }

    fn body(&mut self, body: Option<&[u8]>) -> Result<bool, Error> {
        let Some(needle) = &self.text else {
            return Ok(true);
        };
        let Some(body) = body else {
            return Ok(false);
        };
        let utf8 = |bytes| std::str::from_utf8(bytes).map_err(|_| corrupt("text is not UTF-8"));
        // Some non-ASCII characters lowercase to ASCII ones, so only ASCII bodies go this way.
        if body.is_ascii() {
            self.scratch.clear();
            self.scratch.extend_from_slice(body);
            self.scratch.make_ascii_lowercase();
            return Ok(utf8(&self.scratch)?.contains(needle.as_str()));
        }
        Ok(utf8(body)?.to_lowercase().contains(needle.as_str()))
    }

    fn record_attributes(&self, encoded: &[u8], unmet: &[usize]) -> Result<bool, Error> {
        if unmet.is_empty() {
            return Ok(true);
        }
        let attributes = decode_attributes(encoded)?;
        Ok(unmet.iter().all(|&i| has(&attributes, &self.attributes[i])))
    }

    fn matches(&mut self, stored: &Buffered) -> Result<bool, Error> {
        if !self.severity(stored.row.severity_number) {
            return Ok(false);
        }
        let resource = self.resource(&stored.resource)?;
        Ok(resource.service
            && self.body(stored.row.body.as_deref())?
            && self.record_attributes(&stored.row.attributes, &resource.unmet)?)
    }

    /// The `rows` that pass the filters, each filter reading only its column at the rows left.
    fn pick(
        &mut self,
        group: &dyn RowGroupReader,
        mut rows: Vec<usize>,
        examined: &mut usize,
    ) -> Result<Vec<usize>, Error> {
        if self.min_severity.is_some() && !rows.is_empty() {
            let numbers = required::<Int32Type>(group, segment::SEVERITY, &rows)?;
            *examined += rows.len() * 4;
            let mut numbers = numbers.into_iter();
            rows.retain(|_| numbers.next().is_some_and(|number| self.severity(number)));
        }
        // What is left of the attribute filters for each row.
        let mut unmet = Vec::new();
        if (self.service.is_some() || !self.attributes.is_empty()) && !rows.is_empty() {
            let resources = required::<ByteArrayType>(group, segment::RESOURCE, &rows)?;
            let mut kept = Vec::new();
            for (row, encoded) in rows.into_iter().zip(resources) {
                *examined += encoded.len();
                let resource = self.resource(encoded.data())?;
                if resource.service {
                    kept.push(row);
                    unmet.push(resource);
                }
            }
            rows = kept;
        }
        if self.text.is_some() && !rows.is_empty() {
            let bodies = column::<ByteArrayType>(group, segment::BODY, &rows)?;
            let mut kept = Vec::new();
            let mut left = Vec::new();
            for (at, (row, body)) in rows.into_iter().zip(bodies).enumerate() {
                *examined += body.as_ref().map_or(0, parquet::data_type::ByteArray::len);
                if self.body(body.as_ref().map(parquet::data_type::ByteArray::data))? {
                    kept.push(row);
                    left.extend(unmet.get(at).cloned());
                }
            }
            rows = kept;
            unmet = left;
        }
        if unmet.iter().any(|resource| !resource.unmet.is_empty()) {
            let attributes = required::<ByteArrayType>(group, segment::ATTRIBUTES, &rows)?;
            let mut kept = Vec::new();
            for ((row, encoded), resource) in rows.into_iter().zip(attributes).zip(unmet) {
                *examined += encoded.len();
                if self.record_attributes(encoded.data(), &resource.unmet)? {
                    kept.push(row);
                }
            }
            rows = kept;
        }
        Ok(rows)
    }
}

/// A day file or segment, read backwards from where the query starts.
struct Lazy {
    /// Until the read reaches the file.
    file: Option<File>,
    reader: Option<SerializedFileReader<File>>,
    /// Matching rows of the last chunk, ascending.
    ready: Vec<Buffered>,
    /// No unread row is above this. `None` once nothing is left to read.
    bound: Option<Position>,
    /// Row groups not yet started.
    groups: usize,
    /// The group being read, and how many of its first rows are unread.
    group: Option<(usize, usize)>,
}

/// The buffered rows of a day, filtered as the read reaches them.
struct Pending {
    /// Ascending.
    unread: Vec<Buffered>,
    /// Matching rows of the last read, ascending.
    ready: Vec<Buffered>,
}

enum Source {
    Buffer(Pending),
    File(Lazy),
}

/// What comes next in search order.
pub(crate) enum Next {
    /// A matching row, at `pop`.
    Row,
    /// Rows at or below this position are unread, `read` reads some.
    Unread(Position),
}

impl Source {
    fn next(&self) -> Option<(Position, bool)> {
        match self {
            Self::Buffer(buffer) => match buffer.ready.last() {
                Some(row) => Some((row.position(), true)),
                None => buffer.unread.last().map(|row| (row.position(), false)),
            },
            Self::File(file) => match file.ready.last() {
                Some(row) => Some((row.position(), true)),
                None => file.bound.map(|bound| (bound, false)),
            },
        }
    }
}

/// What a day held when the query started.
#[derive(Default)]
struct DayData {
    /// Open handles outlive a later merge or removal.
    files: Vec<File>,
    rows: Vec<Buffered>,
}

/// A read over a snapshot of the store.
pub(crate) struct Walk {
    filter: Filter,
    columns: Columns,
    start: u64,
    top: Position,
    /// Ascending, so that the newest is taken first.
    days: Vec<(u64, DayData)>,
    /// Those of one day: days do not overlap, their files and buffer do.
    sources: Vec<Source>,
    /// The source `peek` chose.
    chosen: usize,
    /// Bytes read: columns of files, and buffered records.
    pub(crate) examined: usize,
}

impl Walk {
    /// Every row of `query` at or below `top`, taken under one lock so a flush is seen entirely
    /// or not at all.
    pub(crate) fn new(
        store: &ParquetLogStore,
        query: &Query,
        columns: Columns,
        start: u64,
        top: Position,
    ) -> Result<Self, Error> {
        let mut days: BTreeMap<u64, DayData> = BTreeMap::new();
        if start <= top.0 {
            let range = start / NANOS_PER_DAY..=top.0 / NANOS_PER_DAY;
            let (first, last) = (day_name(*range.start()), day_name(*range.end()));
            let inner = store
                .inner
                .lock()
                .map_err(|_| Error::Refused(Signal::Logs))?;
            for (day, _, path) in inner.parquet_files(&first, &last)? {
                let day = crate::day_index(&day).ok_or_else(|| corrupt("day name"))?;
                days.entry(day).or_default().files.push(File::open(path)?);
            }
            for (name, state) in inner.days.range(first..=last) {
                let rows: Vec<Buffered> = state
                    .buffer
                    .rows
                    .iter()
                    .filter(|row| row.row.time >= start && row.position() <= top)
                    .cloned()
                    .collect();
                if !rows.is_empty() {
                    let day = crate::day_index(name).ok_or_else(|| corrupt("day name"))?;
                    days.entry(day).or_default().rows = rows;
                }
            }
        }
        Ok(Self {
            filter: Filter::new(query),
            columns,
            start,
            top,
            days: days.into_iter().collect(),
            sources: Vec::new(),
            chosen: 0,
            examined: 0,
        })
    }

    pub(crate) fn peek(&mut self, check: Check<'_>) -> Result<Option<Next>, Error> {
        check()?;
        loop {
            let mut best: Option<((Position, bool), usize)> = None;
            for (index, source) in self.sources.iter().enumerate() {
                let Some((position, row)) = source.next() else {
                    continue;
                };
                // At the same position, reading comes first.
                let key = (position, !row);
                if best.is_none_or(|(best, _)| key > best) {
                    best = Some((key, index));
                }
            }
            if let Some(((position, unread), index)) = best {
                self.chosen = index;
                return Ok(Some(if unread {
                    Next::Unread(position)
                } else {
                    Next::Row
                }));
            }
            let Some((day, data)) = self.days.pop() else {
                return Ok(None);
            };
            self.sources = self.open_day(day, data);
        }
    }

    fn open_day(&self, day: u64, mut data: DayData) -> Vec<Source> {
        let end = (day + 1).saturating_mul(NANOS_PER_DAY) - 1;
        let bound = self.top.min((end, u64::MAX));
        let mut sources: Vec<Source> = data
            .files
            .into_iter()
            .map(|file| {
                Source::File(Lazy {
                    file: Some(file),
                    reader: None,
                    ready: Vec::new(),
                    bound: Some(bound),
                    groups: 0,
                    group: None,
                })
            })
            .collect();
        data.rows.sort_unstable_by_key(Buffered::position);
        sources.push(Source::Buffer(Pending {
            unread: data.rows,
            ready: Vec::new(),
        }));
        sources
    }

    /// The row `peek` announced.
    pub(crate) fn pop(&mut self) -> Option<Buffered> {
        match &mut self.sources[self.chosen] {
            Source::Buffer(buffer) => buffer.ready.pop(),
            Source::File(file) => file.ready.pop(),
        }
    }

    /// Reads towards the position `peek` announced: a footer, or at most one chunk. At most
    /// `need` matching rows are kept, the rest stays unread.
    pub(crate) fn read(&mut self, need: usize) -> Result<(), Error> {
        let source = match &mut self.sources[self.chosen] {
            Source::File(source) => source,
            Source::Buffer(buffer) => {
                for _ in 0..CHUNK_ROWS {
                    if buffer.ready.len() >= need {
                        break;
                    }
                    let Some(row) = buffer.unread.pop() else {
                        break;
                    };
                    self.examined += row.size();
                    if self.filter.matches(&row)? {
                        buffer.ready.push(row);
                    }
                }
                buffer.ready.reverse();
                return Ok(());
            }
        };
        if let Some(file) = source.file.take() {
            let reader = segment::open(file)?;
            source.groups = reader.num_row_groups();
            source.reader = Some(reader);
            next_group(source, self.start)?;
            return Ok(());
        }
        let (Some(reader), Some((index, end))) = (&source.reader, source.group) else {
            source.bound = None;
            return Ok(());
        };
        let handle = reader.get_row_group(index)?;
        let group = handle.as_ref();
        let from = end.saturating_sub(CHUNK_ROWS);
        let all: Vec<usize> = (from..end).collect();
        let times = required::<Int64Type>(group, segment::TIME, &all)?;
        let sequences = required::<Int64Type>(group, segment::SEQUENCE, &all)?;
        self.examined += all.len() * 16;
        let position = |row: usize| {
            (
                times[row - from].cast_unsigned(),
                sequences[row - from].cast_unsigned(),
            )
        };
        let mut picked: Vec<usize> = all
            .iter()
            .copied()
            .filter(|&row| position(row).0 >= self.start && position(row) <= self.top)
            .collect();
        picked = self.filter.pick(group, picked, &mut self.examined)?;
        let skipped = picked.len().saturating_sub(need);
        picked.drain(..skipped);
        // Rows before the oldest one kept are read again if the search gets to them.
        let read_to = if skipped > 0 { picked[0] } else { from };
        let (rows, examined) = segment::rows(group, &picked, self.columns)?;
        self.examined += examined;
        drop(handle);
        source.ready = rows;
        let oldest = position(read_to);
        source.group = Some((index, read_to));
        if oldest.0 < self.start {
            source.bound = None;
        } else {
            source.bound = before(oldest);
            if read_to == 0 {
                next_group(source, self.start)?;
            }
        }
        Ok(())
    }

    fn attributes(&mut self, row: &Buffered) -> Result<Arc<[KeyValue]>, Error> {
        Ok(Arc::clone(&self.filter.resource(&row.resource)?.attributes))
    }
}

/// Starts the newest row group not yet read that may hold a row in range.
fn next_group(source: &mut Lazy, start: u64) -> Result<(), Error> {
    let (Some(reader), Some(bound)) = (&source.reader, source.bound) else {
        return Ok(());
    };
    while source.groups > 0 {
        source.groups -= 1;
        let group = reader.metadata().row_group(source.groups);
        let range = |column| match group.column(column).statistics() {
            Some(Statistics::Int64(values)) => values.min_opt().zip(values.max_opt()),
            _ => None,
        };
        let (Some((&min, &max)), Some((&first, _))) =
            (range(segment::TIME), range(segment::SEQUENCE))
        else {
            return Err(corrupt("time or sequence statistics"));
        };
        // Rows of one time are in sequence order, and a page can end among many of them.
        let oldest = (
            min.cast_unsigned(),
            if min == max { first.cast_unsigned() } else { 0 },
        );
        if oldest > bound {
            continue;
        }
        if max.cast_unsigned() < start {
            break;
        }
        let rows = usize::try_from(group.num_rows()).map_err(|_| corrupt("row number"))?;
        source.group = Some((source.groups, rows));
        source.bound = Some(bound.min((max.cast_unsigned(), u64::MAX)));
        return Ok(());
    }
    source.bound = None;
    Ok(())
}

fn limits(store: &ParquetLogStore) -> Result<(std::time::Duration, Limits), Error> {
    let inner = store
        .inner
        .lock()
        .map_err(|_| Error::Refused(Signal::Logs))?;
    let limits = Limits {
        kept_bytes: inner.limits.kept_bytes,
        examined_bytes: inner.limits.examined_bytes,
    };
    Ok((inner.deadline, limits))
}

/// A cancelled read has no one to answer, so it answers with nothing.
fn unless_cancelled<T: Default>(result: Result<T, Error>) -> Result<T, Error> {
    match result {
        Err(Error::Cancelled) => Ok(T::default()),
        result => result,
    }
}

pub(crate) fn scan(
    store: &ParquetLogStore,
    query: &Query,
    limit: usize,
    after: Option<Cursor>,
    cancelled: &dyn Fn() -> bool,
) -> Result<Page, Error> {
    match searched(store, query, limit, after, cancelled) {
        Err(Error::Cancelled) => Ok(Page {
            records: Vec::new(),
            cursors: Vec::new(),
            next: None,
        }),
        result => result,
    }
}

fn searched(
    store: &ParquetLogStore,
    query: &Query,
    limit: usize,
    after: Option<Cursor>,
    cancelled: &dyn Fn() -> bool,
) -> Result<Page, Error> {
    let mut page = Page {
        records: Vec::new(),
        cursors: Vec::new(),
        next: None,
    };
    let Some((start, last)) = window(query.start_unix_nano..query.end_unix_nano) else {
        return Ok(page);
    };
    let top = match after {
        Some(after) => match before((after.time_unix_nano, after.sequence)) {
            Some(top) => top.min((last, u64::MAX)),
            None => return Ok(page),
        },
        None => (last, u64::MAX),
    };
    let (deadline, limits) = limits(store)?;
    let check = watch(deadline, cancelled);
    let mut walk = Walk::new(store, query, ALL_COLUMNS, start, top)?;
    let mut kept = 0;
    while let Some(next) = walk.peek(&check)? {
        match next {
            Next::Unread(position) => {
                // Only below `top` does resuming make progress.
                if walk.examined >= limits.examined_bytes && position < top {
                    page.next = Some(resume(position));
                    break;
                }
                walk.read(limit.saturating_add(1) - page.records.len())?;
            }
            Next::Row => {
                if page.records.len() == limit {
                    page.next = page.cursors.last().copied();
                    break;
                }
                let Some(row) = walk.pop() else { break };
                let (time_unix_nano, sequence) = row.position();
                let cursor = Cursor {
                    time_unix_nano,
                    sequence,
                };
                let resource = walk.attributes(&row)?;
                page.records.push(codec::record(&row, resource)?);
                page.cursors.push(cursor);
                kept += row.size();
                if kept >= limits.kept_bytes {
                    page.next = Some(cursor);
                    break;
                }
            }
        }
    }
    Ok(page)
}

pub(crate) fn count(
    store: &ParquetLogStore,
    query: &LogCountQuery,
    cancelled: &dyn Fn() -> bool,
) -> Result<Vec<LogCount>, Error> {
    unless_cancelled(counted(store, query, cancelled))
}

fn counted(
    store: &ParquetLogStore,
    query: &LogCountQuery,
    cancelled: &dyn Fn() -> bool,
) -> Result<Vec<LogCount>, Error> {
    let mut counter = LogCounter::new(query.clone());
    let filter = &query.query;
    let Some((start, last)) = window(filter.start_unix_nano..filter.end_unix_nano) else {
        return Ok(counter.finish());
    };
    let (deadline, _) = limits(store)?;
    let check = watch(deadline, cancelled);
    let columns = Columns {
        body: filter.text.is_some(),
        attributes: !filter.attributes.is_empty() || !query.by.is_empty(),
        rest: false,
    };
    let mut walk = Walk::new(store, filter, columns, start, (last, u64::MAX))?;
    while let Some(next) = walk.peek(&check)? {
        match next {
            Next::Unread(_) => walk.read(usize::MAX)?,
            Next::Row => {
                let Some(row) = walk.pop() else { break };
                let resource = walk.attributes(&row)?;
                counter.record(&codec::record(&row, resource)?)?;
            }
        }
    }
    Ok(counter.finish())
}

pub(crate) fn count_filters(
    store: &ParquetLogStore,
    query: &Query,
    cancelled: &dyn Fn() -> bool,
) -> Result<FilterCounts, Error> {
    unless_cancelled(filter_counted(store, query, cancelled))
}

fn filter_counted(
    store: &ParquetLogStore,
    query: &Query,
    cancelled: &dyn Fn() -> bool,
) -> Result<FilterCounts, Error> {
    let Some((start, last)) = window(query.start_unix_nano..query.end_unix_nano) else {
        return Ok(FilterCounts::default());
    };
    let (deadline, limits) = limits(store)?;
    let check = watch(deadline, cancelled);
    let columns = Columns {
        body: query.text.is_some(),
        attributes: !query.attributes.is_empty(),
        rest: false,
    };
    // The counter applies the filters itself, and has to see every row of the range.
    let every = Query {
        service: None,
        min_severity_number: None,
        attributes: Vec::new(),
        text: None,
        ..query.clone()
    };
    let mut counter = FilterCounter::new(query.clone());
    let mut walk = Walk::new(store, &every, columns, start, (last, u64::MAX))?;
    while let Some(next) = walk.peek(&check)? {
        match next {
            Next::Unread(_) if walk.examined >= limits.examined_bytes => {
                return Ok(counter.finish(true));
            }
            Next::Unread(_) => walk.read(usize::MAX)?,
            Next::Row => {
                let Some(row) = walk.pop() else { break };
                let resource = walk.attributes(&row)?;
                counter.record(&codec::record(&row, resource)?);
            }
        }
    }
    Ok(counter.finish(false))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_read_keeps_a_bounded_size_of_resources() {
        let mut filter = Filter::new(&Query {
            start_unix_nano: 0,
            end_unix_nano: 1,
            service: None,
            min_severity_number: None,
            attributes: Vec::new(),
            text: None,
        });
        let mut most = 0;
        for id in 0..40 {
            let value = Some(AnyValue::String(format!("{id}{}", "x".repeat(500_000))));
            let encoded = codec::encode_attributes(&[KeyValue {
                key: "id".into(),
                value: value.clone(),
            }]);
            assert_eq!(
                filter.resource(&encoded).unwrap().attributes[0].value,
                value
            );
            let kept: usize = filter.resources.keys().map(Vec::len).sum();
            assert!(kept <= CACHED_BYTES);
            most = most.max(filter.resources.len());
        }
        assert_eq!(most, 8);
    }
}
