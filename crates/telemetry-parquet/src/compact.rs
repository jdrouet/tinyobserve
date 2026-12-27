//! Merges `D.parquet` and the segments of a day into a new `D.parquet`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use crate::kind::Kind;
use crate::{Error, Fault, ParquetStore, caught, sync_dir};

/// Held while a merged file is written, by one store of the process at a time, so that the memory
/// of their merges does not add up. No other lock is taken under it.
pub(crate) static WRITING: Mutex<()> = Mutex::new(());

/// What the merge of one day needs, copied from the store so that it runs unlocked.
struct Merge<K: Kind> {
    day: String,
    dir: PathBuf,
    /// The live files of the day in arrival order.
    inputs: Vec<(Option<u64>, PathBuf)>,
    /// The highest segment among them.
    through: u64,
    /// Covers every row of the day. Those outside the inputs are durable elsewhere.
    footer: K::Footer,
    page_rows: usize,
    group_rows: usize,
    group_bytes: usize,
    fault: Fault,
}

impl<K: Kind> ParquetStore<K> {
    /// The caller holds `merging`, so no other call removes the files of a `Merge`.
    pub(crate) fn merge_days(&self, at_least: usize, before: &str) -> Result<usize, Error> {
        let merges = self.merges(at_least, before)?;
        let mut first = Ok(());
        for merge in &merges {
            let path = merge.dir.join(format!("{}.parquet", merge.day));
            let tmp = path.with_extension("parquet.tmp");
            let committed = caught(K::SIGNAL, || merge.write(&tmp)).and_then(|()| {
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

    fn merges(&self, at_least: usize, before: &str) -> Result<Vec<Merge<K>>, Error> {
        let inner = self.inner.lock().map_err(|_| Error::Refused(K::SIGNAL))?;
        if inner.failed {
            return Err(Error::Refused(K::SIGNAL));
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
            let footer = K::footer(inner.days.get(&day).map(|state| &state.state));
            Some(Merge {
                day,
                dir: inner.dir.clone(),
                inputs,
                through,
                footer,
                page_rows: inner.compact_page_rows,
                group_rows: inner.group_rows,
                group_bytes: inner.group_bytes,
                fault: inner.fault(),
            })
        });
        Ok(merges.collect())
    }

    /// Puts the written file in place of its inputs.
    fn commit(&self, merge: &Merge<K>, tmp: &Path, path: &Path) -> Result<(), Error> {
        let mut inner = self.inner.lock().map_err(|_| Error::Refused(K::SIGNAL))?;
        if inner.failed {
            return Err(Error::Refused(K::SIGNAL));
        }
        fs::rename(tmp, path)?;
        // Committed: a failure from here on leaves the store refusing writes.
        inner.failed = true;
        let day = inner.days.entry(merge.day.clone()).or_default();
        day.through = Some(merge.through);
        // Those of the files just replaced.
        day.probes.clear();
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

impl<K: Kind> Merge<K> {
    fn write(&self, tmp: &Path) -> Result<(), Error> {
        // It guards no data, so a merge that panicked does not stop the next ones.
        let _writing = WRITING.lock().unwrap_or_else(PoisonError::into_inner);
        let file = K::merge(
            &self.inputs,
            &self.footer,
            self.through,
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
