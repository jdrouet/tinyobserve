//! The log file format: one row per record, sorted by (time, sequence).

use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::path::Path;
use std::sync::Arc;

use parquet::basic::{Compression, Encoding, ZstdLevel};
use parquet::column::reader::get_typed_column_reader;
use parquet::data_type::{ByteArray, ByteArrayType, DataType, Int32Type, Int64Type};
use parquet::file::properties::{EnabledStatistics, WriterProperties};
use parquet::file::reader::{FileReader, RowGroupReader, SerializedFileReader};
use parquet::file::serialized_reader::ReadOptionsBuilder;
use parquet::file::writer::SerializedFileWriter;
use parquet::schema::parser::parse_message_type;
use parquet::schema::types::ColumnPath;
use prost::bytes::Bytes;
use tinyobserve_telemetry::Signal;

use super::codec::{Buffered, Row};
use crate::{Error, footer};

const SCHEMA: &str = "message logs {
    REQUIRED INT64 time;
    REQUIRED INT64 seq;
    REQUIRED INT64 observed;
    REQUIRED INT32 severity_number;
    REQUIRED BYTE_ARRAY severity_text;
    REQUIRED BYTE_ARRAY scope_name;
    REQUIRED BYTE_ARRAY scope_version;
    OPTIONAL BYTE_ARRAY body;
    OPTIONAL BYTE_ARRAY body_other;
    REQUIRED BYTE_ARRAY attributes;
    REQUIRED BYTE_ARRAY resource;
    REQUIRED BYTE_ARRAY trace_id;
    REQUIRED BYTE_ARRAY span_id;
    REQUIRED INT32 flags;
}";

pub(crate) const TIME: usize = 0;
pub(crate) const SEQUENCE: usize = 1;
const OBSERVED: usize = 2;
pub(crate) const SEVERITY: usize = 3;
const SEVERITY_TEXT: usize = 4;
const SCOPE_NAME: usize = 5;
const SCOPE_VERSION: usize = 6;
pub(crate) const BODY: usize = 7;
const BODY_OTHER: usize = 8;
pub(crate) const ATTRIBUTES: usize = 9;
pub(crate) const RESOURCE: usize = 10;
const TRACE_ID: usize = 11;
const SPAN_ID: usize = 12;
const FLAGS: usize = 13;

/// Rows decoded at once from one file.
pub(crate) const CHUNK_ROWS: usize = 1024;
const PAGE_BYTES: usize = 64 * 1024;
/// The writer checks the size of a page after each of these.
const BATCH_ROWS: usize = 64;

#[cfg(test)]
thread_local! {
    /// The most rows one column read has returned on this thread.
    pub(crate) static LARGEST_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(crate) struct LogWriter {
    file: SerializedFileWriter<File>,
    /// The row group being built.
    rows: Vec<Buffered>,
    bytes: usize,
    group_rows: usize,
    group_bytes: usize,
}

impl LogWriter {
    pub(crate) fn create(
        path: &Path,
        page_rows: usize,
        group_rows: usize,
        group_bytes: usize,
    ) -> Result<Self, Error> {
        let mut properties = WriterProperties::builder()
            .set_compression(Compression::ZSTD(ZstdLevel::try_new(1)?))
            .set_data_page_row_count_limit(page_rows)
            .set_data_page_size_limit(PAGE_BYTES)
            .set_write_batch_size(page_rows.min(BATCH_ROWS))
            .set_statistics_enabled(EnabledStatistics::None)
            .set_column_statistics_enabled(ColumnPath::from("time"), EnabledStatistics::Chunk)
            .set_column_statistics_enabled(ColumnPath::from("seq"), EnabledStatistics::Chunk)
            .set_offset_index_disabled(false)
            .set_dictionary_enabled(false);
        for column in [
            "severity_number",
            "severity_text",
            "scope_name",
            "scope_version",
            "resource",
            "flags",
        ] {
            properties = properties.set_column_dictionary_enabled(ColumnPath::from(column), true);
        }
        for column in ["time", "seq", "observed"] {
            properties = properties
                .set_column_encoding(ColumnPath::from(column), Encoding::DELTA_BINARY_PACKED);
        }
        Ok(Self {
            file: SerializedFileWriter::new(
                File::create(path)?,
                Arc::new(parse_message_type(SCHEMA)?),
                Arc::new(properties.build()),
            )?,
            rows: Vec::new(),
            bytes: 0,
            group_rows,
            group_bytes,
        })
    }

    pub(crate) fn push(&mut self, row: Buffered) -> Result<(), Error> {
        self.bytes += row.size();
        self.rows.push(row);
        if self.rows.len() == self.group_rows || self.bytes >= self.group_bytes {
            self.write_row_group()?;
        }
        Ok(())
    }

    fn write_row_group(&mut self) -> Result<(), Error> {
        let rows = std::mem::take(&mut self.rows);
        self.bytes = 0;
        let mut group = self.file.next_row_group()?;
        let mut index = 0;
        while let Some(mut column) = group.next_column()? {
            match index {
                TIME | SEQUENCE | OBSERVED => {
                    let values: Vec<i64> = rows
                        .iter()
                        .map(|row| match index {
                            TIME => row.row.time,
                            SEQUENCE => row.sequence,
                            _ => row.row.observed,
                        })
                        .map(u64::cast_signed)
                        .collect();
                    column
                        .typed::<Int64Type>()
                        .write_batch(&values, None, None)?;
                }
                SEVERITY | FLAGS => {
                    let values: Vec<i32> = rows
                        .iter()
                        .map(|row| match index {
                            SEVERITY => row.row.severity_number,
                            _ => row.row.flags.cast_signed(),
                        })
                        .collect();
                    column
                        .typed::<Int32Type>()
                        .write_batch(&values, None, None)?;
                }
                BODY | BODY_OTHER => {
                    let body = |row: &Buffered| match index {
                        BODY => row.row.body.clone(),
                        _ => row.row.body_other.clone(),
                    };
                    let levels: Vec<i16> =
                        rows.iter().map(|row| body(row).is_some().into()).collect();
                    let values: Vec<ByteArray> =
                        rows.iter().filter_map(body).map(ByteArray::from).collect();
                    column
                        .typed::<ByteArrayType>()
                        .write_batch(&values, Some(&levels), None)?;
                }
                _ => {
                    let values: Vec<ByteArray> = rows
                        .iter()
                        .map(|row| match index {
                            SEVERITY_TEXT => row.row.severity_text.clone(),
                            SCOPE_NAME => row.row.scope_name.clone(),
                            SCOPE_VERSION => row.row.scope_version.clone(),
                            ATTRIBUTES => row.row.attributes.clone(),
                            RESOURCE => row.resource.clone(),
                            TRACE_ID => row.row.trace_id.clone(),
                            _ => row.row.span_id.clone(),
                        })
                        .map(ByteArray::from)
                        .collect();
                    column
                        .typed::<ByteArrayType>()
                        .write_batch(&values, None, None)?;
                }
            }
            column.close()?;
            index += 1;
        }
        group.close()?;
        Ok(())
    }

    /// Returns the file for the caller to sync.
    pub(crate) fn finish<const N: usize>(
        mut self,
        blobs: [(&str, Vec<u8>); N],
        through: Option<u64>,
    ) -> Result<File, Error> {
        if !self.rows.is_empty() {
            self.write_row_group()?;
        }
        footer::finish(self.file, blobs, through)
    }
}

/// Parses the footer of a file.
pub(crate) fn open(file: File) -> Result<SerializedFileReader<File>, Error> {
    let options = ReadOptionsBuilder::new().with_page_index().build();
    let reader = SerializedFileReader::new_with_options(file, options)?;
    // Reading a column as another type than its own panics.
    let schema = reader.metadata().file_metadata().schema();
    if schema.get_fields() != parse_message_type(SCHEMA)?.get_fields() {
        return Err(corrupt("schema"));
    }
    Ok(reader)
}

pub(crate) fn corrupt(what: &'static str) -> Error {
    Error::Corrupt(Signal::Logs, what)
}

/// The values of a column at the ascending `rows`, `None` for a null. The rows between them
/// are skipped, not decoded.
pub(crate) fn column<T: DataType>(
    group: &dyn RowGroupReader,
    index: usize,
    rows: &[usize],
) -> Result<Vec<Option<T::T>>, Error> {
    #[cfg(test)]
    LARGEST_READ.set(LARGEST_READ.get().max(rows.len()));
    let short = || corrupt("column shorter than its row group");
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
    group: &dyn RowGroupReader,
    index: usize,
    rows: &[usize],
) -> Result<Vec<T::T>, Error> {
    let values = column::<T>(group, index, rows)?;
    values
        .into_iter()
        .map(|value| value.ok_or_else(|| corrupt("null column")))
        .collect()
}

fn owned(value: &ByteArray) -> Bytes {
    Bytes::copy_from_slice(value.data())
}

/// The columns a caller needs besides position, severity and resource.
#[derive(Clone, Copy)]
pub(crate) struct Columns {
    /// String bodies, the only ones a text filter matches.
    pub(crate) body: bool,
    pub(crate) attributes: bool,
    /// Every other column.
    pub(crate) rest: bool,
}

pub(crate) const ALL_COLUMNS: Columns = Columns {
    body: true,
    attributes: true,
    rest: true,
};

/// The rows of a group at the ascending `rows`, with the bytes of the values read.
pub(crate) fn rows(
    group: &dyn RowGroupReader,
    rows: &[usize],
    columns: Columns,
) -> Result<(Vec<Buffered>, usize), Error> {
    let times = required::<Int64Type>(group, TIME, rows)?;
    let sequences = required::<Int64Type>(group, SEQUENCE, rows)?;
    let severities = required::<Int32Type>(group, SEVERITY, rows)?;
    let resources = required::<ByteArrayType>(group, RESOURCE, rows)?;
    let mut examined = rows.len() * 20;
    // Few distinct resources, so equal ones share their bytes.
    let mut shared: HashMap<&[u8], Bytes> = HashMap::new();
    let mut out: Vec<Buffered> = times
        .into_iter()
        .zip(sequences)
        .zip(severities)
        .zip(&resources)
        .map(|(((time, sequence), severity_number), resource)| {
            examined += resource.len();
            Buffered {
                sequence: sequence.cast_unsigned(),
                resource: shared
                    .entry(resource.data())
                    .or_insert_with(|| owned(resource))
                    .clone(),
                row: Row {
                    time: time.cast_unsigned(),
                    severity_number,
                    ..Row::default()
                },
            }
        })
        .collect();
    let mut bytes = |index, set: fn(&mut Row, Bytes)| -> Result<(), Error> {
        let values = column::<ByteArrayType>(group, index, rows)?;
        for (out, value) in out.iter_mut().zip(values) {
            if let Some(value) = value {
                examined += value.len();
                set(&mut out.row, owned(&value));
            }
        }
        Ok(())
    };
    if columns.body {
        bytes(BODY, |row, value| row.body = Some(value))?;
    }
    if columns.attributes {
        bytes(ATTRIBUTES, |row, value| row.attributes = value)?;
    }
    if columns.rest {
        bytes(BODY_OTHER, |row, value| row.body_other = Some(value))?;
        bytes(SEVERITY_TEXT, |row, value| row.severity_text = value)?;
        bytes(SCOPE_NAME, |row, value| row.scope_name = value)?;
        bytes(SCOPE_VERSION, |row, value| row.scope_version = value)?;
        bytes(TRACE_ID, |row, value| row.trace_id = value)?;
        bytes(SPAN_ID, |row, value| row.span_id = value)?;
        let observed = required::<Int64Type>(group, OBSERVED, rows)?;
        let flags = required::<Int32Type>(group, FLAGS, rows)?;
        examined += rows.len() * 12;
        for ((out, observed), flags) in out.iter_mut().zip(observed).zip(flags) {
            out.row.observed = observed.cast_unsigned();
            out.row.flags = flags.cast_unsigned();
        }
    }
    Ok((out, examined))
}

/// What is left to merge of one file.
struct Input {
    reader: SerializedFileReader<File>,
    group: usize,
    /// The next row of the group.
    row: usize,
    ready: VecDeque<Buffered>,
}

impl Input {
    fn fill(&mut self) -> Result<(), Error> {
        while self.ready.is_empty() && self.group < self.reader.num_row_groups() {
            let group = self.reader.get_row_group(self.group)?;
            let len =
                usize::try_from(group.metadata().num_rows()).map_err(|_| corrupt("row number"))?;
            let end = len.min(self.row + CHUNK_ROWS);
            let picked: Vec<usize> = (self.row..end).collect();
            self.ready = rows(group.as_ref(), &picked, ALL_COLUMNS)?.0.into();
            self.row = end;
            if end == len {
                self.group += 1;
                self.row = 0;
            }
        }
        Ok(())
    }
}

/// Writes the rows of the files in order, holding one chunk of each.
pub(crate) fn merge<'a>(
    paths: impl Iterator<Item = &'a Path>,
    writer: &mut LogWriter,
) -> Result<(), Error> {
    let mut inputs = paths
        .map(|path| {
            Ok(Input {
                reader: open(File::open(path)?)?,
                group: 0,
                row: 0,
                ready: VecDeque::new(),
            })
        })
        .collect::<Result<Vec<_>, Error>>()?;
    loop {
        for input in &mut inputs {
            input.fill()?;
        }
        let next = inputs
            .iter_mut()
            .filter(|input| !input.ready.is_empty())
            .min_by_key(|input| input.ready.front().map(Buffered::position));
        let Some(row) = next.and_then(|input| input.ready.pop_front()) else {
            return Ok(());
        };
        writer.push(row)?;
    }
}
