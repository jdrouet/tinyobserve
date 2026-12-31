//! Takes a whole day from another store, once, and records it in its day file.

use std::fs;
use std::path::PathBuf;

use tinyobserve_telemetry::{DayIdentity, day_name};

use crate::kind::Kind;
use crate::{Error, ParquetStore, footer};

/// What a conversion did with a day.
#[derive(Debug, PartialEq, Eq)]
pub enum Conversion {
    Converted,
    AlreadyConverted,
}

/// Why a day could not be converted.
#[derive(Debug, thiserror::Error)]
pub enum ConvertError<E: std::error::Error + 'static> {
    /// The other store changed the day after its conversion.
    #[error("SQLite has {found} rows and had {recorded} when the day was converted")]
    Changed { found: u64, recorded: u64 },
    /// The other store holds another day than the converted one, with as many rows.
    #[error(
        "SQLite has as many rows as when the day was converted, but their times, Batch keys or receipts differ"
    )]
    Replaced,
    /// The day file would not hold the rows of the day.
    #[error("expected {rows} rows and {written} were written")]
    Mismatch { rows: u64, written: u64 },
    /// The day could not be read.
    #[error(transparent)]
    Source(E),
    /// The Parquet store failed.
    #[error(transparent)]
    Store(#[from] Error),
}

impl<K: Kind> ParquetStore<K> {
    /// Stores the day of index `day`, which `batches` yields in full and `source` identifies,
    /// unless it was converted before. The caller appends nothing meanwhile.
    pub(crate) fn convert<B, E: std::error::Error + 'static>(
        &self,
        day: u64,
        source: DayIdentity,
        batches: impl IntoIterator<Item = Result<B, E>>,
        mut record: impl FnMut(&K::Buffer, B) -> K::Record,
    ) -> Result<Conversion, ConvertError<E>> {
        let _merging = self.merging.lock().map_err(|_| Error::Refused(K::SIGNAL))?;
        let name = day_name(day);
        let (recorded, next, dir, page_rows, group_rows, group_bytes, flush_bytes, fault) = self
            .write(|inner| {
                let day = inner.days.get(&name);
                Ok((
                    day.and_then(|day| day.converted),
                    day.map_or(0, |day| day.next),
                    inner.dir.clone(),
                    inner.page_rows,
                    inner.group_rows,
                    inner.group_bytes,
                    inner.flush_bytes,
                    inner.fault(),
                ))
            })?;
        if let Some(recorded) = recorded {
            return if recorded == source {
                Ok(Conversion::AlreadyConverted)
            } else if recorded.rows != source.rows {
                Err(ConvertError::Changed {
                    found: source.rows,
                    recorded: recorded.rows,
                })
            } else {
                Err(ConvertError::Replaced)
            };
        }
        let rows = source.rows;
        // Numbered from `next + 1`: the flush of the live WAL writes number `next`.
        let segment = |n| dir.join(format!("{name}.{n}.seg.parquet.tmp"));
        let mut temporary: Vec<PathBuf> = Vec::new();
        let result = (|| {
            let mut buffer = K::Buffer::default();
            let (mut bytes, mut written) = (0, 0);
            for batch in batches.into_iter().map(Some).chain([None]) {
                let last = batch.is_none();
                if let Some(batch) = batch {
                    let record = record(&buffer, batch.map_err(ConvertError::Source)?);
                    bytes += K::buffer(&mut K::State::default(), &mut buffer, record);
                }
                if bytes >= flush_bytes || last && !K::is_empty(&buffer) {
                    let path = segment(next + 1 + temporary.len() as u64);
                    temporary.push(path.clone());
                    K::write_segment(&buffer, &path, page_rows, group_rows, group_bytes)?;
                    fault().map_err(Error::from)?;
                    written += footer::rows(&path)?;
                    buffer = K::Buffer::default();
                    bytes = 0;
                }
            }
            if written != rows {
                return Err(ConvertError::Mismatch { rows, written });
            }
            self.merge_converted(&name, &temporary, source)
        })();
        if let Err(err) = result {
            // Best effort: `open` removes what stays.
            let flushed = [segment(next), dir.join(format!("{name}.parquet.tmp"))];
            for path in temporary.iter().chain(&flushed) {
                let _ = fs::remove_file(path);
            }
            return Err(err);
        }
        Ok(Conversion::Converted)
    }
}
