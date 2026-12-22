//! Merges `D.parquet` and the segments of a day into a new `D.parquet`.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::path::{Path, PathBuf};

use crate::codec::{self, Series};
use crate::read::{Order, SegmentFile, SharedSeries, file_cursors, merge};
use crate::segment::SegmentWriter;
use crate::{Error, Inner, sync_dir};

impl Inner {
    pub(crate) fn compact_days(&mut self) -> Result<(), Error> {
        let mut days: BTreeMap<String, Vec<(Option<u64>, PathBuf)>> = BTreeMap::new();
        // Every day name sorts between these bounds.
        for (day, segment, path) in self.parquet_files("0", ":")? {
            days.entry(day).or_default().push((segment, path));
        }
        for (day, inputs) in days {
            self.compact_day(&day, &inputs)?;
        }
        Ok(())
    }

    /// `inputs` are the live files of `day` in arrival order.
    fn compact_day(&mut self, day: &str, inputs: &[(Option<u64>, PathBuf)]) -> Result<(), Error> {
        // The last input is the highest segment, if the day has any.
        let Some(through) = inputs.last().and_then(|(segment, _)| *segment) else {
            return Ok(());
        };
        let path = self.dir.join(format!("{day}.parquet"));
        let tmp = path.with_extension("parquet.tmp");
        let written = self
            .merge_into(&tmp, day, inputs, through)
            .and_then(|()| Ok(fs::rename(&tmp, &path)?));
        if let Err(err) = written {
            // Best effort: `open` removes what stays.
            let _ = fs::remove_file(&tmp);
            return Err(err);
        }
        // Committed: a failure from here on leaves the store refusing writes.
        self.failed = true;
        self.days.entry(day.to_string()).or_default().through = Some(through);
        sync_dir(&self.dir)?;
        for (segment, path) in inputs {
            if segment.is_some() {
                fs::remove_file(path)?;
            }
        }
        self.failed = false;
        Ok(())
    }

    fn merge_into(
        &self,
        tmp: &Path,
        day: &str,
        inputs: &[(Option<u64>, PathBuf)],
        through: u64,
    ) -> Result<(), Error> {
        let mut shared = SharedSeries::new();
        let mut files = inputs
            .iter()
            .map(|(_, path)| SegmentFile::open(File::open(path)?, None, &mut shared))
            .collect::<Result<Vec<_>, Error>>()?;
        // The order of the rows in every input, so their readers only move forward.
        let mut ordered: Vec<&Series> = shared.values().collect();
        ordered.sort_by(|a, b| (&a.name, a.id).cmp(&(&b.name, b.id)));
        let mut writer = SegmentWriter::create(
            tmp,
            self.compact_page_rows,
            self.group_rows,
            self.group_bytes,
        )?;
        let order = Order::Forward {
            start: 0,
            last: u64::MAX,
        };
        for series in ordered {
            let kind = codec::metric_kind(series)?;
            merge(file_cursors(&mut files, series.id, kind)?, order, |row| {
                writer.push(series, row)?;
                Ok(true)
            })?;
        }
        // The buffer is flushed, so the day's keys are those of the inputs.
        let keys: Vec<u64> = self
            .days
            .get(day)
            .map(|state| state.keys.iter().copied().collect())
            .unwrap_or_default();
        writer.finish(&keys, Some(through))?.sync_all()?;
        Ok(())
    }
}
