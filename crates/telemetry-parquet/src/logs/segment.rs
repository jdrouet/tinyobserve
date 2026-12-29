//! The log file format: one row per record, sorted by (time, sequence).

use std::collections::HashMap;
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

use super::codec::{Buffered, Row};
use crate::footer::Merged;
use crate::rows::{SEQUENCE, TIME, column, required};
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

const SIGNAL: Signal = Signal::Logs;
const PAGE_BYTES: usize = 64 * 1024;
/// The writer checks the size of a page after each of these.
const BATCH_ROWS: usize = 64;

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
        merged: Option<Merged>,
    ) -> Result<File, Error> {
        if !self.rows.is_empty() {
            self.write_row_group()?;
        }
        footer::finish(self.file, blobs, merged)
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
    Error::Corrupt(SIGNAL, what)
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
    let times = required::<Int64Type>(SIGNAL, group, TIME, rows)?;
    let sequences = required::<Int64Type>(SIGNAL, group, SEQUENCE, rows)?;
    let severities = required::<Int32Type>(SIGNAL, group, SEVERITY, rows)?;
    let resources = required::<ByteArrayType>(SIGNAL, group, RESOURCE, rows)?;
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
        let values = column::<ByteArrayType>(SIGNAL, group, index, rows)?;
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
        let observed = required::<Int64Type>(SIGNAL, group, OBSERVED, rows)?;
        let flags = required::<Int32Type>(SIGNAL, group, FLAGS, rows)?;
        examined += rows.len() * 12;
        for ((out, observed), flags) in out.iter_mut().zip(observed).zip(flags) {
            out.row.observed = observed.cast_unsigned();
            out.row.flags = flags.cast_unsigned();
        }
    }
    Ok((out, examined))
}
