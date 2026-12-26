//! The backwards walk over the day file, segments and buffer of each day, newest first by
//! (time, sequence).

use std::fs::File;

use parquet::data_type::Int64Type;
use parquet::file::reader::{FileReader, SerializedFileReader};
use parquet::file::statistics::Statistics;
use tinyobserve_telemetry::Cursor;

use crate::rows::{CHUNK_ROWS, Rows, SEQUENCE, TIME, required};
use crate::{Check, Error, NANOS_PER_DAY};

/// `(time, sequence)`.
pub(crate) type Position = (u64, u64);

/// The greatest position before `(time, sequence)`.
pub(crate) fn before((time, sequence): Position) -> Option<Position> {
    match sequence.checked_sub(1) {
        Some(sequence) => Some((time, sequence)),
        None => Some((time.checked_sub(1)?, u64::MAX)),
    }
}

/// The cursor that resumes with `position` included.
pub(crate) fn resume((time_unix_nano, sequence): Position) -> Cursor {
    Cursor {
        time_unix_nano,
        sequence: sequence.saturating_add(1),
    }
}

/// A day file or segment, read backwards from where the query starts.
struct Lazy<T> {
    /// Until the read reaches the file.
    file: Option<File>,
    reader: Option<SerializedFileReader<File>>,
    /// Matching rows of the last chunk, ascending.
    ready: Vec<T>,
    /// No unread row is above this. `None` once nothing is left to read.
    bound: Option<Position>,
    /// Row groups not yet started.
    groups: usize,
    /// The group being read, and how many of its first rows are unread.
    group: Option<(usize, usize)>,
}

/// The buffered rows of a day, filtered as the read reaches them.
struct Pending<T> {
    /// Ascending.
    unread: Vec<T>,
    /// Matching rows of the last read, ascending.
    ready: Vec<T>,
}

enum Source<T> {
    Buffer(Pending<T>),
    File(Lazy<T>),
}

/// What comes next in search order.
pub(crate) enum Next {
    /// A matching row, at `pop`.
    Row,
    /// Rows at or below this position are unread, `read` reads some.
    Unread(Position),
}

impl<T> Source<T> {
    fn next<R: Rows<Row = T>>(&self) -> Option<(Position, bool)> {
        match self {
            Self::Buffer(buffer) => match buffer.ready.last() {
                Some(row) => Some((R::position(row), true)),
                None => buffer.unread.last().map(|row| (R::position(row), false)),
            },
            Self::File(file) => match file.ready.last() {
                Some(row) => Some((R::position(row), true)),
                None => file.bound.map(|bound| (bound, false)),
            },
        }
    }
}

/// What a day held when the query started.
pub(crate) struct DayData<T> {
    /// Open handles outlive a later merge or removal.
    pub(crate) files: Vec<File>,
    pub(crate) rows: Vec<T>,
}

impl<T> Default for DayData<T> {
    fn default() -> Self {
        Self {
            files: Vec::new(),
            rows: Vec::new(),
        }
    }
}

/// A read over a snapshot of the store.
pub(crate) struct Walk<R: Rows> {
    pub(crate) filter: R,
    start: u64,
    top: Position,
    /// Ascending, so that the newest is taken first.
    days: Vec<(u64, DayData<R::Row>)>,
    /// Those of one day: days do not overlap, their files and buffer do.
    sources: Vec<Source<R::Row>>,
    /// The source `peek` chose.
    chosen: usize,
    /// Bytes read: columns of files, and buffered rows.
    pub(crate) examined: usize,
}

impl<R: Rows> Walk<R> {
    /// A walk of the rows of `days`, ascending, from `top` down to the time `start`.
    pub(crate) fn over(
        filter: R,
        days: Vec<(u64, DayData<R::Row>)>,
        start: u64,
        top: Position,
    ) -> Self {
        Self {
            filter,
            start,
            top,
            days,
            sources: Vec::new(),
            chosen: 0,
            examined: 0,
        }
    }

    pub(crate) fn peek(&mut self, check: Check<'_>) -> Result<Option<Next>, Error> {
        check()?;
        loop {
            let mut best: Option<((Position, bool), usize)> = None;
            for (index, source) in self.sources.iter().enumerate() {
                let Some((position, row)) = source.next::<R>() else {
                    continue;
                };
                // At the same position, reading comes first.
                let key = (position, !row);
                if best.is_none_or(|(best, _)| key > best) {
                    best = Some((key, index));
                }
            }
            if let Some(((position, unread), index)) = best {
                self.chosen = index;
                return Ok(Some(if unread {
                    Next::Unread(position)
                } else {
                    Next::Row
                }));
            }
            let Some((day, data)) = self.days.pop() else {
                return Ok(None);
            };
            self.sources = self.open_day(day, data);
        }
    }

    fn open_day(&self, day: u64, mut data: DayData<R::Row>) -> Vec<Source<R::Row>> {
        let end = (day + 1).saturating_mul(NANOS_PER_DAY) - 1;
        let bound = self.top.min((end, u64::MAX));
        let mut sources: Vec<Source<R::Row>> = data
            .files
            .into_iter()
            .map(|file| {
                Source::File(Lazy {
                    file: Some(file),
                    reader: None,
                    ready: Vec::new(),
                    bound: Some(bound),
                    groups: 0,
                    group: None,
                })
            })
            .collect();
        data.rows.sort_unstable_by_key(R::position);
        sources.push(Source::Buffer(Pending {
            unread: data.rows,
            ready: Vec::new(),
        }));
        sources
    }

    /// The row `peek` announced.
    pub(crate) fn pop(&mut self) -> Option<R::Row> {
        match &mut self.sources[self.chosen] {
            Source::Buffer(buffer) => buffer.ready.pop(),
            Source::File(file) => file.ready.pop(),
        }
    }

    /// Reads towards the position `peek` announced: a footer, or at most one chunk. At most
    /// `need` matching rows are kept, the rest stays unread.
    pub(crate) fn read(&mut self, need: usize) -> Result<(), Error> {
        let source = match &mut self.sources[self.chosen] {
            Source::File(source) => source,
            Source::Buffer(buffer) => {
                for _ in 0..CHUNK_ROWS {
                    if buffer.ready.len() >= need {
                        break;
                    }
                    let Some(row) = buffer.unread.pop() else {
                        break;
                    };
                    self.examined += R::size(&row);
                    if self.filter.matches(&row)? {
                        buffer.ready.push(row);
                    }
                }
                buffer.ready.reverse();
                return Ok(());
            }
        };
        if let Some(file) = source.file.take() {
            let reader = R::open(file)?;
            source.groups = reader.num_row_groups();
            source.reader = Some(reader);
            next_group::<R>(source, self.start)?;
            return Ok(());
        }
        let (Some(reader), Some((index, end))) = (&source.reader, source.group) else {
            source.bound = None;
            return Ok(());
        };
        let handle = reader.get_row_group(index)?;
        let group = handle.as_ref();
        let from = end.saturating_sub(CHUNK_ROWS);
        let all: Vec<usize> = (from..end).collect();
        let times = required::<Int64Type>(R::SIGNAL, group, TIME, &all)?;
        let sequences = required::<Int64Type>(R::SIGNAL, group, SEQUENCE, &all)?;
        self.examined += all.len() * 16;
        let position = |row: usize| {
            (
                times[row - from].cast_unsigned(),
                sequences[row - from].cast_unsigned(),
            )
        };
        let mut picked: Vec<usize> = all
            .iter()
            .copied()
            .filter(|&row| position(row).0 >= self.start && position(row) <= self.top)
            .collect();
        picked = self.filter.pick(group, picked, &mut self.examined)?;
        let skipped = picked.len().saturating_sub(need);
        picked.drain(..skipped);
        // Rows before the oldest one kept are read again if the search gets to them.
        let read_to = if skipped > 0 { picked[0] } else { from };
        let (rows, examined) = self.filter.read(group, &picked)?;
        self.examined += examined;
        drop(handle);
        source.ready = rows;
        let oldest = position(read_to);
        source.group = Some((index, read_to));
        if oldest.0 < self.start {
            source.bound = None;
        } else {
            source.bound = before(oldest);
            if read_to == 0 {
                next_group::<R>(source, self.start)?;
            }
        }
        Ok(())
    }
}

/// Starts the newest row group not yet read that may hold a row in range.
fn next_group<R: Rows>(source: &mut Lazy<R::Row>, start: u64) -> Result<(), Error> {
    let (Some(reader), Some(bound)) = (&source.reader, source.bound) else {
        return Ok(());
    };
    while source.groups > 0 {
        source.groups -= 1;
        let group = reader.metadata().row_group(source.groups);
        let range = |column| match group.column(column).statistics() {
            Some(Statistics::Int64(values)) => values.min_opt().zip(values.max_opt()),
            _ => None,
        };
        let (Some((&min, &max)), Some((&first, _))) = (range(TIME), range(SEQUENCE)) else {
            return Err(Error::Corrupt(R::SIGNAL, "time or sequence statistics"));
        };
        // Rows of one time are in sequence order, and a page can end among many of them.
        let oldest = (
            min.cast_unsigned(),
            if min == max { first.cast_unsigned() } else { 0 },
        );
        if oldest > bound {
            continue;
        }
        if max.cast_unsigned() < start {
            break;
        }
        let rows = usize::try_from(group.num_rows())
            .map_err(|_| Error::Corrupt(R::SIGNAL, "row number"))?;
        source.group = Some((source.groups, rows));
        source.bound = Some(bound.min((max.cast_unsigned(), u64::MAX)));
        return Ok(());
    }
    source.bound = None;
    Ok(())
}
