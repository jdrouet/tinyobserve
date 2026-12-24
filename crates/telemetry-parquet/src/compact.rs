//! Merges `D.parquet` and the segments of a day into a new `D.parquet`.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::path::{Path, PathBuf};

use crate::codec::{self, Series};
use crate::read::{Order, SegmentFile, SharedSeries, file_cursors, merge};
use crate::segment::SegmentWriter;
use crate::{Error, Fault, ParquetMetricStore, sync_dir};

/// What the merge of one day needs, copied from the store so that it runs unlocked.
struct Merge {
    day: String,
    dir: PathBuf,
    /// The live files of the day in arrival order.
    inputs: Vec<(Option<u64>, PathBuf)>,
    /// The highest segment among them.
    through: u64,
    /// Every key of the day. Those of rows outside the inputs are durable elsewhere.
    keys: Vec<u64>,
    page_rows: usize,
    group_rows: usize,
    group_bytes: usize,
    fault: Fault,
}

impl ParquetMetricStore {
    /// The caller holds `merging`, so no other call removes the files of a `Merge`.
    pub(crate) fn merge_days(&self, at_least: usize, before: &str) -> Result<usize, Error> {
        let merges = self.merges(at_least, before)?;
        let mut first = Ok(());
        for merge in &merges {
            let path = merge.dir.join(format!("{}.parquet", merge.day));
            let tmp = path.with_extension("parquet.tmp");
            let committed = merge.write(&tmp).and_then(|()| {
                #[cfg(test)]
                self.pause();
                self.commit(merge, &tmp, &path)
            });
            let Err(err) = committed else {
                continue;
            };
            // Best effort: `open` removes what stays. A renamed file is no longer there.
            let _ = fs::remove_file(&tmp);
            let inputs = merge
                .inputs
                .iter()
                .map(|(_, path)| path.display().to_string());
            let inputs = inputs.collect::<Vec<_>>().join(", ");
            eprintln!("cannot merge {inputs}: {err}");
            first = first.and(Err(err));
            // A day that cannot be merged does not keep the others from it.
            if self.failed() {
                break;
            }
        }
        first.map(|()| merges.len())
    }

    fn merges(&self, at_least: usize, before: &str) -> Result<Vec<Merge>, Error> {
        let inner = self.inner.lock().map_err(|_| Error::Refused)?;
        if inner.failed {
            return Err(Error::Refused);
        }
        let mut days: BTreeMap<String, Vec<(Option<u64>, PathBuf)>> = BTreeMap::new();
        // Every day name sorts between these bounds.
        for (day, segment, path) in inner.parquet_files("0", ":")? {
            days.entry(day).or_default().push((segment, path));
        }
        let merges = days.into_iter().filter_map(|(day, inputs)| {
            let segments = inputs.iter().filter(|(segment, _)| segment.is_some());
            if day.as_str() >= before || segments.count() < at_least {
                return None;
            }
            // The last input is the highest segment.
            let through = inputs.last()?.0?;
            let keys = inner
                .days
                .get(&day)
                .map(|state| state.keys.iter().copied().collect())
                .unwrap_or_default();
            Some(Merge {
                day,
                dir: inner.dir.clone(),
                inputs,
                through,
                keys,
                page_rows: inner.compact_page_rows,
                group_rows: inner.group_rows,
                group_bytes: inner.group_bytes,
                fault: inner.fault(),
            })
        });
        Ok(merges.collect())
    }

    /// Puts the written file in place of its inputs.
    fn commit(&self, merge: &Merge, tmp: &Path, path: &Path) -> Result<(), Error> {
        let mut inner = self.inner.lock().map_err(|_| Error::Refused)?;
        if inner.failed {
            return Err(Error::Refused);
        }
        fs::rename(tmp, path)?;
        // Committed: a failure from here on leaves the store refusing writes.
        inner.failed = true;
        inner.days.entry(merge.day.clone()).or_default().through = Some(merge.through);
        (merge.fault)()?;
        sync_dir(&inner.dir)?;
        for (segment, path) in &merge.inputs {
            if segment.is_some() {
                fs::remove_file(path)?;
            }
        }
        inner.failed = false;
        Ok(())
    }

    #[cfg(test)]
    fn pause(&self) {
        let hook = self.paused.lock().unwrap().take();
        if let Some(hook) = hook {
            hook(self);
        }
    }
}

impl Merge {
    fn write(&self, tmp: &Path) -> Result<(), Error> {
        let mut shared = SharedSeries::new();
        let mut files = self
            .inputs
            .iter()
            .map(|(_, path)| SegmentFile::open(File::open(path)?, None, &mut shared))
            .collect::<Result<Vec<_>, Error>>()?;
        // The order of the rows in every input, so their readers only move forward.
        let mut ordered: Vec<&Series> = shared.values().collect();
        ordered.sort_by(|a, b| (&a.name, a.id).cmp(&(&b.name, b.id)));
        let mut writer =
            SegmentWriter::create(tmp, self.page_rows, self.group_rows, self.group_bytes)?;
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
        let file = writer.finish(&self.keys, Some(self.through))?;
        (self.fault)()?;
        file.sync_all()?;
        Ok(())
    }
}
