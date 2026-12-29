//! Merges the newest files of a day into a larger segment, or all of them into `D.parquet`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::footer::Merged;
use crate::kind::Kind;
use crate::{Error, Fault, ParquetStore, caught, sync_dir};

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
                    (path, Merged::Through(through))
                }
                Some(older) => {
                    let through = || inner.days.get(&day)?.through;
                    (
                        last,
                        Merged::From(older.or_else(through).map_or(0, |n| n + 1)),
                    )
                }
            };
            merges.push(Merge {
                day,
                inputs,
                path,
                merged: replaces,
                page_rows: inner.compact_page_rows,
                group_rows: inner.group_rows,
                group_bytes: inner.group_bytes,
                fault: inner.fault(),
            });
        }
        Ok(merges)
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
            (Merged::Through(through), _) => day.through = Some(through),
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
