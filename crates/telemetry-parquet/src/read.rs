//! Queries over `D.parquet`, the segments and the buffer of each day, in that arrival order.
//! Results match the `SQLite` adapter's.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs::{self, File};
use std::ops::Range;

use parquet::column::reader::{ColumnReaderImpl, get_typed_column_reader};
use parquet::data_type::{ByteArrayType, DataType, DoubleType, Int32Type, Int64Type};
use parquet::file::page_index::column_index::ColumnIndexMetaData;
use parquet::file::reader::{FileReader, SerializedFileReader};
use parquet::file::serialized_reader::ReadOptionsBuilder;
use tinyobserve_telemetry::{
    Aggregator, DEFAULT_METRIC_LIMITS, MetricKind, MetricName, MetricNameKind, MetricQuery,
    MetricResult, Point, QueryError,
};

use crate::codec::{self, BoundsList, Catalogue, Row, Series, Value};
use crate::segment::{self, BOUNDS_KEY, SERIES_KEY};
use crate::{Error, NANOS_PER_DAY, ParquetMetricStore, parquet_file};

pub(crate) const MAX_ROWS: usize = 2_000_000;
const BASELINE_DAYS: u64 = 1;
const TIME_COLUMN: usize = 1;

/// `range` as inclusive bounds, `None` when no time a `SQLite` day file can hold lies in it.
fn window(range: Range<u64>) -> Option<(u64, u64)> {
    let end = range.end.min(i64::MAX as u64 + 1);
    (range.start < end).then(|| (range.start, end - 1))
}

/// What one day held when the query started.
struct DayData {
    day: String,
    /// In arrival order. Open handles outlive a later removal.
    files: Vec<File>,
    /// Buffered Series and their rows, each ascending by time then arrival.
    buffer: BTreeMap<i64, (Series, Vec<Row>)>,
}

impl DayData {
    fn open(&mut self, name: Option<&str>) -> Result<Vec<SegmentFile>, Error> {
        std::mem::take(&mut self.files)
            .into_iter()
            .map(|file| SegmentFile::open(file, name))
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
    let (first, last) = (codec::day_name(first_day), codec::day_name(last_day));
    let mut days: BTreeMap<String, DayData> = BTreeMap::new();
    let entry = |days: &mut BTreeMap<String, DayData>, day: &str| {
        days.entry(day.to_string()).or_insert_with(|| DayData {
            day: day.to_string(),
            files: Vec::new(),
            buffer: BTreeMap::new(),
        });
    };
    {
        let inner = store.inner.lock().map_err(|_| Error::Refused)?;
        let mut paths = Vec::new();
        for file in fs::read_dir(&inner.dir)? {
            let path = file?.path();
            let parsed = path.file_name().and_then(|n| parquet_file(n.to_str()?));
            if let Some((day, segment)) = parsed
                && (first.as_str()..=last.as_str()).contains(&day)
            {
                paths.push((day.to_string(), segment, path));
            }
        }
        // `None`, the compacted day, sorts before every segment.
        paths.sort();
        for (day, _, path) in paths {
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
            for series in state.series.values() {
                if name.is_none_or(|name| series.name == name) {
                    data.buffer.insert(series.id, (series.clone(), Vec::new()));
                }
            }
            let Some((start, last)) = rows else {
                continue;
            };
            for row in &state.rows {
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
        return Err(Error::Corrupt("missing column reader"));
    };
    let skipped = reader.skip_records(from - *at)?;
    if skipped != from - *at {
        return Err(Error::Corrupt("column shorter than its row group"));
    }
    let nullable = file
        .metadata()
        .row_group(group)
        .column(column)
        .column_descr()
        .max_def_level()
        > 0;
    let (mut values, mut levels) = (Vec::new(), Vec::new());
    let mut read = 0;
    while read < len {
        let levels = nullable.then_some(&mut levels);
        let (records, ..) = reader.read_records(len - read, levels, None, &mut values)?;
        if records == 0 {
            return Err(Error::Corrupt("column shorter than its row group"));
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

/// An open segment or day file.
struct SegmentFile {
    reader: SerializedFileReader<File>,
    /// Ascending by id.
    series: Vec<Series>,
    bounds: Vec<Vec<u8>>,
    open: Option<(usize, Columns)>,
}

/// Rows `rows` of row group `group`.
struct Piece {
    group: usize,
    rows: Range<usize>,
}

impl SegmentFile {
    fn open(file: File, name: Option<&str>) -> Result<Self, Error> {
        let options = ReadOptionsBuilder::new().with_page_index().build();
        let reader = SerializedFileReader::new_with_options(file.try_clone()?, options)?;
        let metadata = reader.metadata();
        let mut series = segment::embedded::<Catalogue>(metadata, &file, SERIES_KEY)?.series;
        series.retain(|s| name.is_none_or(|name| s.name == name));
        series.sort_by_key(|s| s.id);
        let bounds = segment::embedded::<BoundsList>(metadata, &file, BOUNDS_KEY)?.bounds;
        Ok(Self {
            reader,
            series,
            bounds,
            open: None,
        })
    }

    fn series(&self, id: i64) -> Option<&Series> {
        let index = self.series.binary_search_by_key(&id, |s| s.id).ok()?;
        self.series.get(index)
    }

    /// Splits the file-wide row range of a Series by row group.
    fn pieces(&self, series: &Series) -> Result<VecDeque<Piece>, Error> {
        let narrow = |n: u64| usize::try_from(n).map_err(|_| Error::Corrupt("row number"));
        let (first, end) = (
            narrow(series.first_row)?,
            narrow(series.first_row + series.rows)?,
        );
        let mut pieces = VecDeque::new();
        let mut base = 0;
        for (group, metadata) in self.reader.metadata().row_groups().iter().enumerate() {
            let rows =
                usize::try_from(metadata.num_rows()).map_err(|_| Error::Corrupt("row number"))?;
            let (from, to) = (first.max(base), end.min(base + rows));
            if from < to {
                pieces.push_back(Piece {
                    group,
                    rows: from - base..to - base,
                });
            }
            base += rows;
        }
        Ok(pieces)
    }

    /// The rows of the time page that holds `row`, with the page's least and greatest time.
    fn time_page(&self, group: usize, row: usize) -> Result<(Range<usize>, i64, i64), Error> {
        let missing = || Error::Corrupt("page index");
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
        read_column(&mut columns.time, file, group, TIME_COLUMN, rows.start, len)?
            .into_iter()
            .map(|time| Ok(time.ok_or(Error::Corrupt("null time"))?.cast_unsigned()))
            .collect()
    }

    /// The rows from `from`, whose times were already read.
    fn rows(
        &mut self,
        id: i64,
        group: usize,
        from: usize,
        times: &[u64],
    ) -> Result<VecDeque<Row>, Error> {
        let len = times.len();
        let (file, columns) = self.columns(group);
        let start = read_column(&mut columns.start_time, file, group, 2, from, len)?;
        let flags = read_column(&mut columns.flags, file, group, 3, from, len)?;
        let bounds = read_column(&mut columns.bounds, file, group, 4, from, len)?;
        let int = read_column(&mut columns.int_value, file, group, 5, from, len)?;
        let double = read_column(&mut columns.double_value, file, group, 6, from, len)?;
        let blob = read_column(&mut columns.blob, file, group, 7, from, len)?;
        let values = int.into_iter().zip(double).zip(blob);
        times
            .iter()
            .zip(start)
            .zip(flags)
            .zip(bounds)
            .zip(values)
            .map(
                |((((&time, start), flags), bounds), ((int, double), blob))| {
                    let (Some(start), Some(flags)) = (start, flags) else {
                        return Err(Error::Corrupt("null column"));
                    };
                    let bounds = bounds
                        .map(|b| {
                            usize::try_from(b)
                                .ok()
                                .and_then(|b| self.bounds.get(b))
                                .cloned()
                                .ok_or(Error::Corrupt("bounds id"))
                        })
                        .transpose()?;
                    Ok(Row {
                        series: id,
                        time,
                        start_time: start.cast_unsigned(),
                        flags: flags.cast_unsigned(),
                        bounds,
                        value: int
                            .map(Value::Int)
                            .or(double.map(Value::Double))
                            .or(blob.map(|b| Value::Blob(b.data().to_vec()))),
                    })
                },
            )
            .collect()
    }
}

#[derive(Clone, Copy)]
enum Order {
    /// Ascending, from `start` through `last`.
    Forward { start: u64, last: u64 },
    /// Descending, strictly before this time.
    Backward(u64),
}

/// The rows of one Series in one file or in the buffer, decoded one page at a time.
struct Cursor<'a> {
    ready: VecDeque<Row>,
    file: Option<(&'a mut SegmentFile, i64, VecDeque<Piece>)>,
}

impl Cursor<'_> {
    fn peek(&mut self, order: Order) -> Result<Option<u64>, Error> {
        if self.ready.is_empty()
            && let Some((file, id, pieces)) = &mut self.file
        {
            self.ready = match order {
                Order::Forward { start, last } => forward(file, *id, pieces, start, last)?,
                Order::Backward(before) => backward(file, *id, pieces, before)?,
            };
        }
        Ok(self.ready.front().map(|row| row.time))
    }
}

/// The next page of rows in `start..=last`; times ascend within a Series.
fn forward(
    file: &mut SegmentFile,
    id: i64,
    pieces: &mut VecDeque<Piece>,
    start: u64,
    last: u64,
) -> Result<VecDeque<Row>, Error> {
    while let Some(piece) = pieces.front_mut() {
        if piece.rows.is_empty() {
            pieces.pop_front();
            continue;
        }
        let group = piece.group;
        let (page, _, max) = file.time_page(group, piece.rows.start)?;
        let rows = piece.rows.start..page.end.min(piece.rows.end);
        piece.rows.start = rows.end;
        if max.cast_unsigned() < start {
            continue;
        }
        let times = file.times(group, rows.clone())?;
        let low = times.partition_point(|&t| t < start);
        let high = times.partition_point(|&t| t <= last);
        if high < times.len() {
            pieces.clear();
        }
        if low < high {
            return file.rows(id, group, rows.start + low, &times[low..high]);
        }
    }
    Ok(VecDeque::new())
}

/// The previous page of rows before `before`, latest first.
fn backward(
    file: &mut SegmentFile,
    id: i64,
    pieces: &mut VecDeque<Piece>,
    before: u64,
) -> Result<VecDeque<Row>, Error> {
    while let Some(piece) = pieces.back_mut() {
        if piece.rows.is_empty() {
            pieces.pop_back();
            continue;
        }
        let group = piece.group;
        let (page, min, _) = file.time_page(group, piece.rows.end - 1)?;
        let rows = page.start.max(piece.rows.start)..piece.rows.end;
        piece.rows.end = rows.start;
        if min.cast_unsigned() >= before {
            continue;
        }
        let times = file.times(group, rows.clone())?;
        let count = times.partition_point(|&t| t < before);
        if count > 0 {
            let mut found = file.rows(id, group, rows.start, &times[..count])?;
            found.make_contiguous().reverse();
            return Ok(found);
        }
    }
    Ok(VecDeque::new())
}

/// One cursor per source that holds the Series, in arrival order.
fn cursors<'a>(
    files: &'a mut [SegmentFile],
    day: &DayData,
    id: i64,
    order: Order,
) -> Result<Vec<Cursor<'a>>, Error> {
    let mut cursors = Vec::new();
    for file in files {
        let Some(series) = file.series(id) else {
            continue;
        };
        let pieces = file.pieces(series)?;
        cursors.push(Cursor {
            ready: VecDeque::new(),
            file: Some((file, id, pieces)),
        });
    }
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
fn merge(
    mut cursors: Vec<Cursor<'_>>,
    order: Order,
    mut visit: impl FnMut(Row) -> Result<bool, Error>,
) -> Result<(), Error> {
    loop {
        let mut next: Option<(u64, usize)> = None;
        for (index, cursor) in cursors.iter_mut().enumerate() {
            let Some(time) = cursor.peek(order)? else {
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
) -> Result<MetricResult, Error> {
    let mut aggregator = Aggregator::new(query, DEFAULT_METRIC_LIMITS)?;
    let Some((start, last)) = window(query.start_unix_nano..query.end_unix_nano) else {
        return Ok(aggregator.finish());
    };
    let max_rows = store.inner.lock().map_err(|_| Error::Refused)?.max_rows;
    let first_day = start / NANOS_PER_DAY;
    let mut days = snapshot(
        store,
        first_day.saturating_sub(BASELINE_DAYS),
        last / NANOS_PER_DAY,
        Some(&query.name),
        Some((0, last)),
    )?;
    let first_name = codec::day_name(first_day);
    let split = days.partition_point(|day| day.day < first_name);
    let mut in_range = days.split_off(split);

    let mut kinds: HashMap<u64, MetricKind> = HashMap::new();
    let mut tracked: Vec<(Vec<SegmentFile>, Vec<i64>)> = Vec::new();
    for day in &mut in_range {
        let files = day.open(Some(&query.name))?;
        let series: BTreeMap<i64, &Series> = files
            .iter()
            .flat_map(|file| &file.series)
            .chain(day.buffer.values().map(|(series, _)| series))
            .map(|series| (series.id, series))
            .collect();
        let mut ids = Vec::new();
        for (id, series) in series {
            let unsigned = id.cast_unsigned();
            if aggregator.tracks(unsigned) {
                ids.push(id);
                continue;
            }
            let kind = codec::metric_kind(series)?;
            let resource = codec::decode_attributes(&series.resource)?;
            let attributes = codec::decode_attributes(&series.attributes)?;
            if aggregator.series(unsigned, kind, &resource, &attributes)? {
                kinds.insert(unsigned, kind);
                ids.push(id);
            }
        }
        tracked.push((files, ids));
    }

    let mut rows_read = 0usize;
    let mut feed = |aggregator: &mut Aggregator, id: i64, row: Row| -> Result<(), Error> {
        rows_read += 1;
        if rows_read > max_rows {
            return Err(QueryError::InvalidQuery(
                "query reads too many points, narrow the range or the filters",
            )
            .into());
        }
        let id = id.cast_unsigned();
        let value = codec::decode_value(&query.name, kinds[&id], &row)?;
        aggregator.point(id, row.start_time, row.time, row.flags, value)?;
        Ok(())
    };

    let baseline = aggregator.baseline_series();
    if !baseline.is_empty() {
        let order = Order::Backward(start);
        // The day of the start, already open, then the days before it.
        for back in 0..=BASELINE_DAYS {
            let Some(name) = first_day.checked_sub(back).map(codec::day_name) else {
                break;
            };
            let mut opened;
            let (files, day) = match in_range.iter().position(|day| day.day == name) {
                Some(index) => (&mut tracked[index].0, &in_range[index]),
                None => {
                    let Some(day) = days.iter_mut().find(|day| day.day == name) else {
                        continue;
                    };
                    opened = day.open(Some(&query.name))?;
                    (&mut opened, &*day)
                }
            };
            for &id in &baseline {
                if aggregator.has_baseline(id) {
                    continue;
                }
                let id = id.cast_signed();
                merge(cursors(files, day, id, order)?, order, |row| {
                    feed(&mut aggregator, id, row)?;
                    Ok(!aggregator.has_baseline(id.cast_unsigned()))
                })?;
            }
        }
    }

    let order = Order::Forward { start, last };
    for (day, (mut files, ids)) in in_range.iter().zip(tracked) {
        for id in ids {
            merge(cursors(&mut files, day, id, order)?, order, |row| {
                feed(&mut aggregator, id, row)?;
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
) -> Result<Vec<MetricName>, Error> {
    let Some((start, last)) = window(range).filter(|_| limit != 0) else {
        return Ok(Vec::new());
    };
    let days = snapshot(
        store,
        start / NANOS_PER_DAY,
        last / NANOS_PER_DAY,
        None,
        None,
    )?;
    // Keyed in the stored order of (name, kind, monotonic, unit).
    let mut entries: BTreeMap<(String, u32, bool, String), HashSet<i64>> = BTreeMap::new();
    let mut add = |series: Series| {
        let key = (series.name, series.kind, series.monotonic, series.unit);
        entries.entry(key).or_default().insert(series.id);
    };
    for day in days {
        for file in day.files {
            let catalogue: Catalogue = segment::footer_blob(&file, SERIES_KEY)?;
            catalogue.series.into_iter().for_each(&mut add);
        }
        day.buffer.into_values().for_each(|(series, _)| add(series));
    }
    entries
        .into_iter()
        .take(limit)
        .map(|((name, kind, monotonic, unit), ids)| {
            let kind = match (kind, monotonic) {
                (1, _) => MetricNameKind::Gauge,
                (2, true) => MetricNameKind::Counter,
                (2, false) => MetricNameKind::UpDownCounter,
                (3, _) => MetricNameKind::Histogram,
                (4, _) => MetricNameKind::Summary,
                _ => return Err(Error::Corrupt("kind")),
            };
            Ok(MetricName {
                name,
                kind,
                unit,
                series: ids.len() as u64,
            })
        })
        .collect()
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
    for mut day in days {
        let mut found: Vec<(u64, i64, Point)> = Vec::new();
        for mut file in day.open(None)? {
            // File order, so the column readers only move forward.
            let mut series = file.series.clone();
            series.sort_by_key(|s| s.first_row);
            for series in series {
                let pieces = file.pieces(&series)?;
                let cursor = Cursor {
                    ready: VecDeque::new(),
                    file: Some((&mut file, series.id, pieces)),
                };
                merge(vec![cursor], order, |row| {
                    let point = codec::decode_point(&series, &row)?;
                    found.push((row.time, series.id, point));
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
