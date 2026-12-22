//! Metric storage in Parquet files, one set per UTC day under `metrics/`: `D.N.wal` logs
//! appends, `D.N.seg.parquet` holds flushed WAL `N`, `D.parquet` is a compacted day.

mod codec;
mod segment;
#[cfg(test)]
mod tests;
mod wal;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use prost::Message;
use tinyobserve_telemetry::Point;

use codec::{Keys, Record, Row, Series};
use segment::SegmentWriter;

const NANOS_PER_DAY: u64 = 86_400 * 1_000_000_000;
/// Estimated size of the buffers of all days at which the largest one is flushed.
const FLUSH_BYTES: usize = 16 * 1024 * 1024;
const SEGMENT_PAGE_ROWS: usize = 1024;

/// Why the store could not open, append or flush.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// A file operation failed.
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// A Parquet file could not be written or read.
    #[error(transparent)]
    Parquet(#[from] parquet::errors::ParquetError),
    /// A stored message did not decode.
    #[error(transparent)]
    Decode(#[from] prost::DecodeError),
    /// Stored data breaks an invariant of the format.
    #[error("corrupt metrics storage: {0}")]
    Corrupt(&'static str),
    /// An earlier write failed, so what is on disk is unknown until the store is reopened.
    #[error("the metric store refuses writes after a failed write")]
    Refused,
}

#[derive(Default)]
struct Day {
    /// Keys of every stored Batch part.
    keys: HashSet<u64>,
    /// Number of the current WAL.
    next: u64,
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
            self.bytes += size_of::<Row>() + blob + row.bounds.as_ref().map_or(0, Vec::len);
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
    failed: bool,
}

/// The metric store. Calls block and are serialised.
pub struct ParquetMetricStore {
    inner: Mutex<Inner>,
}

fn sync_dir(dir: &Path) -> Result<(), Error> {
    Ok(File::open(dir)?.sync_all()?)
}

impl ParquetMetricStore {
    /// Opens the store under `root`, recovering what a crash left behind.
    pub fn open(root: &Path) -> Result<Self, Error> {
        let dir = root.join("metrics");
        fs::create_dir_all(&dir)?;
        sync_dir(root)?;
        let mut days: BTreeMap<String, Day> = BTreeMap::new();
        let mut wals = Vec::new();
        let mut segments = HashSet::new();
        for entry in fs::read_dir(&dir)? {
            let path = entry?.path();
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            let parts: Vec<&str> = name.split('.').collect();
            let (day, segment) = match parts[..] {
                [.., "tmp"] => {
                    fs::remove_file(&path)?;
                    continue;
                }
                [day, n, "wal"] => {
                    if let Ok(n) = n.parse::<u64>() {
                        wals.push((day.to_string(), n, path.clone()));
                    }
                    continue;
                }
                [day, n, "seg", "parquet"] => match n.parse::<u64>() {
                    Ok(n) => (day, Some(n)),
                    Err(_) => continue,
                },
                [day, "parquet"] => (day, None),
                _ => continue,
            };
            let keys = segment::embedded::<Keys>(&path, segment::BATCH_KEYS_KEY)?.keys;
            let state = days.entry(day.to_string()).or_default();
            state.keys.extend(keys);
            if let Some(n) = segment {
                state.next = state.next.max(n + 1);
                segments.insert((day.to_string(), n));
            }
        }
        // A segment must be durably named before the WAL it replaces is deleted.
        sync_dir(&dir)?;
        for (day, n, path) in wals {
            if segments.contains(&(day.clone(), n)) {
                fs::remove_file(&path)?;
                continue;
            }
            let (file, records) = wal::replay(&path)?;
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
                failed: false,
            }),
        })
    }

    /// Stores a Batch. On `Ok` it is durable, and an exact retry is not stored again.
    pub fn append(&self, points: Vec<Point>) -> Result<(), Error> {
        self.write(|inner| inner.append(&points))
    }

    /// Writes every buffered day to a segment.
    pub fn flush(&self) -> Result<(), Error> {
        self.write(|inner| {
            let days: Vec<String> = inner.days.keys().cloned().collect();
            days.iter().try_for_each(|day| inner.flush_day(day))
        })
    }

    fn write(&self, run: impl FnOnce(&mut Inner) -> Result<(), Error>) -> Result<(), Error> {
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
    fn append(&mut self, points: &[Point]) -> Result<(), Error> {
        let mut by_day: BTreeMap<u64, Vec<&Point>> = BTreeMap::new();
        for point in points {
            by_day
                .entry(point.time_unix_nano / NANOS_PER_DAY)
                .or_default()
                .push(point);
        }
        for (day, points) in by_day {
            let name = codec::day_name(day);
            let state = self.days.entry(name.clone()).or_default();
            let (series, rows): (Vec<Series>, Vec<Row>) =
                points.into_iter().map(codec::encode_point).unzip();
            let mut record = Record {
                points: rows,
                ..Record::default()
            };
            // Taken before the Series are added, so it depends on the Batch alone.
            record.key = codec::hash(&record.encode_to_vec());
            if state.keys.contains(&record.key) {
                continue;
            }
            let mut added = HashSet::new();
            record.series = series
                .into_iter()
                .filter(|s| !state.series.contains_key(&s.id) && added.insert(s.id))
                .collect();
            let wal = match &mut state.wal {
                Some(wal) => wal,
                none => {
                    let path = self.dir.join(format!("{name}.{}.wal", state.next));
                    let file = OpenOptions::new().append(true).create(true).open(path)?;
                    sync_dir(&self.dir)?;
                    none.insert(file)
                }
            };
            wal::append(wal, &record)?;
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

    fn flush_day(&mut self, name: &str) -> Result<(), Error> {
        let Some(day) = self.days.get_mut(name) else {
            return Ok(());
        };
        if day.rows.is_empty() {
            return Ok(());
        }
        let series = std::mem::take(&mut day.series);
        let mut rows = std::mem::take(&mut day.rows);
        // Stable, so equal keys keep their arrival order.
        rows.sort_by(|a, b| {
            (&series[&a.series].name, a.series, a.time).cmp(&(
                &series[&b.series].name,
                b.series,
                b.time,
            ))
        });
        let path = self.dir.join(format!("{name}.{}.seg.parquet", day.next));
        let tmp = path.with_extension("parquet.tmp");
        let mut writer = SegmentWriter::create(&tmp, SEGMENT_PAGE_ROWS)?;
        for row in rows {
            let series = series
                .get(&row.series)
                .ok_or(Error::Corrupt("row without a Series"))?;
            writer.push(series, row)?;
        }
        writer.finish(&day.buffered_keys)?.sync_all()?;
        fs::rename(&tmp, &path)?;
        sync_dir(&self.dir)?;
        let wal = self.dir.join(format!("{name}.{}.wal", day.next));
        day.next += 1;
        day.wal = None;
        day.buffered_keys.clear();
        day.bytes = 0;
        fs::remove_file(wal)?;
        Ok(())
    }
}
