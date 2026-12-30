//! What the signals with a row per item share: column reads, the merge of rows and the cache
//! of decoded resources.

use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::path::Path;
use std::sync::Arc;

use parquet::column::reader::get_typed_column_reader;
use parquet::data_type::DataType;
use parquet::file::metadata::RowGroupMetaData;
use parquet::file::reader::{FileReader, RowGroupReader, SerializedFileReader};
use parquet::file::statistics::Statistics;
use tinyobserve_telemetry::Signal;

use crate::Error;
use crate::walk::Position;

/// Rows decoded at once from one file.
pub(crate) const CHUNK_ROWS: usize = 1024;
/// Columns of the order of a search in every such file, both with chunk statistics.
pub(crate) const TIME: usize = 0;
pub(crate) const SEQUENCE: usize = 1;
/// Encoded bytes of the decoded resources a read keeps, so that a resource per row does not
/// fill the memory.
pub(crate) const CACHED_BYTES: usize = 4 << 20;
/// What an entry counts for besides its encoding.
const ENTRY_BYTES: usize = 256;

#[cfg(test)]
thread_local! {
    /// The most inputs a merge has had open at once on this thread.
    pub(crate) static MOST_OPEN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The most rows one column read has returned on this thread.
    pub(crate) static LARGEST_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The rows of one signal, and the filters of one read of them.
pub(crate) trait Rows {
    const SIGNAL: Signal;
    type Row: Clone;

    /// The order of a search, and its `Cursor`.
    fn position(row: &Self::Row) -> Position;

    fn size(row: &Self::Row) -> usize;

    /// Parses the footer and page index of a file.
    fn open(file: File) -> Result<SerializedFileReader<File>, Error>;

    /// Every column of the rows of a group at the ascending `rows`.
    fn whole(group: &dyn RowGroupReader, rows: &[usize]) -> Result<Vec<Self::Row>, Error>;

    /// Whether a buffered row passes the filters.
    fn matches(&mut self, row: &Self::Row) -> Result<bool, Error>;

    /// The `rows` of a group that pass the filters.
    fn pick(
        &mut self,
        group: &dyn RowGroupReader,
        rows: Vec<usize>,
        examined: &mut usize,
    ) -> Result<Vec<usize>, Error>;

    /// The columns the read needs of the picked rows, with the bytes of the values read.
    fn read(
        &mut self,
        group: &dyn RowGroupReader,
        rows: &[usize],
    ) -> Result<(Vec<Self::Row>, usize), Error>;
}

/// The values of a column at the ascending `rows`, `None` for a null. The rows between them
/// are skipped, not decoded.
pub(crate) fn column<T: DataType>(
    signal: Signal,
    group: &dyn RowGroupReader,
    index: usize,
    rows: &[usize],
) -> Result<Vec<Option<T::T>>, Error> {
    #[cfg(test)]
    LARGEST_READ.set(LARGEST_READ.get().max(rows.len()));
    let short = || Error::Corrupt(signal, "column shorter than its row group");
    let mut reader = get_typed_column_reader::<T>(group.get_column_reader(index)?);
    let descriptor = group.metadata().column(index).column_descr();
    let nullable = descriptor.max_def_level() > 0;
    let (mut values, mut levels) = (Vec::new(), Vec::new());
    let mut at = 0;
    let mut runs = rows.chunk_by(|a, b| a + 1 == *b);
    runs.try_for_each(|run| {
        let skip = run[0] - at;
        if reader.skip_records(skip)? != skip {
            return Err(short());
        }
        let mut read = 0;
        while read < run.len() {
            let levels = nullable.then_some(&mut levels);
            let (records, ..) = reader.read_records(run.len() - read, levels, None, &mut values)?;
            if records == 0 {
                return Err(short());
            }
            read += records;
        }
        at = run[0] + run.len();
        Ok(())
    })?;
    let mut values = values.into_iter();
    if !nullable {
        return Ok(values.map(Some).collect());
    }
    Ok(levels
        .into_iter()
        .map(|level| if level == 1 { values.next() } else { None })
        .collect())
}

/// `column` of a column that has no nulls.
pub(crate) fn required<T: DataType>(
    signal: Signal,
    group: &dyn RowGroupReader,
    index: usize,
    rows: &[usize],
) -> Result<Vec<T::T>, Error> {
    let values = column::<T>(signal, group, index, rows)?;
    values
        .into_iter()
        .map(|value| value.ok_or(Error::Corrupt(signal, "null column")))
        .collect()
}

/// Decoded values by their encoding.
pub(crate) struct Cache<T> {
    pub(crate) entries: HashMap<Vec<u8>, Arc<T>>,
    bytes: usize,
}

impl<T> Default for Cache<T> {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            bytes: 0,
        }
    }
}

impl<T> Cache<T> {
    pub(crate) fn get(
        &mut self,
        encoded: &[u8],
        decode: impl FnOnce() -> Result<T, Error>,
    ) -> Result<Arc<T>, Error> {
        if let Some(found) = self.entries.get(encoded) {
            return Ok(Arc::clone(found));
        }
        let value = Arc::new(decode()?);
        self.bytes += encoded.len() + ENTRY_BYTES;
        if self.bytes > CACHED_BYTES {
            self.entries.clear();
            self.bytes = encoded.len() + ENTRY_BYTES;
        }
        self.entries.insert(encoded.to_vec(), Arc::clone(&value));
        Ok(value)
    }
}

/// What is left to merge of one file.
struct Input<R: Rows> {
    reader: SerializedFileReader<File>,
    group: usize,
    /// The next row of the group.
    row: usize,
    ready: VecDeque<R::Row>,
}

impl<R: Rows> Input<R> {
    fn fill(&mut self) -> Result<(), Error> {
        while self.ready.is_empty() && self.group < self.reader.num_row_groups() {
            let group = self.reader.get_row_group(self.group)?;
            let len = usize::try_from(group.metadata().num_rows())
                .map_err(|_| Error::Corrupt(R::SIGNAL, "row number"))?;
            let end = len.min(self.row + CHUNK_ROWS);
            let picked: Vec<usize> = (self.row..end).collect();
            self.ready = R::whole(group.as_ref(), &picked)?.into();
            self.row = end;
            if end == len {
                self.group += 1;
                self.row = 0;
            }
        }
        Ok(())
    }
}

/// The lowest and highest value of an `Int64` column of a group, from its statistics.
pub(crate) fn range(
    signal: Signal,
    group: &RowGroupMetaData,
    column: usize,
) -> Result<(u64, u64), Error> {
    let found = match group.column(column).statistics() {
        Some(Statistics::Int64(values)) => values.min_opt().zip(values.max_opt()),
        _ => None,
    };
    let (min, max) = found.ok_or(Error::Corrupt(signal, "time or sequence statistics"))?;
    Ok((min.cast_unsigned(), max.cast_unsigned()))
}

/// Passes the rows of the files, each sorted, to `push` in order, holding one chunk of each.
/// A file stays open from when its rows are next until they are all read.
pub(crate) fn merge<'a, R: Rows>(
    paths: impl Iterator<Item = &'a Path>,
    mut push: impl FnMut(R::Row) -> Result<(), Error>,
) -> Result<(), Error> {
    // The files not yet open, each with a position none of its rows is below. The lowest is last.
    let mut waiting = Vec::new();
    for path in paths {
        let reader = R::open(File::open(path)?)?;
        if let Some(group) = reader.metadata().row_groups().first() {
            let (min, max) = range(R::SIGNAL, group, TIME)?;
            let (sequence, _) = range(R::SIGNAL, group, SEQUENCE)?;
            // Statistics are signed: times on both sides of `i64::MAX` come out reversed.
            let bound = if min > max { (0, 0) } else { (min, sequence) };
            waiting.push((bound, path));
        }
    }
    waiting.sort_unstable_by(|a, b| b.cmp(a));
    let mut inputs: Vec<Input<R>> = Vec::new();
    loop {
        for input in &mut inputs {
            input.fill()?;
        }
        inputs.retain(|input| !input.ready.is_empty());
        #[cfg(test)]
        MOST_OPEN.set(MOST_OPEN.get().max(inputs.len()));
        let next = inputs
            .iter_mut()
            .min_by_key(|input| input.ready.front().map(R::position));
        let front = next.as_ref().and_then(|input| input.ready.front());
        let front = front.map(R::position);
        let due = waiting.pop_if(|(bound, _)| front.is_none_or(|front| *bound <= front));
        if let Some((_, path)) = due {
            inputs.push(Input {
                reader: R::open(File::open(path)?)?,
                group: 0,
                row: 0,
                ready: VecDeque::new(),
            });
            continue;
        }
        let Some(row) = next.and_then(|input| input.ready.pop_front()) else {
            return Ok(());
        };
        push(row)?;
    }
}
