//! Storage in Parquet files, one set per UTC day in a folder per signal: `D.N.wal` logs
//! appends, `D.N.seg.parquet` holds flushed WAL `N`, `D.parquet` is a compacted day holding the
//! segments numbered up to its `through`. A merged segment holds those from its `from`.

mod compact;
mod convert;
mod footer;
mod kind;
mod logs;
mod metrics;
mod rows;
mod store;
#[cfg(test)]
mod tests;
mod traces;
mod wal;
mod walk;
mod wire;

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::ops::Range;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use tinyobserve_telemetry::{QueryError, Signal, StoredDay, day_name};

use footer::Merged;
use kind::{Day, Inner, Kind};

pub use convert::{Conversion, ConvertError};
pub use logs::{ParquetLogHandle, ParquetLogStore};
pub use metrics::{ParquetMetricHandle, ParquetMetricStore};
pub use traces::{ParquetTraceHandle, ParquetTraceStore};

const NANOS_PER_DAY: u64 = 86_400 * 1_000_000_000;
/// Estimated size of the buffers of all days at which the largest one is flushed.
const FLUSH_BYTES: usize = 16 * 1024 * 1024;
/// The statement deadline of the `SQLite` adapter, here for a whole read.
const DEADLINE: Duration = Duration::from_secs(10);

/// Sorts after every day name.
const ALL_DAYS: &str = ":";

/// Runs before each sync and removal of a write, so that a test can fail it.
type Fault = fn() -> std::io::Result<()>;

/// `range` as inclusive bounds, `None` when no time a `SQLite` day file can hold lies in it.
fn window(range: Range<u64>) -> Option<(u64, u64)> {
    let end = range.end.min(i64::MAX as u64 + 1);
    (range.start < end).then(|| (range.start, end - 1))
}

/// Says whether a read has to stop.
type Check<'a> = &'a dyn Fn() -> Result<(), Error>;

/// Fails once the caller is gone, or `limit` from now.
fn watch(limit: Duration, cancelled: &dyn Fn() -> bool) -> impl Fn() -> Result<(), Error> {
    let end = Instant::now() + limit;
    move || {
        if cancelled() {
            Err(Error::Cancelled)
        } else if Instant::now() >= end {
            Err(QueryError::TimedOut.into())
        } else {
            Ok(())
        }
    }
}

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
    #[error("corrupt {} storage: {}", .0.as_str(), .1)]
    Corrupt(Signal, &'static str),
    /// The caller of a read stopped waiting. A read answers it with an empty result.
    #[error("the read was cancelled")]
    Cancelled,
    /// Two processes would merge and remove each other's files.
    #[error("another process has the {} store in {} open", noun(*.0), .1.display())]
    Locked(Signal, PathBuf),
    /// An earlier write failed, so what is on disk is unknown until the store is reopened.
    #[error("the {} store refuses writes after a failed write", noun(*.0))]
    Refused(Signal),
}

/// The signal as messages call its store.
fn noun(signal: Signal) -> &'static str {
    match signal {
        Signal::Logs => "log",
        Signal::Metrics => "metric",
        Signal::Traces => "trace",
    }
}

/// The store of one signal. Calls block and are serialised, except that they go on during a
/// merge.
pub struct ParquetStore<K: Kind> {
    inner: Mutex<Inner<K>>,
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
    .filter(|(day, _)| day_index(day).is_some())
}

/// The day whose name is `name`.
fn day_index(name: &str) -> Option<u64> {
    let mut parts = name.splitn(3, '-').map(|part| part.parse::<u64>().ok());
    let (year, month, day) = (parts.next()??, parts.next()??, parts.next()??);
    if !(1970..=9999).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // The inverse of `day_name`, with the year starting in March.
    let year = year - u64::from(month <= 2);
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let day_of_era = year % 400 * 365 + year % 400 / 4 - year % 400 / 100 + day_of_year;
    let index = (year / 400 * 146_097 + day_of_era).checked_sub(719_468)?;
    (day_name(index) == name).then_some(index)
}

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;

fn fnv(hash: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(hash, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

fn hash(bytes: &[u8]) -> u64 {
    fnv(FNV_OFFSET, bytes)
}

/// Takes the lock of the one process that may change the files of `dir`, until it is closed.
fn lock(dir: &Path, signal: Signal) -> Result<File, Error> {
    let path = dir.join("lock");
    let file = OpenOptions::new().append(true).create(true).open(path)?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(Error::Locked(signal, dir.to_owned())),
        Err(TryLockError::Error(err)) => Err(err.into()),
    }
}

/// Names the file that keeps the store from opening, for the operator to move away.
fn unreadable(path: &Path) -> impl Fn(&Error) {
    move |err| eprintln!("cannot read {}: {err}", path.display())
}

/// Runs a read of Parquet files, some of which make the `parquet` crate panic when damaged.
/// A panic with the store locked still poisons it, which ends the process.
fn caught<T>(signal: Signal, read: impl FnOnce() -> Result<T, Error>) -> Result<T, Error> {
    catch_unwind(AssertUnwindSafe(read)).unwrap_or(Err(Error::Corrupt(signal, "a read panicked")))
}

fn sync_dir(dir: &Path) -> Result<(), Error> {
    Ok(File::open(dir)?.sync_all()?)
}

impl<K: Kind> ParquetStore<K> {
    /// Opens the store under `root`, recovering what a crash left behind.
    pub fn open(root: &Path) -> Result<Self, Error> {
        let dir = root.join(K::SIGNAL.as_str());
        fs::create_dir_all(&dir)?;
        let lock = lock(&dir, K::SIGNAL)?;
        sync_dir(root)?;
        let mut days: BTreeMap<String, Day<K>> = BTreeMap::new();
        let mut wals = Vec::new();
        let mut segments = Vec::new();
        // The segments that a merged one replaces, without its own number.
        let mut replaced: Vec<(String, Range<u64>)> = Vec::new();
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
                let state = days.entry(day.to_string()).or_default();
                let merged = K::load(&mut state.state, &path).inspect_err(unreadable(&path))?;
                // It says which segments to delete.
                let through = match (segment, merged) {
                    (None, Some(Merged::Through(compacted))) => {
                        state.converted = compacted.converted;
                        Some(compacted.through)
                    }
                    (Some(_), None) => None,
                    (Some(n), Some(Merged::From(from))) => {
                        replaced.push((day.to_string(), from..n));
                        None
                    }
                    _ => {
                        return Err(Error::Corrupt(K::SIGNAL, "footer metadata"))
                            .inspect_err(unreadable(&path));
                    }
                };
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
        let merged = |days: &BTreeMap<String, Day<K>>, name: &str, n: u64| {
            days.get(name).is_some_and(|state| Some(n) <= state.through)
                || replaced
                    .iter()
                    .any(|(day, of)| day == name && of.contains(&n))
        };
        let mut flushed = HashSet::new();
        for (day, n, path) in segments {
            if merged(&days, &day, n) {
                fs::remove_file(path)?;
            } else {
                flushed.insert((day, n));
            }
        }
        for (day, n, path) in wals {
            if merged(&days, &day, n) || flushed.contains(&(day.clone(), n)) {
                fs::remove_file(&path)?;
                continue;
            }
            let (file, records) = wal::replay(&path).inspect_err(unreadable(&path))?;
            let state = days.entry(day).or_default();
            if state.wal.is_some() {
                return Err(Error::Corrupt(K::SIGNAL, "two live WALs for one day"));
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
                page_rows: K::SEGMENT_PAGE_ROWS,
                compact_page_rows: K::COMPACT_PAGE_ROWS,
                group_rows: K::GROUP_ROWS,
                group_bytes: K::GROUP_BYTES,
                limits: K::Limits::default(),
                flushes: 0,
                deadline: DEADLINE,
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

    fn append_batch(&self, batch: K::Batch) -> Result<(), Error> {
        self.write(|inner| inner.append(batch))
    }

    /// Whether a write failed, or panicked, so that no more are taken.
    pub(crate) fn failed(&self) -> bool {
        self.inner.lock().map_or(true, |inner| inner.failed)
    }

    /// `append_batch`, saying whether it wrote a segment.
    pub(crate) fn append_flushing(&self, batch: K::Batch) -> Result<bool, Error> {
        self.write(|inner| {
            let before = inner.flushes;
            inner.append(batch)?;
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
        let _merging = self.merging.lock().map_err(|_| Error::Refused(K::SIGNAL))?;
        self.write(|inner| inner.flush_days(before))?;
        self.merge_days(None, before)?;
        Ok(())
    }

    /// Deletes a day. No merge runs meanwhile, so none can write it back.
    pub(crate) fn drop_day(&self, day: u64) -> Result<(), Error> {
        let _merging = self.merging.lock().map_err(|_| Error::Refused(K::SIGNAL))?;
        // A day half removed must not be appended to, so a failure refuses later writes.
        self.write(|inner| {
            remove_day(&inner.dir, day, inner.fault())?;
            inner.days.remove(&day_name(day));
            Ok(())
        })
    }

    /// Merges, without flushing, the newest files of each day once they hold `at_least`
    /// segments, leaving out those much larger. Returns the number of merges. Other calls go on
    /// meanwhile.
    pub fn merge_segments(&self, at_least: usize) -> Result<usize, Error> {
        let _merging = self.merging.lock().map_err(|_| Error::Refused(K::SIGNAL))?;
        self.merge_days(Some(at_least.max(1)), ALL_DAYS)
    }

    fn write<T>(&self, run: impl FnOnce(&mut Inner<K>) -> Result<T, Error>) -> Result<T, Error> {
        let mut inner = self.inner.lock().map_err(|_| Error::Refused(K::SIGNAL))?;
        if inner.failed {
            return Err(Error::Refused(K::SIGNAL));
        }
        let result = run(&mut inner);
        inner.failed = result.is_err();
        result
    }
}

impl<K: Kind> Inner<K> {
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
                let state = self.days.get(day);
                let merged = |n| {
                    state.is_some_and(|day| Some(n) <= day.through || day.replaced.contains(&n))
                };
                if !segment.is_some_and(merged) {
                    files.push((day.to_string(), segment, path));
                }
            }
        }
        // `None`, the compacted day, sorts before every segment.
        files.sort();
        Ok(files)
    }

    fn append(&mut self, batch: K::Batch) -> Result<(), Error> {
        K::append(self, batch)?;
        while self.days.values().map(|day| day.bytes).sum::<usize>() >= self.flush_bytes {
            let largest = self.days.iter().max_by_key(|(_, day)| day.bytes);
            let Some(largest) = largest.map(|(name, _)| name.clone()) else {
                break;
            };
            self.flush_day(&largest)?;
        }
        Ok(())
    }

    /// Makes the part of a Batch for the day `name` durable, then buffers it.
    fn log(&mut self, name: &str, record: K::Record) -> Result<(), Error> {
        let fault = self.fault();
        let state = self.days.entry(name.to_string()).or_default();
        let wal = match &mut state.wal {
            Some(wal) => wal,
            none => {
                let path = self.dir.join(format!("{name}.{}.wal", state.next));
                let file = OpenOptions::new().append(true).create(true).open(path)?;
                sync_dir(&self.dir)?;
                none.insert(file)
            }
        };
        wal::append(wal, &record, fault, K::SIGNAL)?;
        state.buffer(record);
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
        if K::is_empty(&day.buffer) {
            return Ok(());
        }
        let path = self.dir.join(format!("{name}.{}.seg.parquet", day.next));
        let tmp = path.with_extension("parquet.tmp");
        let segment = K::write_segment(
            &day.buffer,
            &tmp,
            self.page_rows,
            self.group_rows,
            self.group_bytes,
        )?;
        fault()?;
        segment.sync_all()?;
        fs::rename(&tmp, &path)?;
        // Readers now find the segment, so the buffer must not hold the same rows.
        day.buffer = K::Buffer::default();
        fault()?;
        sync_dir(&self.dir)?;
        let wal = self.dir.join(format!("{name}.{}.wal", day.next));
        day.next += 1;
        day.wal = None;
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
    Some((day_index(day)?, data))
}

/// Each day with a file in the store under `root`, ascending.
pub fn stored_days(root: &Path, signal: Signal) -> Result<Vec<StoredDay>, Error> {
    let entries = match fs::read_dir(root.join(signal.as_str())) {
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
pub fn stored_bytes(root: &Path, signal: Signal) -> Result<u64, Error> {
    let entries = match fs::read_dir(root.join(signal.as_str())) {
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
pub fn drop_day(root: &Path, signal: Signal, day: u64) -> Result<(), Error> {
    // The lock refuses a second caller of this process too.
    static DROPPING: Mutex<()> = Mutex::new(());
    let _dropping = DROPPING.lock().map_err(|_| Error::Refused(signal))?;
    let dir = root.join(signal.as_str());
    if !dir.try_exists()? {
        return Ok(());
    }
    let _lock = lock(&dir, signal)?;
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
        Error::Refused(_) => QueryError::StorageUnavailable,
        err => QueryError::ReadFailed(err.into()),
    }
}
