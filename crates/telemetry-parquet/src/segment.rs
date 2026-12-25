//! A self-contained Parquet file: the Points, then the Series catalogue, the distinct histogram
//! bounds and the Batch keys, located by `offset:length` entries in the footer metadata.

use std::collections::HashMap;
use std::fs::File;
use std::path::Path;
use std::sync::Arc;

use parquet::basic::{Compression, Encoding, ZstdLevel};
use parquet::data_type::{ByteArray, ByteArrayType, DoubleType, Int32Type, Int64Type};
use parquet::file::metadata::{KeyValue, ParquetMetaData};
use parquet::file::properties::{EnabledStatistics, WriterProperties};
use parquet::file::reader::{ChunkReader, FileReader, SerializedFileReader};
use parquet::file::writer::SerializedFileWriter;
use parquet::schema::parser::parse_message_type;
use parquet::schema::types::ColumnPath;
use prost::bytes::{Buf, Bytes};
use prost::{Message, decode_length_delimiter};

use crate::Error;
use crate::codec::{BoundsList, Catalogue, Keys, Row, Series, SeriesName, Value};

const SCHEMA: &str = "message points {
    REQUIRED INT64 series;
    REQUIRED INT64 time;
    REQUIRED INT64 start_time;
    REQUIRED INT32 flags;
    OPTIONAL INT32 bounds;
    OPTIONAL INT64 int_value;
    OPTIONAL DOUBLE double_value;
    OPTIONAL BYTE_ARRAY blob;
}";

pub(crate) const SERIES_KEY: &str = "tinyobserve.series";
pub(crate) const BOUNDS_KEY: &str = "tinyobserve.bounds";
const BATCH_KEYS_KEY: &str = "tinyobserve.keys";
/// The highest segment number a compacted day holds.
const THROUGH_KEY: &str = "tinyobserve.through";
/// Cuts the pages of blobs early, as a short range decompresses whole pages. Those of numbers
/// stay below it: every page adds to the index that each query loads.
const PAGE_BYTES: usize = 64 * 1024;
const BATCH_ROWS: usize = 1024;
/// Estimated size of one row without its blob.
const ROW_BYTES: usize = 40;

/// The values of an optional column and one definition level per row.
struct Optional<T> {
    values: Vec<T>,
    levels: Vec<i16>,
}

impl<T> Default for Optional<T> {
    fn default() -> Self {
        Self {
            values: Vec::new(),
            levels: Vec::new(),
        }
    }
}

impl<T> Optional<T> {
    fn push(&mut self, value: Option<T>) {
        self.levels.push(i16::from(value.is_some()));
        self.values.extend(value);
    }
}

#[derive(Default)]
struct Columns {
    series: Vec<i64>,
    time: Vec<i64>,
    start_time: Vec<i64>,
    flags: Vec<i32>,
    bounds: Optional<i32>,
    int_value: Optional<i64>,
    double_value: Optional<f64>,
    blob: Optional<ByteArray>,
}

/// Rows must arrive with the rows of one Series next to each other.
pub(crate) struct SegmentWriter {
    file: SerializedFileWriter<File>,
    columns: Columns,
    catalogue: Catalogue,
    bounds: BoundsList,
    bounds_ids: HashMap<Bytes, i32>,
    rows: u64,
    /// Estimated size of the row group being built.
    bytes: usize,
    /// Both bound the memory the writer holds, whatever the length of its input.
    group_rows: usize,
    group_bytes: usize,
}

impl SegmentWriter {
    pub(crate) fn create(
        path: &Path,
        page_rows: usize,
        group_rows: usize,
        group_bytes: usize,
    ) -> Result<Self, Error> {
        let mut properties = WriterProperties::builder()
            .set_compression(Compression::ZSTD(ZstdLevel::try_new(1)?))
            .set_data_page_row_count_limit(page_rows)
            // The writer checks the size of a page after each batch.
            .set_data_page_size_limit(PAGE_BYTES)
            .set_write_batch_size(page_rows.min(BATCH_ROWS))
            // Queries only use those of `time`, and load the page index of a whole file.
            .set_statistics_enabled(EnabledStatistics::None)
            .set_column_statistics_enabled(ColumnPath::from("time"), EnabledStatistics::Page)
            .set_offset_index_disabled(false)
            .set_dictionary_enabled(false);
        for column in ["series", "start_time", "flags", "bounds"] {
            properties = properties.set_column_dictionary_enabled(ColumnPath::from(column), true);
        }
        for column in ["time", "int_value"] {
            properties = properties
                .set_column_encoding(ColumnPath::from(column), Encoding::DELTA_BINARY_PACKED);
        }
        Ok(Self {
            file: SerializedFileWriter::new(
                File::create(path)?,
                Arc::new(parse_message_type(SCHEMA)?),
                Arc::new(properties.build()),
            )?,
            columns: Columns::default(),
            catalogue: Catalogue::default(),
            bounds: BoundsList::default(),
            bounds_ids: HashMap::new(),
            rows: 0,
            bytes: 0,
            group_rows,
            group_bytes,
        })
    }

    pub(crate) fn push(&mut self, series: &Series, row: Row) -> Result<(), Error> {
        match self.catalogue.series.last_mut() {
            Some(last) if last.id == series.id => last.rows += 1,
            _ => self.catalogue.series.push(Series {
                first_row: self.rows,
                rows: 1,
                ..series.clone()
            }),
        }
        let bounds = match row.bounds {
            None => None,
            Some(blob) => Some(match self.bounds_ids.get(&blob) {
                Some(&id) => id,
                None => {
                    let id = i32::try_from(self.bounds.bounds.len())
                        .map_err(|_| Error::Corrupt("too many histogram bounds"))?;
                    self.bounds.bounds.push(blob.clone());
                    self.bounds_ids.insert(blob, id);
                    id
                }
            }),
        };
        let (mut int, mut double, mut blob) = (None, None, None);
        match row.value {
            Some(Value::Int(v)) => int = Some(v),
            Some(Value::Double(v)) => double = Some(v),
            Some(Value::Blob(v)) => blob = Some(ByteArray::from(v)),
            None => return Err(Error::Corrupt("row without a value")),
        }
        self.bytes += ROW_BYTES + blob.as_ref().map_or(0, ByteArray::len);
        let columns = &mut self.columns;
        columns.series.push(row.series);
        columns.time.push(row.time.cast_signed());
        columns.start_time.push(row.start_time.cast_signed());
        columns.flags.push(row.flags.cast_signed());
        columns.bounds.push(bounds);
        columns.int_value.push(int);
        columns.double_value.push(double);
        columns.blob.push(blob);
        self.rows += 1;
        if columns.series.len() == self.group_rows || self.bytes >= self.group_bytes {
            self.write_row_group()?;
        }
        Ok(())
    }

    fn write_row_group(&mut self) -> Result<(), Error> {
        let columns = std::mem::take(&mut self.columns);
        self.bytes = 0;
        let mut group = self.file.next_row_group()?;
        let mut index = 0;
        while let Some(mut column) = group.next_column()? {
            macro_rules! write {
                ($type:ty, $values:expr, $levels:expr) => {
                    column
                        .typed::<$type>()
                        .write_batch($values, $levels, None)?
                };
            }
            match index {
                0 => write!(Int64Type, &columns.series, None),
                1 => write!(Int64Type, &columns.time, None),
                2 => write!(Int64Type, &columns.start_time, None),
                3 => write!(Int32Type, &columns.flags, None),
                4 => write!(
                    Int32Type,
                    &columns.bounds.values,
                    Some(&columns.bounds.levels)
                ),
                5 => write!(
                    Int64Type,
                    &columns.int_value.values,
                    Some(&columns.int_value.levels)
                ),
                6 => write!(
                    DoubleType,
                    &columns.double_value.values,
                    Some(&columns.double_value.levels)
                ),
                _ => write!(
                    ByteArrayType,
                    &columns.blob.values,
                    Some(&columns.blob.levels)
                ),
            };
            column.close()?;
            index += 1;
        }
        group.close()?;
        Ok(())
    }

    /// Returns the file for the caller to sync.
    pub(crate) fn finish(mut self, keys: &[u64], through: Option<u64>) -> Result<File, Error> {
        if !self.columns.series.is_empty() {
            self.write_row_group()?;
        }
        let keys = Keys {
            keys: keys.to_vec(),
        };
        for (name, blob) in [
            (SERIES_KEY, self.catalogue.encode_to_vec()),
            (BOUNDS_KEY, self.bounds.encode_to_vec()),
            (BATCH_KEYS_KEY, keys.encode_to_vec()),
        ] {
            let location = format!("{}:{}", self.file.bytes_written(), blob.len());
            self.file.write_all(&blob)?;
            self.file
                .append_key_value_metadata(KeyValue::new(name.to_string(), location));
        }
        if let Some(through) = through {
            self.file.append_key_value_metadata(KeyValue::new(
                THROUGH_KEY.to_string(),
                through.to_string(),
            ));
        }
        Ok(self.file.into_inner()?)
    }
}

fn footer_entry<'a>(metadata: &'a ParquetMetaData, name: &str) -> Option<&'a str> {
    let entries = metadata.file_metadata().key_value_metadata()?;
    entries
        .iter()
        .find(|entry| entry.key == name)?
        .value
        .as_deref()
}

/// The blob that the footer entry `name` points to, decoded.
pub(crate) fn embedded<M: Message + Default>(
    metadata: &ParquetMetaData,
    file: &File,
    name: &str,
) -> Result<M, Error> {
    Ok(M::decode(blob(metadata, file, name)?)?)
}

fn blob(metadata: &ParquetMetaData, file: &File, name: &str) -> Result<Bytes, Error> {
    let (offset, length) = footer_entry(metadata, name)
        .and_then(|location| location.split_once(':'))
        .and_then(|(offset, length)| Some((offset.parse().ok()?, length.parse().ok()?)))
        .ok_or(Error::Corrupt("footer metadata"))?;
    Ok(file.get_bytes(offset, length)?)
}

/// The Series called `name`, or all of them, one at a time so a reader keeps only what it needs.
pub(crate) fn for_each_series(
    metadata: &ParquetMetaData,
    file: &File,
    name: Option<&str>,
    mut visit: impl FnMut(Series) -> Result<(), Error>,
) -> Result<(), Error> {
    let mut rest = blob(metadata, file, SERIES_KEY)?;
    while !rest.is_empty() {
        // Every entry is field 1 of `Catalogue`, length-delimited.
        if rest.get_u8() != 0x0a {
            return Err(Error::Corrupt("series catalogue"));
        }
        let length = decode_length_delimiter(&mut rest)?;
        if length > rest.len() {
            return Err(Error::Corrupt("series catalogue"));
        }
        let entry = rest.split_to(length);
        if let Some(name) = name
            && SeriesName::decode(entry.clone())?.name != name.as_bytes()
        {
            continue;
        }
        visit(Series::decode(entry)?)?;
    }
    Ok(())
}

/// The Batch keys of a file, and for a compacted day its `through`.
pub(crate) fn keys_and_through(path: &Path) -> Result<(Vec<u64>, Option<u64>), Error> {
    let file = File::open(path)?;
    let reader = SerializedFileReader::new(file.try_clone()?)?;
    let metadata = reader.metadata();
    let through = footer_entry(metadata, THROUGH_KEY)
        .map(|n| n.parse().map_err(|_| Error::Corrupt("footer metadata")))
        .transpose()?;
    let keys = embedded::<Keys>(metadata, &file, BATCH_KEYS_KEY)?.keys;
    Ok((keys, through))
}

#[cfg(test)]
pub(crate) mod test_reader {
    use parquet::column::reader::get_typed_column_reader;
    use parquet::data_type::DataType;
    use parquet::file::reader::RowGroupReader;

    use super::*;

    fn column<T: DataType>(group: &dyn RowGroupReader, index: usize) -> Vec<Option<T::T>> {
        let rows = usize::try_from(group.metadata().num_rows()).unwrap();
        let mut reader = get_typed_column_reader::<T>(group.get_column_reader(index).unwrap());
        let (mut values, mut levels) = (Vec::new(), Vec::new());
        let max_level = group
            .metadata()
            .column(index)
            .column_descr()
            .max_def_level();
        let mut read = 0;
        while read < rows {
            read += reader
                .read_records(rows - read, Some(&mut levels), None, &mut values)
                .unwrap()
                .0;
        }
        let mut values = values.into_iter();
        if max_level == 0 {
            return values.map(Some).collect();
        }
        levels
            .into_iter()
            .map(|level| (level == 1).then(|| values.next().unwrap()))
            .collect()
    }

    /// Every row in file order, with the catalogue.
    pub(crate) fn read(path: &Path) -> (Vec<Series>, Vec<Row>) {
        let file = File::open(path).unwrap();
        let reader = SerializedFileReader::new(file.try_clone().unwrap()).unwrap();
        let metadata = reader.metadata();
        let series = embedded::<Catalogue>(metadata, &file, SERIES_KEY)
            .unwrap()
            .series;
        let bounds = embedded::<BoundsList>(metadata, &file, BOUNDS_KEY)
            .unwrap()
            .bounds;
        let mut rows = Vec::new();
        for index in 0..reader.num_row_groups() {
            let group = reader.get_row_group(index).unwrap();
            let group = group.as_ref();
            let id = column::<Int64Type>(group, 0);
            let time = column::<Int64Type>(group, 1);
            let start = column::<Int64Type>(group, 2);
            let flags = column::<Int32Type>(group, 3);
            let bound = column::<Int32Type>(group, 4);
            let int = column::<Int64Type>(group, 5);
            let double = column::<DoubleType>(group, 6);
            let blob = column::<ByteArrayType>(group, 7);
            for i in 0..id.len() {
                let value = int[i]
                    .map(Value::Int)
                    .or(double[i].map(Value::Double))
                    .or(blob[i]
                        .as_ref()
                        .map(|b| Value::Blob(b.data().to_vec().into())));
                rows.push(Row {
                    series: id[i].unwrap(),
                    time: time[i].unwrap().cast_unsigned(),
                    start_time: start[i].unwrap().cast_unsigned(),
                    flags: flags[i].unwrap().cast_unsigned(),
                    bounds: bound[i].map(|b| bounds[usize::try_from(b).unwrap()].clone()),
                    value,
                });
            }
        }
        (series, rows)
    }
}
