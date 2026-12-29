//! The trace file format: one row per span, sorted by (start, sequence), with a trace index.

use std::fs::File;
use std::path::Path;
use std::sync::Arc;

use parquet::basic::{Compression, Encoding, ZstdLevel};
use parquet::data_type::{ByteArray, ByteArrayType, Int32Type, Int64Type};
use parquet::file::properties::{EnabledStatistics, WriterProperties};
use parquet::file::reader::{FileReader, RowGroupReader, SerializedFileReader};
use parquet::file::serialized_reader::ReadOptionsBuilder;
use parquet::file::writer::SerializedFileWriter;
use parquet::schema::parser::parse_message_type;
use parquet::schema::types::ColumnPath;
use prost::bytes::Bytes;
use tinyobserve_telemetry::Signal;

use super::Footer;
use super::codec::Buffered;
use super::index;
use crate::footer::Merged;
use crate::rows::{SEQUENCE, TIME, required};
use crate::{Error, footer};

const SCHEMA: &str = "message spans {
    REQUIRED INT64 start;
    REQUIRED INT64 seq;
    REQUIRED INT64 duration;
    REQUIRED BYTE_ARRAY trace_id;
    REQUIRED BYTE_ARRAY span_id;
    REQUIRED BYTE_ARRAY parent_span_id;
    REQUIRED BYTE_ARRAY trace_state;
    REQUIRED INT32 flags;
    REQUIRED BYTE_ARRAY name;
    REQUIRED INT32 kind;
    REQUIRED INT32 status_code;
    REQUIRED BYTE_ARRAY status_message;
    REQUIRED BYTE_ARRAY attributes;
    REQUIRED BYTE_ARRAY events;
    REQUIRED BYTE_ARRAY links;
    REQUIRED BYTE_ARRAY resource;
    REQUIRED BYTE_ARRAY scope_name;
    REQUIRED BYTE_ARRAY scope_version;
}";

pub(crate) const DURATION: usize = 2;
pub(crate) const TRACE_ID: usize = 3;
pub(crate) const SPAN_ID: usize = 4;
pub(crate) const PARENT_SPAN_ID: usize = 5;
const TRACE_STATE: usize = 6;
pub(crate) const FLAGS: usize = 7;
pub(crate) const NAME: usize = 8;
pub(crate) const KIND: usize = 9;
pub(crate) const STATUS_CODE: usize = 10;
const STATUS_MESSAGE: usize = 11;
pub(crate) const ATTRIBUTES: usize = 12;
const EVENTS: usize = 13;
const LINKS: usize = 14;
pub(crate) const RESOURCE: usize = 15;
const SCOPE_NAME: usize = 16;
const SCOPE_VERSION: usize = 17;
/// Every column after the position.
pub(crate) const ALL_COLUMNS: [usize; 16] = [
    DURATION,
    TRACE_ID,
    SPAN_ID,
    PARENT_SPAN_ID,
    TRACE_STATE,
    FLAGS,
    NAME,
    KIND,
    STATUS_CODE,
    STATUS_MESSAGE,
    ATTRIBUTES,
    EVENTS,
    LINKS,
    RESOURCE,
    SCOPE_NAME,
    SCOPE_VERSION,
];

const SIGNAL: Signal = Signal::Traces;
const PAGE_BYTES: usize = 64 * 1024;
/// The writer checks the size of a page after each of these.
const BATCH_ROWS: usize = 64;

/// The value of an integer column.
fn number(row: &Buffered, column: usize) -> i64 {
    match column {
        TIME => row.row.start.cast_signed(),
        SEQUENCE => row.sequence.cast_signed(),
        // Wrapping, so that any end comes back.
        DURATION => row.row.end.wrapping_sub(row.row.start).cast_signed(),
        FLAGS => i64::from(row.row.flags.cast_signed()),
        KIND => i64::from(row.row.kind),
        _ => i64::from(row.row.status_code),
    }
}

/// Sets the value of an integer column. The start is set before the duration.
fn set_number(row: &mut Buffered, column: usize, value: i64) {
    let low = || {
        let [.., a, b, c, d] = value.to_be_bytes();
        u32::from_be_bytes([a, b, c, d])
    };
    match column {
        TIME => row.row.start = value.cast_unsigned(),
        SEQUENCE => row.sequence = value.cast_unsigned(),
        DURATION => row.row.end = row.row.start.wrapping_add(value.cast_unsigned()),
        FLAGS => row.row.flags = low(),
        KIND => row.row.kind = low().cast_signed(),
        _ => row.row.status_code = low().cast_signed(),
    }
}

/// The value of a byte column.
fn value(row: &Buffered, column: usize) -> &Bytes {
    match column {
        TRACE_ID => &row.row.trace_id,
        SPAN_ID => &row.row.span_id,
        PARENT_SPAN_ID => &row.row.parent_span_id,
        TRACE_STATE => &row.row.trace_state,
        NAME => &row.row.name,
        STATUS_MESSAGE => &row.row.status_message,
        ATTRIBUTES => &row.row.attributes,
        EVENTS => &row.row.events,
        LINKS => &row.row.links,
        RESOURCE => &row.resource,
        SCOPE_NAME => &row.row.scope_name,
        _ => &row.row.scope_version,
    }
}

fn set_value(row: &mut Buffered, column: usize, value: Bytes) {
    let slot = match column {
        TRACE_ID => &mut row.row.trace_id,
        SPAN_ID => &mut row.row.span_id,
        PARENT_SPAN_ID => &mut row.row.parent_span_id,
        TRACE_STATE => &mut row.row.trace_state,
        NAME => &mut row.row.name,
        STATUS_MESSAGE => &mut row.row.status_message,
        ATTRIBUTES => &mut row.row.attributes,
        EVENTS => &mut row.row.events,
        LINKS => &mut row.row.links,
        RESOURCE => &mut row.resource,
        SCOPE_NAME => &mut row.row.scope_name,
        _ => &mut row.row.scope_version,
    };
    *slot = value;
}

/// The values of one column.
pub(crate) enum Values {
    Numbers(Vec<i64>),
    /// Slices of one buffer, so that their size is what they hold.
    Bytes(Vec<Bytes>),
}

impl Values {
    pub(crate) fn len_bytes(&self) -> usize {
        match self {
            Self::Numbers(values) => values.len() * 8,
            Self::Bytes(values) => values.iter().map(|v| size_of::<Bytes>() + v.len()).sum(),
        }
    }

    pub(crate) fn set(&self, at: usize, row: &mut Buffered, column: usize) {
        match self {
            Self::Numbers(values) => set_number(row, column, values[at]),
            Self::Bytes(values) => set_value(row, column, values[at].clone()),
        }
    }
}

/// The values of a column of a group at the ascending `rows`.
pub(crate) fn values(
    group: &dyn RowGroupReader,
    column: usize,
    rows: &[usize],
) -> Result<Values, Error> {
    Ok(match column {
        TIME | SEQUENCE | DURATION => {
            Values::Numbers(required::<Int64Type>(SIGNAL, group, column, rows)?)
        }
        FLAGS | KIND | STATUS_CODE => {
            let values = required::<Int32Type>(SIGNAL, group, column, rows)?;
            Values::Numbers(values.into_iter().map(i64::from).collect())
        }
        _ => {
            let values = required::<ByteArrayType>(SIGNAL, group, column, rows)?;
            let mut all = Vec::with_capacity(values.iter().map(ByteArray::len).sum());
            for v in &values {
                all.extend_from_slice(v.data());
            }
            let mut all = Bytes::from(all);
            Values::Bytes(values.iter().map(|v| all.split_to(v.len())).collect())
        }
    })
}

/// The rows of a group at the ascending `rows`, with their position and `columns`, and the
/// bytes of the values read.
pub(crate) fn rows(
    group: &dyn RowGroupReader,
    rows: &[usize],
    columns: &[usize],
) -> Result<(Vec<Buffered>, usize), Error> {
    let mut out: Vec<Buffered> = rows.iter().map(|_| Buffered::default()).collect();
    let mut examined = 0;
    for &column in [TIME, SEQUENCE].iter().chain(columns) {
        let values = values(group, column, rows)?;
        examined += values.len_bytes();
        for (at, row) in out.iter_mut().enumerate() {
            values.set(at, row, column);
        }
    }
    Ok((out, examined))
}

pub(crate) struct TraceWriter {
    file: SerializedFileWriter<File>,
    /// The row group being built.
    rows: Vec<Arc<Buffered>>,
    bytes: usize,
    group_rows: usize,
    group_bytes: usize,
    index: Vec<[u8; 8]>,
}

impl TraceWriter {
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
            .set_column_statistics_enabled(ColumnPath::from("start"), EnabledStatistics::Chunk)
            .set_column_statistics_enabled(ColumnPath::from("seq"), EnabledStatistics::Chunk)
            .set_offset_index_disabled(false)
            .set_dictionary_enabled(false);
        for column in [
            "trace_state",
            "flags",
            "name",
            "kind",
            "status_code",
            "status_message",
            "resource",
            "scope_name",
            "scope_version",
        ] {
            properties = properties.set_column_dictionary_enabled(ColumnPath::from(column), true);
        }
        for column in ["start", "seq", "duration"] {
            properties = properties
                .set_column_encoding(ColumnPath::from(column), Encoding::DELTA_BINARY_PACKED);
        }
        for column in ["trace_id", "span_id", "parent_span_id"] {
            properties = properties
                .set_column_encoding(ColumnPath::from(column), Encoding::DELTA_LENGTH_BYTE_ARRAY);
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
            index: Vec::new(),
        })
    }

    pub(crate) fn push(&mut self, row: Arc<Buffered>) -> Result<(), Error> {
        self.index
            .push(index::entry(&row.row.trace_id, self.index.len())?);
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
                TIME | SEQUENCE | DURATION => {
                    let values: Vec<i64> = rows.iter().map(|row| number(row, index)).collect();
                    column
                        .typed::<Int64Type>()
                        .write_batch(&values, None, None)?;
                }
                FLAGS | KIND | STATUS_CODE => {
                    // Each came from 32 bits.
                    let values: Vec<i32> = rows
                        .iter()
                        .map(|row| {
                            let [.., a, b, c, d] = number(row, index).to_be_bytes();
                            i32::from_be_bytes([a, b, c, d])
                        })
                        .collect();
                    column
                        .typed::<Int32Type>()
                        .write_batch(&values, None, None)?;
                }
                _ => {
                    let values: Vec<ByteArray> = rows
                        .iter()
                        .map(|row| ByteArray::from(value(row, index).clone()))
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
    pub(crate) fn finish(mut self, footer: &Footer, merged: Option<Merged>) -> Result<File, Error> {
        if !self.rows.is_empty() {
            self.write_row_group()?;
        }
        footer::finish(
            self.file,
            [
                (footer::BATCH_KEYS_KEY, footer::keys(footer.keys.clone())),
                (
                    footer::SEQUENCE_KEY,
                    footer.last_sequence.to_le_bytes().to_vec(),
                ),
                (index::KEY, index::blob(self.index)),
            ],
            merged,
        )
    }
}

/// Parses the footer of a file, and its page index for a read of columns.
pub(crate) fn open(file: File, page_index: bool) -> Result<SerializedFileReader<File>, Error> {
    let mut options = ReadOptionsBuilder::new();
    if page_index {
        options = options.with_page_index();
    }
    let reader = SerializedFileReader::new_with_options(file, options.build())?;
    // Reading a column as another type than its own panics.
    let schema = reader.metadata().file_metadata().schema();
    if schema.get_fields() != parse_message_type(SCHEMA)?.get_fields() {
        return Err(Error::Corrupt(SIGNAL, "schema"));
    }
    Ok(reader)
}
