//! Merges the newest files of a day into a larger segment, or all of them into `D.parquet`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use tinyobserve_telemetry::DayIdentity;

use crate::footer::{self, Compacted, Merged};
use crate::kind::{Inner, Kind};
use crate::{ConvertError, Error, Fault, ParquetStore, caught, sync_dir};

/// What the merge of one day needs, copied from the store so that it runs unlocked.
struct Merge {
    day: String,
    /// The newest live files of the day, in arrival order.
    inputs: Vec<(Option<u64>, PathBuf)>,
    /// The day file, or the last input, which the new file replaces.
    path: PathBuf,
    merged: Merged,
    page_rows: usize,
    group_rows: usize,
    group_bytes: usize,
    fault: Fault,
}

impl<K: Kind> ParquetStore<K> {
    /// Merges the files `newest` picks when they hold `at_least` segments, or without a number
    /// every file of a day with a segment. The caller holds `merging`, so no other call removes
    /// the files of a `Merge`.
    pub(crate) fn merge_days(&self, at_least: Option<usize>, before: &str) -> Result<usize, Error> {
        let merges = self.merges(at_least, before)?;
        let mut first = Ok(());
        for merge in &merges {
            let tmp = merge.path.with_extension("parquet.tmp");
            let committed = caught(K::SIGNAL, || merge.write::<K>(&tmp)).and_then(|()| {
                #[cfg(test)]
                self.pause();
                self.commit(merge, &tmp)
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

    fn merges(&self, at_least: Option<usize>, before: &str) -> Result<Vec<Merge>, Error> {
        let inner = self.inner.lock().map_err(|_| Error::Refused(K::SIGNAL))?;
        if inner.failed {
            return Err(Error::Refused(K::SIGNAL));
        }
        let mut days: BTreeMap<String, Vec<(Option<u64>, PathBuf)>> = BTreeMap::new();
        // Every day name sorts between these bounds.
        for (day, segment, path) in inner.parquet_files("0", ":")? {
            days.entry(day).or_default().push((segment, path));
        }
        let mut merges = Vec::new();
        for (day, mut inputs) in days {
            // The last file is the highest segment, if the day has one.
            let Some((Some(through), last)) = inputs.last().cloned() else {
                continue;
            };
            if day.as_str() >= before {
                continue;
            }
            let start = at_least.map_or(0, |_| newest(&inputs));
            let older = inputs[..start].last().map(|(segment, _)| *segment);
            let inputs = inputs.split_off(start);
            let segments = inputs.iter().filter(|(segment, _)| segment.is_some());
            // A segment merged alone would only be written again.
            if segments.count() < at_least.unwrap_or(1) || (start > 0 && inputs.len() == 1) {
                continue;
            }
            let (path, replaces) = match older {
                None => {
                    let path = inner.dir.join(format!("{day}.parquet"));
                    let converted = inner.days.get(&day).and_then(|day| day.converted);
                    (path, Merged::Through(Compacted { through, converted }))
                }
                Some(older) => {
                    let through = || inner.days.get(&day)?.through;
                    (
                        last,
                        Merged::From(older.or_else(through).map_or(0, |n| n + 1)),
                    )
                }
            };
            merges.push(Merge::new(&inner, day, inputs, path, replaces));
        }
        Ok(merges)
    }

    /// Puts the `temporary` segments of a converted day, then its live files, into `D.parquet`,
    /// which records the day as `source`. The caller holds `merging`.
    pub(crate) fn merge_converted<E: std::error::Error + 'static>(
        &self,
        day: &str,
        temporary: &[PathBuf],
        source: DayIdentity,
    ) -> Result<(), ConvertError<E>> {
        self.write(|inner| inner.flush_day(day))?;
        let (merge, through, live) = self.write(|inner| {
            let next = inner.days.get(day).map_or(0, |day| day.next);
            let through = next.saturating_sub(1);
            // Numbered, so that the commit removes them. Metrics keep the first of equal times,
            // so they come first.
            let mut inputs: Vec<_> = temporary.iter().map(|p| (Some(0), p.clone())).collect();
            let mut live = 0;
            for (_, segment, path) in inner.parquet_files(day, day)? {
                live += footer::rows(&path)?;
                inputs.push((segment, path));
            }
            let path = inner.dir.join(format!("{day}.parquet"));
            let converted = Some(source);
            let merged = Merged::Through(Compacted { through, converted });
            let merge = Merge::new(inner, day.to_string(), inputs, path, merged);
            Ok((merge, through, live))
        })?;
        let tmp = merge.path.with_extension("parquet.tmp");
        // ponytail: metrics merge every temporary segment at once, about 0.5 MB more memory per
        // 16 MiB of buffered points. Merge them in groups if a day ever outgrows the host.
        caught(K::SIGNAL, || merge.write::<K>(&tmp))?;
        #[cfg(test)]
        self.pause();
        let total = footer::rows(&tmp)?;
        if total != source.rows + live {
            return Err(ConvertError::Mismatch {
                rows: source.rows + live,
                written: total,
            });
        }
        self.commit(&merge, &tmp)?;
        // Later appends go above `through`, or `open` would take their WAL for a merged one.
        self.write(|inner| {
            let day = inner.days.entry(merge.day.clone()).or_default();
            // As a reopen would: metrics then know the Batch keys of the converted rows, and logs and
            // traces number later rows after them.
            K::load(&mut day.state, &merge.path)?;
            day.next = through + 1;
            day.wal = None;
            Ok(())
        })?;
        Ok(())
    }

    /// Puts the written file in place of its inputs.
    fn commit(&self, merge: &Merge, tmp: &Path) -> Result<(), Error> {
        let mut inner = self.inner.lock().map_err(|_| Error::Refused(K::SIGNAL))?;
        if inner.failed {
            return Err(Error::Refused(K::SIGNAL));
        }
        fs::rename(tmp, &merge.path)?;
        // Committed: a failure from here on leaves the store refusing writes.
        inner.failed = true;
        let day = inner.days.entry(merge.day.clone()).or_default();
        match (merge.merged, merge.inputs.last()) {
            (Merged::Through(compacted), _) => {
                day.through = Some(compacted.through);
                day.converted = compacted.converted;
            }
            (Merged::From(from), Some((Some(n), _))) => day.replaced = from..*n,
            (Merged::From(_), _) => {}
        }
        // Those of the files just replaced.
        day.probes.clear();
        (merge.fault)()?;
        sync_dir(&inner.dir)?;
        for (segment, path) in &merge.inputs {
            if segment.is_some() && *path != merge.path {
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
    fn new<K: Kind>(
        inner: &Inner<K>,
        day: String,
        inputs: Vec<(Option<u64>, PathBuf)>,
        path: PathBuf,
        merged: Merged,
    ) -> Self {
        Self {
            day,
            inputs,
            path,
            merged,
            page_rows: inner.compact_page_rows,
            group_rows: inner.group_rows,
            group_bytes: inner.group_bytes,
            fault: inner.fault(),
        }
    }

    fn write<K: Kind>(&self, tmp: &Path) -> Result<(), Error> {
        // Of the inputs only: with those of the whole day, a merged segment could be too large
        // for the next segments to ever reach its size.
        let mut state = K::State::default();
        for (_, path) in &self.inputs {
            K::load(&mut state, path)?;
        }
        let file = K::merge(
            &self.inputs,
            &K::footer(&state),
            self.merged,
            tmp,
            self.page_rows,
            self.group_rows,
            self.group_bytes,
        )?;
        (self.fault)()?;
        file.sync_all()?;
        Ok(())
    }
}

/// Where the files to merge start: from the newest one back, as long as the next one is not
/// much larger than those after it together. A row is so rewritten a logarithmic number of times.
fn newest(files: &[(Option<u64>, PathBuf)]) -> usize {
    let (mut start, mut bytes) = (files.len(), 0);
    for (_, path) in files.iter().rev() {
        // The merge fails on a file that cannot be read, and names it.
        let size = fs::metadata(path).map_or(0, |file| file.len());
        // The quarter is for segments of one size, which compress a little differently.
        if start < files.len() && size > bytes + bytes / 4 {
            break;
        }
        start -= 1;
        bytes += size;
    }
    start
}
