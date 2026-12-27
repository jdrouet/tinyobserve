//! Queries over `D.parquet`, the segments and the buffer of each day, in that arrival order.
//! Results match the `SQLite` adapter's.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::fs::File;
use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use parquet::column::reader::{ColumnReaderImpl, get_typed_column_reader};
use parquet::data_type::{ByteArray, ByteArrayType, DataType, DoubleType, Int32Type, Int64Type};
use parquet::file::page_index::column_index::ColumnIndexMetaData;
use parquet::file::reader::{FileReader, SerializedFileReader};
use parquet::file::serialized_reader::ReadOptionsBuilder;
use prost::Message;
use prost::bytes::Bytes;
use tinyobserve_telemetry::{
    Aggregator, DEFAULT_METRIC_LIMITS, MAX_TAG_VALUES, MetricKind, MetricName, MetricNameKind,
    MetricQuery, MetricResult, MetricTags, Point, PointValue, QueryError, Signal, Tag, TagKind,
    TagValue, day_name,
};

use super::codec::{self, BoundsList, Row, Series, SeriesName, Value};
use super::corrupt;
use super::segment::{self, BOUNDS_KEY};
use crate::wire::{KeyValueList, WireAnyValue, any_from_wire, decode_attributes};
use crate::{Check, Error, NANOS_PER_DAY, ParquetMetricStore, footer, watch, window};

pub(crate) const MAX_ROWS: usize = 2_000_000;
const BASELINE_DAYS: u64 = 1;
const TIME_COLUMN: usize = 1;
/// Rows decoded at once. It keeps every buffer of rows under 128 KiB, above which musl maps and
/// unmaps memory for each one.
const CHUNK_ROWS: usize = 512;
/// Rows decoded first when reading backwards: a baseline is most often the last row.
const FIRST_BACKWARD_ROWS: usize = 8;

/// What one day held when the query started.
struct DayData {
    day: String,
    /// In arrival order. Open handles outlive a later removal.
    files: Vec<File>,
    /// Buffered Series and their rows, each ascending by time then arrival.
    buffer: BTreeMap<i64, (Arc<Series>, Vec<Row>)>,
}

/// One copy of each Series, shared by every file that holds it.
pub(crate) type SharedSeries = BTreeMap<i64, Series>;

impl DayData {
    fn open(
        &mut self,
        name: Option<&str>,
        series: &mut SharedSeries,
        check: Check<'_>,
    ) -> Result<Vec<SegmentFile>, Error> {
        std::mem::take(&mut self.files)
            .into_iter()
            .map(|file| {
                check()?;
                SegmentFile::open(file, name, series)
            })
            .collect()
    }
}

/// Lists the files and copies the buffer under one lock, so a flush is seen entirely or not at
/// all. `rows` selects the buffered times to copy; `None` copies Series only.
fn snapshot(
    store: &ParquetMetricStore,
    first_day: u64,
    last_day: u64,
    name: Option<&str>,
    rows: Option<(u64, u64)>,
) -> Result<Vec<DayData>, Error> {
    let (first, last) = (day_name(first_day), day_name(last_day));
    let mut days: BTreeMap<String, DayData> = BTreeMap::new();
    let entry = |days: &mut BTreeMap<String, DayData>, day: &str| {
        days.entry(day.to_string()).or_insert_with(|| DayData {
            day: day.to_string(),
            files: Vec::new(),
            buffer: BTreeMap::new(),
        });
    };
    {
        let inner = store
            .inner
            .lock()
            .map_err(|_| Error::Refused(Signal::Metrics))?;
        for (day, _, path) in inner.parquet_files(&first, &last)? {
            entry(&mut days, &day);
            if let Some(data) = days.get_mut(&day) {
                data.files.push(File::open(path)?);
            }
        }
        for (day, state) in inner.days.range(first.clone()..=last.clone()) {
            entry(&mut days, day);
            let Some(data) = days.get_mut(day) else {
                continue;
            };
            for series in state.buffer.series.values() {
                if name.is_none_or(|name| series.name == name) {
                    data.buffer
                        .insert(series.id, (Arc::clone(series), Vec::new()));
                }
            }
            let Some((start, last)) = rows else {
                continue;
            };
            for row in &state.buffer.rows {
                if (start..=last).contains(&row.time)
                    && let Some((_, rows)) = data.buffer.get_mut(&row.series)
                {
                    rows.push(row.clone());
                }
            }
        }
    }
    let mut days: Vec<DayData> = days.into_values().collect();
    for day in &mut days {
        for (_, rows) in day.buffer.values_mut() {
            rows.sort_by_key(|row| row.time);
        }
    }
    Ok(days)
}

/// A column reader and the row of its row group it is at.
type Slot<T> = Option<(ColumnReaderImpl<T>, usize)>;

/// The readers of one row group. They only move forward, so reading backwards reopens them.
#[derive(Default)]
struct Columns {
    time: Slot<Int64Type>,
    start_time: Slot<Int64Type>,
    flags: Slot<Int32Type>,
    bounds: Slot<Int32Type>,
    int_value: Slot<Int64Type>,
    double_value: Slot<DoubleType>,
    blob: Slot<ByteArrayType>,
}

/// The `len` rows from row `from`, `None` for a null.
fn read_column<T: DataType>(
    slot: &mut Slot<T>,
    file: &SerializedFileReader<File>,
    group: usize,
    column: usize,
    from: usize,
    len: usize,
) -> Result<Vec<Option<T::T>>, Error> {
    if slot.as_ref().is_none_or(|(_, at)| *at > from) {
        let reader = file.get_row_group(group)?.get_column_reader(column)?;
        *slot = Some((get_typed_column_reader::<T>(reader), 0));
    }
    let Some((reader, at)) = slot else {
        return Err(corrupt("missing column reader"));
    };
    let skipped = reader.skip_records(from - *at)?;
    if skipped != from - *at {
        return Err(corrupt("column shorter than its row group"));
    }
    let nullable = file
        .metadata()
        .row_group(group)
        .column(column)
        .column_descr()
        .max_def_level()
        > 0;
    let mut values = Vec::with_capacity(len);
    let mut levels = Vec::with_capacity(if nullable { len } else { 0 });
    let mut read = 0;
    while read < len {
        let levels = nullable.then_some(&mut levels);
        let (records, ..) = reader.read_records(len - read, levels, None, &mut values)?;
        if records == 0 {
            return Err(corrupt("column shorter than its row group"));
        }
        read += records;
    }
    *at = from + len;
    let mut values = values.into_iter();
    if !nullable {
        return Ok(values.map(Some).collect());
    }
    Ok(levels
        .into_iter()
        .map(|level| if level == 1 { values.next() } else { None })
        .collect())
}

/// The rows of one Series in a file.
pub(crate) struct Entry {
    pub(crate) id: i64,
    first_row: u32,
    rows: u32,
}

/// An open segment or day file.
pub(crate) struct SegmentFile {
    reader: SerializedFileReader<File>,
    /// Ascending by id.
    entries: Vec<Entry>,
    bounds: Vec<Bytes>,
    open: Option<(usize, Columns)>,
}

/// Rows `rows` of row group `group`.
struct Piece {
    group: usize,
    rows: Range<usize>,
}

impl SegmentFile {
    /// Keeps the Series called `name`, or all of them, and adds to `series` those it lacks.
    pub(crate) fn open(
        file: File,
        name: Option<&str>,
        series: &mut SharedSeries,
    ) -> Result<Self, Error> {
        let options = ReadOptionsBuilder::new().with_page_index().build();
        let reader = SerializedFileReader::new_with_options(file.try_clone()?, options)?;
        let metadata = reader.metadata();
        let narrow = |n: u64| u32::try_from(n).map_err(|_| corrupt("row number"));
        let mut entries = Vec::new();
        segment::for_each_series(metadata, &file, name, |found: Series| {
            entries.push(Entry {
                id: found.id,
                first_row: narrow(found.first_row)?,
                rows: narrow(found.rows)?,
            });
            series.entry(found.id).or_insert(found);
            Ok(())
        })?;
        entries.sort_by_key(|entry| entry.id);
        entries.shrink_to_fit();
        let bounds =
            footer::embedded::<BoundsList>(metadata, &file, BOUNDS_KEY, Signal::Metrics)?.bounds;
        Ok(Self {
            reader,
            entries,
            bounds,
            open: None,
        })
    }

    /// The ids of its Series, in the order their rows lie in the file.
    fn ids_in_row_order(&self) -> Vec<i64> {
        let mut entries: Vec<&Entry> = self.entries.iter().collect();
        entries.sort_by_key(|entry| entry.first_row);
        entries.iter().map(|entry| entry.id).collect()
    }

    /// The row range of a Series split by row group, `None` if the file does not hold it.
    fn pieces(&self, id: i64) -> Result<Option<VecDeque<Piece>>, Error> {
        let Ok(index) = self.entries.binary_search_by_key(&id, |entry| entry.id) else {
            return Ok(None);
        };
        let entry = &self.entries[index];
        let first = entry.first_row as usize;
        let end = first + entry.rows as usize;
        let mut pieces = VecDeque::new();
        let mut base = 0;
        for (group, metadata) in self.reader.metadata().row_groups().iter().enumerate() {
            let rows = usize::try_from(metadata.num_rows()).map_err(|_| corrupt("row number"))?;
            let (from, to) = (first.max(base), end.min(base + rows));
            if from < to {
                pieces.push_back(Piece {
                    group,
                    rows: from - base..to - base,
                });
            }
            base += rows;
        }
        Ok(Some(pieces))
    }

    /// The rows of the time page that holds `row`, with the page's least and greatest time.
    fn time_page(&self, group: usize, row: usize) -> Result<(Range<usize>, i64, i64), Error> {
        let missing = || corrupt("page index");
        let metadata = self.reader.metadata();
        let index = metadata.page_index_for_row_group(group);
        let pages = index
            .offset_index(TIME_COLUMN)
            .ok_or_else(missing)?
            .page_locations();
        let page = pages
            .partition_point(|p| usize::try_from(p.first_row_index).is_ok_and(|f| f <= row))
            .checked_sub(1)
            .ok_or_else(missing)?;
        let row_at = |n: i64| usize::try_from(n).map_err(|_| missing());
        let end = match pages.get(page + 1) {
            Some(next) => row_at(next.first_row_index)?,
            None => row_at(metadata.row_group(group).num_rows())?,
        };
        let Some(ColumnIndexMetaData::INT64(times)) = index.column_index(TIME_COLUMN) else {
            return Err(missing());
        };
        let (Some(&min), Some(&max)) = (times.min_value(page), times.max_value(page)) else {
            return Err(missing());
        };
        Ok((row_at(pages[page].first_row_index)?..end, min, max))
    }

    fn columns(&mut self, group: usize) -> (&SerializedFileReader<File>, &mut Columns) {
        if self.open.as_ref().is_some_and(|(open, _)| *open != group) {
            self.open = None;
        }
        let (_, columns) = self.open.get_or_insert_with(|| (group, Columns::default()));
        (&self.reader, columns)
    }

    fn times(&mut self, group: usize, rows: Range<usize>) -> Result<Vec<u64>, Error> {
        let (file, columns) = self.columns(group);
        let len = rows.len();
        let mut times = Vec::with_capacity(len);
        for time in read_column(&mut columns.time, file, group, TIME_COLUMN, rows.start, len)? {
            times.push(time.ok_or(corrupt("null time"))?.cast_unsigned());
        }
        Ok(times)
    }

    /// The rows from `from`, whose times were already read. A column the kind never fills is
    /// not read, so no decompressor is created for it.
    fn rows(
        &mut self,
        id: i64,
        kind: MetricKind,
        group: usize,
        from: usize,
        times: &[u64],
    ) -> Result<VecDeque<Row>, Error> {
        let len = times.len();
        let (file, columns) = self.columns(group);
        let start = read_column(&mut columns.start_time, file, group, 2, from, len)?;
        let flags = read_column(&mut columns.flags, file, group, 3, from, len)?;
        let number = matches!(kind, MetricKind::Gauge | MetricKind::Sum { .. });
        let histogram = matches!(kind, MetricKind::Histogram { .. });
        let bounds = if histogram {
            read_column(&mut columns.bounds, file, group, 4, from, len)?
        } else {
            vec![None; len]
        };
        let (int, double) = if number {
            (
                read_column(&mut columns.int_value, file, group, 5, from, len)?,
                read_column(&mut columns.double_value, file, group, 6, from, len)?,
            )
        } else {
            (vec![None; len], vec![None; len])
        };
        let blob = if number {
            vec![None; len]
        } else {
            read_column(&mut columns.blob, file, group, 7, from, len)?
        };
        // One allocation for the blobs of all rows.
        let mut joined = Vec::with_capacity(blob.iter().flatten().map(ByteArray::len).sum());
        for blob in blob.iter().flatten() {
            joined.extend_from_slice(blob.data());
        }
        let mut joined = Bytes::from(joined);
        let columns = start.into_iter().zip(flags).zip(bounds);
        let values = int.into_iter().zip(double).zip(blob);
        // Not collected into a `Result`: that hides the length, so the buffer would grow in steps.
        let mut rows = VecDeque::with_capacity(len);
        for ((&time, ((start, flags), bounds)), ((int, double), blob)) in
            times.iter().zip(columns).zip(values)
        {
            let (Some(start), Some(flags)) = (start, flags) else {
                return Err(corrupt("null column"));
            };
            let bounds = bounds
                .map(|b| {
                    usize::try_from(b)
                        .ok()
                        .and_then(|b| self.bounds.get(b))
                        .cloned()
                        .ok_or(corrupt("bounds id"))
                })
                .transpose()?;
            rows.push_back(Row {
                series: id,
                time,
                start_time: start.cast_unsigned(),
                flags: flags.cast_unsigned(),
                bounds,
                value: int
                    .map(Value::Int)
                    .or(double.map(Value::Double))
                    .or(blob.map(|b| Value::Blob(joined.split_to(b.len())))),
            });
        }
        Ok(rows)
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Order {
    /// Ascending, from `start` through `last`.
    Forward { start: u64, last: u64 },
    /// Descending, strictly before this time.
    Backward(u64),
}

/// The rows of one Series in one file or in the buffer, decoded at most `CHUNK_ROWS` at a time.
pub(crate) struct Cursor<'a> {
    ready: VecDeque<Row>,
    file: Option<FileRows<'a>>,
}

/// What is left to read of one Series in one file.
struct FileRows<'a> {
    file: &'a mut SegmentFile,
    id: i64,
    kind: MetricKind,
    pieces: VecDeque<Piece>,
    /// Rows the next backward read decodes at most.
    backward_rows: usize,
}

impl Cursor<'_> {
    fn peek(&mut self, order: Order, check: Check<'_>) -> Result<Option<u64>, Error> {
        if self.ready.is_empty()
            && let Some(rows) = &mut self.file
        {
            self.ready = match order {
                Order::Forward { start, last } => rows.forward(start, last, check)?,
                Order::Backward(before) => rows.backward(before, check)?,
            };
        }
        Ok(self.ready.front().map(|row| row.time))
    }
}

impl FileRows<'_> {
    /// The next rows in `start..=last`; times ascend within a Series.
    fn forward(&mut self, start: u64, last: u64, check: Check<'_>) -> Result<VecDeque<Row>, Error> {
        let Self {
            file,
            id,
            kind,
            pieces,
            ..
        } = self;
        while let Some(piece) = pieces.front_mut() {
            if piece.rows.is_empty() {
                pieces.pop_front();
                continue;
            }
            let group = piece.group;
            let (page, _, max) = file.time_page(group, piece.rows.start)?;
            let end = page.end.min(piece.rows.end);
            if max.cast_unsigned() < start {
                piece.rows.start = end;
                continue;
            }
            let rows = piece.rows.start..end.min(piece.rows.start + CHUNK_ROWS);
            piece.rows.start = rows.end;
            check()?;
            let times = file.times(group, rows.clone())?;
            let low = times.partition_point(|&t| t < start);
            let high = times.partition_point(|&t| t <= last);
            if high < times.len() {
                pieces.clear();
            }
            if low < high {
                return file.rows(*id, *kind, group, rows.start + low, &times[low..high]);
            }
        }
        Ok(VecDeque::new())
    }

    /// The previous rows before `before`, latest first.
    fn backward(&mut self, before: u64, check: Check<'_>) -> Result<VecDeque<Row>, Error> {
        let Self {
            file,
            id,
            kind,
            pieces,
            backward_rows,
        } = self;
        while let Some(piece) = pieces.back_mut() {
            if piece.rows.is_empty() {
                pieces.pop_back();
                continue;
            }
            let group = piece.group;
            let (page, min, _) = file.time_page(group, piece.rows.end - 1)?;
            let first = page.start.max(piece.rows.start);
            if min.cast_unsigned() >= before {
                piece.rows.end = first;
                continue;
            }
            let rows = first.max(piece.rows.end.saturating_sub(CHUNK_ROWS))..piece.rows.end;
            check()?;
            let times = file.times(group, rows.clone())?;
            let count = times.partition_point(|&t| t < before);
            let skipped = count.saturating_sub(*backward_rows);
            piece.rows.end = rows.start + skipped;
            if count > 0 {
                *backward_rows = CHUNK_ROWS;
                let from = rows.start + skipped;
                let mut found = file.rows(*id, *kind, group, from, &times[skipped..count])?;
                found.make_contiguous().reverse();
                return Ok(found);
            }
        }
        Ok(VecDeque::new())
    }
}

/// One cursor per file that holds the Series, in the order of `files`.
pub(crate) fn file_cursors(
    files: &mut [SegmentFile],
    id: i64,
    kind: MetricKind,
) -> Result<Vec<Cursor<'_>>, Error> {
    let mut cursors = Vec::new();
    for file in files {
        let Some(pieces) = file.pieces(id)? else {
            continue;
        };
        cursors.push(Cursor {
            ready: VecDeque::new(),
            file: Some(FileRows {
                file,
                id,
                kind,
                pieces,
                backward_rows: FIRST_BACKWARD_ROWS,
            }),
        });
    }
    Ok(cursors)
}

/// One cursor per source that holds the Series, in arrival order.
fn cursors<'a>(
    files: &'a mut [SegmentFile],
    day: &DayData,
    id: i64,
    kind: MetricKind,
    order: Order,
) -> Result<Vec<Cursor<'a>>, Error> {
    let mut cursors = file_cursors(files, id, kind)?;
    if let Some((_, rows)) = day.buffer.get(&id) {
        let ready = match order {
            Order::Forward { start, last } => rows
                .iter()
                .filter(|row| (start..=last).contains(&row.time))
                .cloned()
                .collect(),
            Order::Backward(before) => rows
                .iter()
                .rev()
                .filter(|row| row.time < before)
                .cloned()
                .collect(),
        };
        cursors.push(Cursor { ready, file: None });
    }
    Ok(cursors)
}

/// Visits the rows of all cursors in `order` until `visit` returns `false`. Among equal times
/// the earlier source comes first ascending, the later one descending.
pub(crate) fn merge(
    mut cursors: Vec<Cursor<'_>>,
    order: Order,
    check: Check<'_>,
    mut visit: impl FnMut(Row) -> Result<bool, Error>,
) -> Result<(), Error> {
    loop {
        let mut next: Option<(u64, usize)> = None;
        for (index, cursor) in cursors.iter_mut().enumerate() {
            let Some(time) = cursor.peek(order, check)? else {
                continue;
            };
            let wins = next.is_none_or(|(best, _)| match order {
                Order::Forward { .. } => time < best,
                Order::Backward(_) => time >= best,
            });
            if wins {
                next = Some((time, index));
            }
        }
        let Some(row) = next.and_then(|(_, index)| cursors[index].ready.pop_front()) else {
            return Ok(());
        };
        if !visit(row)? {
            return Ok(());
        }
    }
}

pub(crate) fn aggregate(
    store: &ParquetMetricStore,
    query: &MetricQuery,
    cancelled: &dyn Fn() -> bool,
) -> Result<MetricResult, Error> {
    match aggregated(store, query, cancelled) {
        Err(Error::Cancelled) => Ok(Aggregator::new(query, DEFAULT_METRIC_LIMITS)?.finish()),
        result => result,
    }
}

fn aggregated(
    store: &ParquetMetricStore,
    query: &MetricQuery,
    cancelled: &dyn Fn() -> bool,
) -> Result<MetricResult, Error> {
    let mut aggregator = Aggregator::new(query, DEFAULT_METRIC_LIMITS)?;
    let Some((start, last)) = window(query.start_unix_nano..query.end_unix_nano) else {
        return Ok(aggregator.finish());
    };
    let (max_rows, deadline) = {
        let inner = store
            .inner
            .lock()
            .map_err(|_| Error::Refused(Signal::Metrics))?;
        (inner.limits.max_rows, inner.deadline)
    };
    let check = watch(deadline, cancelled);
    let first_day = start / NANOS_PER_DAY;
    let mut days = snapshot(
        store,
        first_day.saturating_sub(BASELINE_DAYS),
        last / NANOS_PER_DAY,
        Some(&query.name),
        Some((0, last)),
    )?;
    let first_name = day_name(first_day);
    let split = days.partition_point(|day| day.day < first_name);
    let mut in_range = days.split_off(split);

    let mut kinds: HashMap<u64, MetricKind> = HashMap::new();
    let mut tracked: Vec<(Vec<SegmentFile>, Vec<i64>)> = Vec::new();
    let mut shared = SharedSeries::new();
    for day in &mut in_range {
        let files = day.open(Some(&query.name), &mut shared, &check)?;
        let present: BTreeSet<i64> = files
            .iter()
            .flat_map(|file| file.entries.iter().map(|entry| entry.id))
            .chain(day.buffer.keys().copied())
            .collect();
        let mut ids = Vec::new();
        for id in present {
            check()?;
            let series = match day.buffer.get(&id) {
                Some((series, _)) => series,
                None => &shared[&id],
            };
            let unsigned = id.cast_unsigned();
            if aggregator.tracks(unsigned) {
                ids.push(id);
                continue;
            }
            let kind = codec::metric_kind(series)?;
            let resource = decode_attributes(&series.resource)?;
            let attributes = decode_attributes(&series.attributes)?;
            if aggregator.series(unsigned, kind, &resource, &attributes)? {
                kinds.insert(unsigned, kind);
                ids.push(id);
            }
        }
        tracked.push((files, ids));
    }

    let mut rows_read = 0usize;
    let mut lists = Default::default();
    let mut feed = |aggregator: &mut Aggregator, kind: MetricKind, row: Row| {
        rows_read += 1;
        if rows_read > max_rows {
            return Err(QueryError::InvalidQuery(
                "query reads too many points, narrow the range or the filters",
            )
            .into());
        }
        let id = row.series.cast_unsigned();
        let value = codec::decode_value(&query.name, kind, &row, &mut lists)?;
        aggregator.point(id, row.start_time, row.time, row.flags, &value)?;
        if let PointValue::Histogram { histogram, .. } = value {
            lists = histogram.buckets.into_parts();
        }
        Ok::<_, Error>(())
    };

    // The point before the range is in the first day, or else in the one before.
    let backward = Order::Backward(start);
    let forward = Order::Forward { start, last };
    let mut unseeded: HashSet<u64> = aggregator.baseline_series().into_iter().collect();
    let mut earlier: Vec<(Vec<SegmentFile>, &DayData)> = Vec::new();
    if !unseeded.is_empty() {
        for day in days.iter_mut().rev() {
            let files = day.open(Some(&query.name), &mut shared, &check)?;
            earlier.push((files, day));
        }
    }
    for (day, (mut files, ids)) in in_range.iter().zip(tracked) {
        for id in ids {
            check()?;
            let unsigned = id.cast_unsigned();
            let kind = kinds[&unsigned];
            // Both reads of a Series in a row, so that the pages they share are decompressed once.
            if unseeded.remove(&unsigned) {
                let first = (day.day == first_name).then_some((&mut files, day));
                let before = earlier.iter_mut().map(|(files, day)| (files, *day));
                for (files, day) in first.into_iter().chain(before) {
                    let cursors = cursors(files, day, id, kind, backward)?;
                    merge(cursors, backward, &check, |row| {
                        feed(&mut aggregator, kind, row)?;
                        Ok(!aggregator.has_baseline(unsigned))
                    })?;
                    if aggregator.has_baseline(unsigned) {
                        break;
                    }
                }
            }
            let cursors = cursors(&mut files, day, id, kind, forward)?;
            merge(cursors, forward, &check, |row| {
                feed(&mut aggregator, kind, row)?;
                Ok(true)
            })?;
        }
    }
    Ok(aggregator.finish())
}

pub(crate) fn names(
    store: &ParquetMetricStore,
    range: Range<u64>,
    limit: usize,
    cancelled: &dyn Fn() -> bool,
) -> Result<Vec<MetricName>, Error> {
    match named(store, range, limit, cancelled) {
        Err(Error::Cancelled) => Ok(Vec::new()),
        result => result,
    }
}

fn named(
    store: &ParquetMetricStore,
    range: Range<u64>,
    limit: usize,
    cancelled: &dyn Fn() -> bool,
) -> Result<Vec<MetricName>, Error> {
    let Some((start, last)) = window(range).filter(|_| limit != 0) else {
        return Ok(Vec::new());
    };
    let check = watch(deadline(store)?, cancelled);
    let days = snapshot(
        store,
        start / NANOS_PER_DAY,
        last / NANOS_PER_DAY,
        None,
        None,
    )?;
    // Keyed in the stored order of (name, kind, monotonic, unit).
    let mut entries: BTreeMap<(Bytes, u32, bool, Bytes), u64> = BTreeMap::new();
    let mut seen = HashSet::new();
    for day in days {
        for file in day.files {
            check()?;
            let reader = SerializedFileReader::new(file.try_clone()?)?;
            segment::for_each_series(reader.metadata(), &file, None, |series: SeriesName| {
                check()?;
                // The id is a hash of the name and of the rest of the key.
                if seen.insert(series.id) {
                    let key = (series.name, series.kind, series.monotonic, series.unit);
                    *entries.entry(key).or_default() += 1;
                }
                Ok(())
            })?;
        }
        for (series, _) in day.buffer.values() {
            check()?;
            if seen.insert(series.id) {
                let name = Bytes::copy_from_slice(series.name.as_bytes());
                let unit = Bytes::copy_from_slice(series.unit.as_bytes());
                let key = (name, series.kind, series.monotonic, unit);
                *entries.entry(key).or_default() += 1;
            }
        }
    }
    let text = |bytes: Bytes| String::from_utf8(bytes.into()).map_err(|_| corrupt("text"));
    entries
        .into_iter()
        .take(limit)
        .map(|((name, kind, monotonic, unit), series)| {
            let kind = match (kind, monotonic) {
                (1, _) => MetricNameKind::Gauge,
                (2, true) => MetricNameKind::Counter,
                (2, false) => MetricNameKind::UpDownCounter,
                (3, _) => MetricNameKind::Histogram,
                (4, _) => MetricNameKind::Summary,
                _ => return Err(corrupt("kind")),
            };
            Ok(MetricName {
                name: text(name)?,
                kind,
                unit: text(unit)?,
                series,
            })
        })
        .collect()
}

fn deadline(store: &ParquetMetricStore) -> Result<Duration, Error> {
    Ok(store
        .inner
        .lock()
        .map_err(|_| Error::Refused(Signal::Metrics))?
        .deadline)
}

/// Series of the metric per tag value, as the `SQLite` adapter counts and orders them.
pub(crate) fn tags(
    store: &ParquetMetricStore,
    name: &str,
    range: Range<u64>,
    cancelled: &dyn Fn() -> bool,
) -> Result<MetricTags, Error> {
    match tagged(store, name, range, cancelled) {
        Err(Error::Cancelled) => Ok(MetricTags::default()),
        result => result,
    }
}

/// The Series counted per tag and encoded value.
#[derive(Default)]
struct Counts {
    seen: HashSet<i64>,
    values: HashMap<(TagKind, String), HashMap<Vec<u8>, u64>>,
    bytes: usize,
}

impl Counts {
    fn add(&mut self, series: &Series) -> Result<(), Error> {
        if !self.seen.insert(series.id) {
            return Ok(());
        }
        self.bytes += 16;
        for (kind, blob) in [
            (TagKind::Resource, &series.resource),
            (TagKind::Point, &series.attributes),
        ] {
            for kv in KeyValueList::decode(blob.as_slice())?.values {
                let encoded = kv.value.unwrap_or_default().encode_to_vec();
                let key_len = kv.key.len();
                let entry = self.values.entry((kind, kv.key)).or_default();
                if let Some(count) = entry.get_mut(&encoded) {
                    *count += 1;
                    continue;
                }
                self.bytes += key_len + encoded.len() + 64;
                entry.insert(encoded, 1);
            }
        }
        if self.bytes > DEFAULT_METRIC_LIMITS.bytes {
            return Err(QueryError::InvalidQuery(
                "metric has too many series or tag values to list over this range, pick a shorter range",
            )
            .into());
        }
        Ok(())
    }

    fn finish(self) -> Result<MetricTags, Error> {
        let mut tags = Vec::with_capacity(self.values.len());
        for ((kind, key), values) in self.values {
            let value_count = values.len() as u64;
            let mut entries: Vec<_> = values.into_iter().collect();
            entries.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            entries.truncate(MAX_TAG_VALUES);
            let values = entries
                .into_iter()
                .map(|(encoded, series)| {
                    let value = WireAnyValue::decode(encoded.as_slice())?;
                    Ok(TagValue {
                        value: any_from_wire(value),
                        series,
                    })
                })
                .collect::<Result<_, Error>>()?;
            tags.push(Tag {
                key,
                kind,
                value_count,
                values,
            });
        }
        tags.sort_by(|a, b| {
            b.value_count
                .cmp(&a.value_count)
                .then_with(|| a.key.cmp(&b.key))
                .then_with(|| a.kind.cmp(&b.kind))
        });
        Ok(MetricTags {
            series: self.seen.len() as u64,
            tags,
        })
    }
}

fn tagged(
    store: &ParquetMetricStore,
    name: &str,
    range: Range<u64>,
    cancelled: &dyn Fn() -> bool,
) -> Result<MetricTags, Error> {
    let Some((start, last)) = window(range) else {
        return Ok(MetricTags::default());
    };
    let check = watch(deadline(store)?, cancelled);
    let days = snapshot(
        store,
        start / NANOS_PER_DAY,
        last / NANOS_PER_DAY,
        Some(name),
        None,
    )?;
    let mut counts = Counts::default();
    for day in days {
        for file in day.files {
            check()?;
            let reader = SerializedFileReader::new(file.try_clone()?)?;
            segment::for_each_series(reader.metadata(), &file, Some(name), |series: Series| {
                check()?;
                counts.add(&series)
            })?;
        }
        for (series, _) in day.buffer.values() {
            check()?;
            counts.add(series)?;
        }
    }
    counts.finish()
}

pub(crate) fn scan(store: &ParquetMetricStore, range: Range<u64>) -> Result<Vec<Point>, Error> {
    let Some((start, last)) = window(range) else {
        return Ok(Vec::new());
    };
    let order = Order::Forward { start, last };
    let days = snapshot(
        store,
        start / NANOS_PER_DAY,
        last / NANOS_PER_DAY,
        None,
        Some((start, last)),
    )?;
    let mut out = Vec::new();
    let mut shared = SharedSeries::new();
    for mut day in days {
        let mut found: Vec<(u64, i64, Point)> = Vec::new();
        for mut file in day.open(None, &mut shared, &|| Ok(()))? {
            // File order, so the column readers only move forward.
            for id in file.ids_in_row_order() {
                let series = &shared[&id];
                let cursors = file_cursors(
                    std::slice::from_mut(&mut file),
                    id,
                    codec::metric_kind(series)?,
                )?;
                merge(cursors, order, &|| Ok(()), |row| {
                    found.push((row.time, id, codec::decode_point(series, &row)?));
                    Ok(true)
                })?;
            }
        }
        for (series, rows) in day.buffer.values() {
            for row in rows {
                found.push((row.time, series.id, codec::decode_point(series, row)?));
            }
        }
        // Stable: the sources were visited in arrival order.
        found.sort_by_key(|(time, id, _)| (*time, *id));
        out.extend(found.into_iter().map(|(_, _, point)| point));
    }
    Ok(out)
}
