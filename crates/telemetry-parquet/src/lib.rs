//! Metric storage in Parquet files, one set per UTC day under `metrics/`: `D.N.wal` logs
//! appends, `D.N.seg.parquet` holds flushed WAL `N`, `D.parquet` is a compacted day holding the
//! segments numbered up to its `through`.

mod codec;
mod compact;
mod read;
mod segment;
mod store;
#[cfg(test)]
mod tests;
mod wal;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use prost::Message;
use prost::bytes::Bytes;
use tinyobserve_telemetry::{
    KeyValue, MetricName, MetricQuery, MetricResult, MetricTags, Point, QueryError, StoredDay,
    day_name,
};

use codec::{Record, Row, Series};
use segment::SegmentWriter;

pub use store::ParquetMetricHandle;

const NANOS_PER_DAY: u64 = 86_400 * 1_000_000_000;
/// Estimated size of the buffers of all days at which the largest one is flushed.
const FLUSH_BYTES: usize = 16 * 1024 * 1024;
const SEGMENT_PAGE_ROWS: usize = 1024;
const COMPACT_PAGE_ROWS: usize = 4096;
/// A row group is cut at either limit.
const GROUP_ROWS: usize = 64 * 1024;
const GROUP_BYTES: usize = 8 * 1024 * 1024;

/// Sorts after every day name.
const ALL_DAYS: &str = ":";

/// Runs before each sync and removal of a write, so that a test can fail it.
type Fault = fn() -> std::io::Result<()>;

/// Why the store could not open, append, flush or read.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// A file operation failed.
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// A Parquet file could not be written or read.
    #[error(transparent)]
    Parquet(#[from] parquet::errors::ParquetError),
    /// The query is invalid or the stored data cannot answer it.
    #[error(transparent)]
    Query(#[from] QueryError),
    /// A stored message did not decode.
    #[error(transparent)]
    Decode(#[from] prost::DecodeError),
    /// Stored data breaks an invariant of the format.
    #[error("corrupt metrics storage: {0}")]
    Corrupt(&'static str),
    /// The caller of a read stopped waiting. A read answers it with an empty result.
    #[error("the read was cancelled")]
    Cancelled,
    /// Two processes would merge and remove each other's files.
    #[error("another process has the metric store in {} open", .0.display())]
    Locked(PathBuf),
    /// An earlier write failed, so what is on disk is unknown until the store is reopened.
    #[error("the metric store refuses writes after a failed write")]
    Refused,
}

#[derive(Default)]
struct Day {
    /// Keys of every stored Batch part.
    keys: HashSet<u64>,
    /// Number of the current WAL, above every segment number and `through`.
    next: u64,
    /// The segments up to this number are in `D.parquet`; any still on disk is stale.
    through: Option<u64>,
    wal: Option<File>,
    /// The Series, rows and keys of the current WAL.
    series: HashMap<i64, Series>,
    rows: Vec<Row>,
    buffered_keys: Vec<u64>,
    bytes: usize,
}

impl Day {
    fn buffer(&mut self, record: Record) {
        for series in record.series {
            self.bytes += size_of::<Series>()
                + series.name.len()
                + series.unit.len()
                + series.resource.len()
                + series.attributes.len();
            self.series.insert(series.id, series);
        }
        for row in &record.points {
            let blob = match &row.value {
                Some(codec::Value::Blob(blob)) => blob.len(),
                _ => 0,
            };
            self.bytes += size_of::<Row>() + blob + row.bounds.as_ref().map_or(0, Bytes::len);
        }
        self.rows.extend(record.points);
        self.keys.insert(record.key);
        self.buffered_keys.push(record.key);
    }
}

struct Inner {
    dir: PathBuf,
    days: BTreeMap<String, Day>,
    flush_bytes: usize,
    page_rows: usize,
    compact_page_rows: usize,
    group_rows: usize,
    group_bytes: usize,
    max_rows: usize,
    /// Segments written since the store opened.
    flushes: u64,
    /// How long one read may take.
    deadline: Duration,
    failed: bool,
    #[cfg(test)]
    fault: Fault,
}

/// The metric store. Calls block and are serialised, except that they go on during a merge.
pub struct ParquetMetricStore {
    inner: Mutex<Inner>,
    /// Held by the one merge that runs. Always taken before `inner`, never after it.
    merging: Mutex<()>,
    /// Locked for the life of the store.
    _lock: File,
    /// Runs once in a merge, before its commit.
    #[cfg(test)]
    paused: Mutex<Option<fn(&Self)>>,
}

/// The day of `D.parquet` or `D.N.seg.parquet`, with `N` for a segment.
fn parquet_file(name: &str) -> Option<(&str, Option<u64>)> {
    match name.split('.').collect::<Vec<_>>()[..] {
        [day, "parquet"] => Some((day, None)),
        [day, n, "seg", "parquet"] => Some((day, Some(n.parse().ok()?))),
        _ => None,
    }
    .filter(|(day, _)| codec::day_index(day).is_some())
}

/// Takes the lock of the one process that may change the files of `dir`, until it is closed.
fn lock(dir: &Path) -> Result<File, Error> {
    let path = dir.join("lock");
    let file = OpenOptions::new().append(true).create(true).open(path)?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(Error::Locked(dir.to_owned())),
        Err(TryLockError::Error(err)) => Err(err.into()),
    }
}

/// Names the file that keeps the store from opening, for the operator to move away.
fn unreadable(path: &Path) -> impl Fn(&Error) {
    move |err| eprintln!("cannot read {}: {err}", path.display())
}

fn sync_dir(dir: &Path) -> Result<(), Error> {
    Ok(File::open(dir)?.sync_all()?)
}

impl ParquetMetricStore {
    /// Opens the store under `root`, recovering what a crash left behind.
    pub fn open(root: &Path) -> Result<Self, Error> {
        let dir = root.join("metrics");
        fs::create_dir_all(&dir)?;
        let lock = lock(&dir)?;
        sync_dir(root)?;
        let mut days: BTreeMap<String, Day> = BTreeMap::new();
        let mut wals = Vec::new();
        let mut segments = Vec::new();
        for entry in fs::read_dir(&dir)? {
            let path = entry?.path();
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            // Anything else in the directory is not ours to change.
            if owned_file(name).is_none() {
                continue;
            }
            if name.strip_suffix(".tmp").is_some() {
                fs::remove_file(&path)?;
                continue;
            }
            if let Some((day, segment)) = parquet_file(name) {
                let (keys, through) =
                    segment::keys_and_through(&path).inspect_err(unreadable(&path))?;
                let state = days.entry(day.to_string()).or_default();
                state.keys.extend(keys);
                state.through = state.through.max(through);
                if let Some(n) = segment.or(through) {
                    state.next = state.next.max(n + 1);
                }
                if let Some(n) = segment {
                    segments.push((day.to_string(), n, path.clone()));
                }
                continue;
            }
            if let [day, n, "wal"] = name.split('.').collect::<Vec<_>>()[..]
                && let Ok(n) = n.parse::<u64>()
            {
                wals.push((day.to_string(), n, path.clone()));
            }
        }
        // A file must be durably named before the files it replaces are deleted.
        sync_dir(&dir)?;
        let in_day_file = |days: &BTreeMap<String, Day>, name: &str, n: u64| {
            days.get(name).is_some_and(|state| Some(n) <= state.through)
        };
        let mut flushed = HashSet::new();
        for (day, n, path) in segments {
            if in_day_file(&days, &day, n) {
                fs::remove_file(path)?;
            } else {
                flushed.insert((day, n));
            }
        }
        for (day, n, path) in wals {
            if in_day_file(&days, &day, n) || flushed.contains(&(day.clone(), n)) {
                fs::remove_file(&path)?;
                continue;
            }
            let (file, records) = wal::replay(&path).inspect_err(unreadable(&path))?;
            let state = days.entry(day).or_default();
            if state.wal.is_some() {
                return Err(Error::Corrupt("two live WALs for one day"));
            }
            state.next = n;
            state.wal = Some(file);
            for record in records {
                state.buffer(record);
            }
        }
        Ok(Self {
            inner: Mutex::new(Inner {
                dir,
                days,
                flush_bytes: FLUSH_BYTES,
                page_rows: SEGMENT_PAGE_ROWS,
                compact_page_rows: COMPACT_PAGE_ROWS,
                group_rows: GROUP_ROWS,
                group_bytes: GROUP_BYTES,
                max_rows: read::MAX_ROWS,
                flushes: 0,
                deadline: read::DEADLINE,
                failed: false,
                #[cfg(test)]
                fault: || Ok(()),
            }),
            merging: Mutex::new(()),
            _lock: lock,
            #[cfg(test)]
            paused: Mutex::new(None),
        })
    }

    /// Stores a Batch. On `Ok` it is durable, and an exact retry is not stored again.
    pub fn append(&self, points: Vec<Point>) -> Result<(), Error> {
        self.write(|inner| inner.append(&points))
    }

    /// Whether a write failed, or panicked, so that no more are taken.
    pub(crate) fn failed(&self) -> bool {
        self.inner.lock().map_or(true, |inner| inner.failed)
    }

    /// `append`, saying whether it wrote a segment.
    pub(crate) fn append_flushing(&self, points: &[Point]) -> Result<bool, Error> {
        self.write(|inner| {
            let before = inner.flushes;
            inner.append(points)?;
            Ok(inner.flushes != before)
        })
    }

    /// Writes every buffered day to a segment.
    pub fn flush(&self) -> Result<(), Error> {
        self.write(|inner| inner.flush_days(ALL_DAYS))
    }

    /// Flushes, then merges the segments of each day into its `D.parquet`.
    pub fn compact(&self) -> Result<(), Error> {
        self.compact_days(ALL_DAYS)
    }

    /// `compact` for the days before the day of index `day`.
    pub(crate) fn compact_before(&self, day: u64) -> Result<(), Error> {
        self.compact_days(&day_name(day))
    }

    fn compact_days(&self, before: &str) -> Result<(), Error> {
        let _merging = self.merging.lock().map_err(|_| Error::Refused)?;
        self.write(|inner| inner.flush_days(before))?;
        self.merge_days(1, before)?;
        Ok(())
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

    /// Deletes a day. No merge runs meanwhile, so none can write it back.
    pub(crate) fn drop_day(&self, day: u64) -> Result<(), Error> {
        let _merging = self.merging.lock().map_err(|_| Error::Refused)?;
        // A day half removed must not be appended to, so a failure refuses later writes.
        self.write(|inner| {
            remove_day(&inner.dir, day, inner.fault())?;
            inner.days.remove(&day_name(day));
            Ok(())
        })
    }

    /// Merges, without flushing, each day that has at least `at_least` segments, and at least
    /// one, into its `D.parquet`. Returns the number of merges. Other calls go on meanwhile.
    pub fn merge_segments(&self, at_least: usize) -> Result<usize, Error> {
        let _merging = self.merging.lock().map_err(|_| Error::Refused)?;
        self.merge_days(at_least.max(1), ALL_DAYS)
    }

    /// Every Point with a time in `start..end`, ordered by time, signed Series id and arrival.
    pub fn scan_metrics(&self, start: u64, end: u64) -> Result<Vec<Point>, Error> {
        read::scan(self, start..end)
    }

    fn write<T>(&self, run: impl FnOnce(&mut Inner) -> Result<T, Error>) -> Result<T, Error> {
        let mut inner = self.inner.lock().map_err(|_| Error::Refused)?;
        if inner.failed {
            return Err(Error::Refused);
        }
        let result = run(&mut inner);
        inner.failed = result.is_err();
        result
    }
}

impl Inner {
    #[cfg_attr(not(test), allow(clippy::unused_self))]
    fn fault(&self) -> Fault {
        #[cfg(test)]
        return self.fault;
        #[cfg(not(test))]
        return || Ok(());
    }

    /// The live segment and day files of the days from `first` to `last`, in arrival order.
    fn parquet_files(
        &self,
        first: &str,
        last: &str,
    ) -> Result<Vec<(String, Option<u64>, PathBuf)>, Error> {
        let mut files = Vec::new();
        for entry in fs::read_dir(&self.dir)? {
            let path = entry?.path();
            let parsed = path.file_name().and_then(|n| parquet_file(n.to_str()?));
            if let Some((day, segment)) = parsed
                && (first..=last).contains(&day)
            {
                let through = self.days.get(day).and_then(|state| state.through);
                if segment.is_none_or(|n| Some(n) > through) {
                    files.push((day.to_string(), segment, path));
                }
            }
        }
        // `None`, the compacted day, sorts before every segment.
        files.sort();
        Ok(files)
    }

    fn append(&mut self, points: &[Point]) -> Result<(), Error> {
        let fault = self.fault();
        let mut by_day: BTreeMap<u64, Vec<&Point>> = BTreeMap::new();
        for point in points {
            by_day
                .entry(point.time_unix_nano / NANOS_PER_DAY)
                .or_default()
                .push(point);
        }
        for (day, points) in by_day {
            let name = day_name(day);
            let state = self.days.entry(name.clone()).or_default();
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
                if !state.series.contains_key(&row.series) && added.insert(row.series) {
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
            record.key = codec::hash(&record.encode_to_vec());
            if state.keys.contains(&record.key) {
                continue;
            }
            record.series = new_series;
            let wal = match &mut state.wal {
                Some(wal) => wal,
                none => {
                    let path = self.dir.join(format!("{name}.{}.wal", state.next));
                    let file = OpenOptions::new().append(true).create(true).open(path)?;
                    sync_dir(&self.dir)?;
                    none.insert(file)
                }
            };
            wal::append(wal, &record, fault)?;
            state.buffer(record);
        }
        while self.days.values().map(|day| day.bytes).sum::<usize>() >= self.flush_bytes {
            let largest = self.days.iter().max_by_key(|(_, day)| day.bytes);
            let Some(largest) = largest.map(|(name, _)| name.clone()) else {
                break;
            };
            self.flush_day(&largest)?;
        }
        Ok(())
    }

    fn flush_days(&mut self, before: &str) -> Result<(), Error> {
        let days = self.days.keys().filter(|day| day.as_str() < before);
        let days: Vec<String> = days.cloned().collect();
        days.iter().try_for_each(|day| self.flush_day(day))
    }

    fn flush_day(&mut self, name: &str) -> Result<(), Error> {
        let fault = self.fault();
        let Some(day) = self.days.get_mut(name) else {
            return Ok(());
        };
        if day.rows.is_empty() {
            return Ok(());
        }
        let Day { series, rows, .. } = &*day;
        let mut ordered: Vec<&Series> = series.values().collect();
        ordered.sort_unstable_by_key(|series| (&series.name, series.id));
        let ranks: HashMap<i64, usize> = ordered.iter().map(|s| s.id).zip(0..).collect();
        // The index comes last, so equal times keep their arrival order.
        let mut sorted = Vec::with_capacity(rows.len());
        for (index, row) in rows.iter().enumerate() {
            let rank = ranks
                .get(&row.series)
                .ok_or(Error::Corrupt("row without a Series"))?;
            sorted.push((*rank, row.time, index));
        }
        sorted.sort_unstable();
        let path = self.dir.join(format!("{name}.{}.seg.parquet", day.next));
        let tmp = path.with_extension("parquet.tmp");
        let mut writer =
            SegmentWriter::create(&tmp, self.page_rows, self.group_rows, self.group_bytes)?;
        for (rank, _, index) in sorted {
            writer.push(ordered[rank], rows[index].clone())?;
        }
        let segment = writer.finish(&day.buffered_keys, None)?;
        fault()?;
        segment.sync_all()?;
        fs::rename(&tmp, &path)?;
        // Readers now find the segment, so the buffer must not hold the same rows.
        day.series.clear();
        day.rows = Vec::new();
        fault()?;
        sync_dir(&self.dir)?;
        let wal = self.dir.join(format!("{name}.{}.wal", day.next));
        day.next += 1;
        day.wal = None;
        day.buffered_keys.clear();
        day.bytes = 0;
        fs::remove_file(wal)?;
        self.flushes += 1;
        Ok(())
    }
}

/// The day of a file this store owns, and whether it holds data rather than leftovers. The
/// directory is shared with the `SQLite` adapter, so any other name is not ours.
fn owned_file(name: &str) -> Option<(u64, bool)> {
    let (stem, data) = match name.strip_suffix(".tmp") {
        Some(stem) => (stem, false),
        None => (name, true),
    };
    let day = match parquet_file(stem) {
        Some((day, _)) => day,
        None => match stem.split('.').collect::<Vec<_>>()[..] {
            [day, n, "wal"] if data && n.parse::<u64>().is_ok() => day,
            _ => return None,
        },
    };
    Some((codec::day_index(day)?, data))
}

/// Each day with a file in the store under `root`, ascending.
pub fn stored_days(root: &Path) -> Result<Vec<StoredDay>, Error> {
    let entries = match fs::read_dir(root.join("metrics")) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err.into()),
    };
    let mut days: BTreeMap<u64, bool> = BTreeMap::new();
    for entry in entries {
        if let Some((day, data)) = entry?.file_name().to_str().and_then(owned_file) {
            *days.entry(day).or_default() |= data;
        }
    }
    let days = days.into_iter();
    Ok(days
        .map(|(day, has_main)| StoredDay { day, has_main })
        .collect())
}

/// Bytes of the files of the store under `root`.
pub fn stored_bytes(root: &Path) -> Result<u64, Error> {
    let entries = match fs::read_dir(root.join("metrics")) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(err) => return Err(err.into()),
    };
    let mut bytes = 0;
    for entry in entries {
        let entry = entry?;
        if entry.file_name().to_str().and_then(owned_file).is_none() {
            continue;
        }
        match entry.metadata() {
            Ok(meta) => bytes += meta.len(),
            // A flush or a merge removed it.
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err.into()),
        }
    }
    Ok(bytes)
}

/// Deletes a day of the store under `root`, which must not be open. Fails with `Error::Locked`
/// while another process has it open.
pub fn drop_day(root: &Path, day: u64) -> Result<(), Error> {
    // The lock refuses a second caller of this process too.
    static DROPPING: Mutex<()> = Mutex::new(());
    let _dropping = DROPPING.lock().map_err(|_| Error::Refused)?;
    let dir = root.join("metrics");
    if !dir.try_exists()? {
        return Ok(());
    }
    let _lock = lock(&dir)?;
    remove_day(&dir, day, || Ok(()))
}

/// Removes the WALs and segments of a day, then `D.parquet`. The sync between them keeps a
/// crash from bringing back a file that only `D.parquet` marks as already merged.
fn remove_day(dir: &Path, day: u64, fault: Fault) -> Result<(), Error> {
    let day_file = dir.join(format!("{}.parquet", day_name(day)));
    let remove = |path: &Path| fault().and_then(|()| fs::remove_file(path));
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        let name = path.file_name().and_then(|name| name.to_str());
        let owned = name.and_then(owned_file);
        if owned.is_some_and(|(of, _)| of == day) && path != day_file {
            remove(&path)?;
        }
    }
    fault()?;
    sync_dir(dir)?;
    if day_file.try_exists()? {
        remove(&day_file)?;
        fault()?;
        sync_dir(dir)?;
    }
    Ok(())
}

fn query_error(err: Error) -> QueryError {
    match err {
        Error::Query(err) => err,
        Error::Refused => QueryError::StorageUnavailable,
        err => QueryError::ReadFailed(err.into()),
    }
}
