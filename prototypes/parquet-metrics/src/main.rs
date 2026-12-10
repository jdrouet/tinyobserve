//! Prototype: a closed metrics day file rewritten as Parquet, read without a query engine and
//! without arrow, through the `parquet` crate's column readers and writers.
//!
//!   convert <day.sqlite> <day.parquet>
//!   query   <day.sqlite> <day.parquet> <metric name> [step seconds]
//!
//! `query` aggregates the metric over the whole day from both files, checks they agree, and
//! prints time and peak memory for each.

use std::{collections::BTreeMap, env, fs::File, sync::Arc, time::Instant};

use anyhow::{Result, bail, ensure};
use bytes::Bytes;
use parquet::{
    basic::{Compression, Encoding, ZstdLevel},
    column::{
        reader::{ColumnReaderImpl, get_typed_column_reader},
        writer::{ColumnCloseResult, ColumnWriter, get_column_writer, get_typed_column_writer_mut},
    },
    data_type::{ByteArray, ByteArrayType, DataType, DoubleType, Int32Type, Int64Type},
    file::{
        properties::{EnabledStatistics, WriterProperties, WriterPropertiesPtr},
        reader::{FileReader, RowGroupReader, SerializedFileReader},
        statistics::Statistics,
        writer::{SerializedFileWriter, SerializedPageWriter, TrackedWrite},
    },
    schema::{
        parser::parse_message_type,
        types::{ColumnPath, SchemaDescriptor},
    },
};
use prost::Message;
use rusqlite::{Connection, OpenFlags, Statement, types::ValueRef};

const KIND_HISTOGRAM: i64 = 3;
const ROW_GROUP_ROWS: usize = 131_072;
// Rows held in memory at once, writing or reading; a row group holds only encoded pages.
const BATCH_ROWS: usize = 8_192;

// Column order matters: the reader addresses columns by the indexes below.
const SCHEMA: &str = "message point {
    required binary name (STRING);
    required int64 series;
    required int64 time;
    required int64 start_time;
    required int32 flags;
    optional int64 int_value;
    optional double real_value;
    optional int64 h_count;
    optional double h_sum;
    optional double h_min;
    optional double h_max;
    repeated int64 h_counts;
    repeated double h_bounds;
    optional binary blob;
}";
const NAME: usize = 0;
const SERIES: usize = 1;
const TIME: usize = 2;
const INT_VALUE: usize = 5;
const REAL_VALUE: usize = 6;
const H_COUNT: usize = 7;
const H_COUNTS: usize = 11;

// Same tags as the SQLite adapter's stored histogram.
#[derive(Clone, PartialEq, Message)]
struct Histogram {
    #[prost(fixed64, tag = "4")]
    count: u64,
    #[prost(double, optional, tag = "5")]
    sum: Option<f64>,
    #[prost(fixed64, repeated, tag = "6")]
    bucket_counts: Vec<u64>,
    #[prost(double, repeated, tag = "7")]
    explicit_bounds: Vec<f64>,
    #[prost(double, optional, tag = "11")]
    min: Option<f64>,
    #[prost(double, optional, tag = "12")]
    max: Option<f64>,
}

fn main() -> Result<()> {
    let args: Vec<String> = env::args().skip(1).collect();
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["convert", db, out] => convert(db, out),
        ["query", db, pq, name] => query(db, pq, name, 60),
        ["query", db, pq, name, step] => query(db, pq, name, step.parse()?),
        _ => bail!("usage: convert <db> <out> | query <db> <parquet> <metric> [step_secs]"),
    }
}

fn open(db: &str) -> Result<Connection> {
    Ok(Connection::open_with_flags(
        db,
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?)
}

/// Values and levels of one column for the current batch.
struct Col<T> {
    values: Vec<T>,
    def: Vec<i16>,
    rep: Vec<i16>,
}

impl<T> Default for Col<T> {
    fn default() -> Self {
        Self {
            values: Vec::new(),
            def: Vec::new(),
            rep: Vec::new(),
        }
    }
}

impl<T> Col<T> {
    fn set(&mut self, value: T) {
        self.values.push(value);
    }

    fn opt(&mut self, value: Option<T>) {
        self.def.push(i16::from(value.is_some()));
        self.values.extend(value);
    }

    fn list(&mut self, values: impl IntoIterator<Item = T>) {
        let before = self.values.len();
        self.values.extend(values);
        let n = self.values.len() - before;
        self.rep.push(0);
        if n == 0 {
            self.def.push(0);
        } else {
            self.def.extend(std::iter::repeat_n(1, n));
            self.rep.extend(std::iter::repeat_n(1, n - 1));
        }
    }

    fn write<D: DataType<T = T>>(&mut self, writer: &mut ColumnWriter<'_>) -> Result<()> {
        let def = (!self.def.is_empty()).then_some(self.def.as_slice());
        let rep = (!self.rep.is_empty()).then_some(self.rep.as_slice());
        get_typed_column_writer_mut::<D>(writer).write_batch(&self.values, def, rep)?;
        self.values.clear();
        self.def.clear();
        self.rep.clear();
        Ok(())
    }
}

#[derive(Default)]
struct Batch {
    name: Col<ByteArray>,
    series: Col<i64>,
    time: Col<i64>,
    start_time: Col<i64>,
    flags: Col<i32>,
    int_value: Col<i64>,
    real_value: Col<f64>,
    h_count: Col<i64>,
    h_sum: Col<f64>,
    h_min: Col<f64>,
    h_max: Col<f64>,
    h_counts: Col<i64>,
    h_bounds: Col<f64>,
    blob: Col<ByteArray>,
}

impl Batch {
    #[allow(clippy::cast_possible_wrap)] // OTLP counts are stored as int64 and fit
    fn push(&mut self, name: &ByteArray, kind: i64, row: &rusqlite::Row<'_>) -> Result<()> {
        self.name.set(name.clone());
        self.series.set(row.get(0)?);
        self.time.set(row.get(1)?);
        self.start_time.set(row.get(2)?);
        self.flags.set(row.get(3)?);
        match row.get_ref(4)? {
            ValueRef::Blob(bytes) if kind == KIND_HISTOGRAM => {
                let h = Histogram::decode(bytes)?;
                self.int_value.opt(None);
                self.real_value.opt(None);
                self.h_count.opt(Some(h.count as i64));
                self.h_sum.opt(h.sum);
                self.h_min.opt(h.min);
                self.h_max.opt(h.max);
                self.h_counts
                    .list(h.bucket_counts.into_iter().map(|c| c as i64));
                self.h_bounds.list(h.explicit_bounds);
                self.blob.opt(None);
            }
            value => {
                let (int, real, blob) = match value {
                    ValueRef::Integer(v) => (Some(v), None, None),
                    ValueRef::Real(v) => (None, Some(v), None),
                    ValueRef::Null => (None, None, None),
                    ValueRef::Blob(b) => (None, None, Some(ByteArray::from(b.to_vec()))),
                    ValueRef::Text(_) => bail!("text value"),
                };
                self.int_value.opt(int);
                self.real_value.opt(real);
                self.h_count.opt(None);
                self.h_sum.opt(None);
                self.h_min.opt(None);
                self.h_max.opt(None);
                self.h_counts.list([]);
                self.h_bounds.list([]);
                self.blob.opt(blob);
            }
        }
        Ok(())
    }

    /// Encodes the batch into the row group's column writers, in schema order, and empties it.
    fn write(&mut self, w: &mut [ColumnWriter<'_>]) -> Result<()> {
        self.name.write::<ByteArrayType>(&mut w[0])?;
        self.series.write::<Int64Type>(&mut w[1])?;
        self.time.write::<Int64Type>(&mut w[2])?;
        self.start_time.write::<Int64Type>(&mut w[3])?;
        self.flags.write::<Int32Type>(&mut w[4])?;
        self.int_value.write::<Int64Type>(&mut w[5])?;
        self.real_value.write::<DoubleType>(&mut w[6])?;
        self.h_count.write::<Int64Type>(&mut w[7])?;
        self.h_sum.write::<DoubleType>(&mut w[8])?;
        self.h_min.write::<DoubleType>(&mut w[9])?;
        self.h_max.write::<DoubleType>(&mut w[10])?;
        self.h_counts.write::<Int64Type>(&mut w[11])?;
        self.h_bounds.write::<DoubleType>(&mut w[12])?;
        self.blob.write::<ByteArrayType>(&mut w[13])?;
        Ok(())
    }
}

/// Points in name, series and time order, handed out a batch at a time.
struct Source<'c> {
    stmt: Statement<'c>,
    series: Vec<(i64, i64, ByteArray)>,
    at: usize,
    // Keyset position within the current series: (time, rowid) of the last row handed out.
    after: (i64, i64),
}

impl<'c> Source<'c> {
    fn new(conn: &'c Connection) -> Result<Self> {
        // Name order keeps a metric's series in neighbouring row groups, so a query reads few.
        let series = conn
            .prepare("SELECT id, kind, name FROM series ORDER BY name, id")?
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    ByteArray::from(r.get::<_, String>(2)?.as_str()),
                ))
            })?
            .collect::<rusqlite::Result<_>>()?;
        let stmt = conn.prepare(
            "SELECT series, time, start_time, flags, value, rowid FROM points
             WHERE series = ?1 AND (time, rowid) > (?2, ?3) ORDER BY time, rowid LIMIT ?4",
        )?;
        Ok(Self {
            stmt,
            series,
            at: 0,
            after: (i64::MIN, i64::MIN),
        })
    }

    /// Appends up to `max` rows to `batch`; returns how many, 0 at the end.
    fn fill(&mut self, batch: &mut Batch, max: usize) -> Result<usize> {
        let Self {
            stmt,
            series,
            at,
            after,
        } = self;
        let mut n = 0;
        while n < max && *at < series.len() {
            let (id, kind, name) = &series[*at];
            let want = max - n;
            let mut rows = stmt.query((id, after.0, after.1, i64::try_from(want)?))?;
            let mut got = 0;
            while let Some(row) = rows.next()? {
                batch.push(name, *kind, row)?;
                *after = (row.get(1)?, row.get(5)?);
                got += 1;
            }
            n += got;
            if got < want {
                *at += 1;
                *after = (i64::MIN, i64::MIN);
            }
        }
        Ok(n)
    }
}

/// Writes one row group, encoding batch by batch; returns its row count, 0 when the source is done.
fn write_row_group(
    file: &mut SerializedFileWriter<File>,
    schema: &SchemaDescriptor,
    props: &WriterPropertiesPtr,
    source: &mut Source<'_>,
    batch: &mut Batch,
) -> Result<usize> {
    let mut sinks: Vec<TrackedWrite<Vec<u8>>> = (0..schema.num_columns())
        .map(|_| TrackedWrite::new(Vec::new()))
        .collect();
    let mut writers: Vec<ColumnWriter<'_>> = sinks
        .iter_mut()
        .zip(schema.columns())
        .map(|(sink, descr)| {
            get_column_writer(
                descr.clone(),
                props.clone(),
                Box::new(SerializedPageWriter::new(sink)),
            )
        })
        .collect();
    let mut rows = 0;
    while rows < ROW_GROUP_ROWS {
        let n = source.fill(batch, BATCH_ROWS.min(ROW_GROUP_ROWS - rows))?;
        if n == 0 {
            break;
        }
        batch.write(&mut writers)?;
        rows += n;
    }
    let closed: Vec<ColumnCloseResult> = writers
        .into_iter()
        .map(ColumnWriter::close)
        .collect::<parquet::errors::Result<_>>()?;
    if rows == 0 {
        return Ok(0);
    }
    let mut rg = file.next_row_group()?;
    for (sink, close) in sinks.into_iter().zip(closed) {
        rg.append_column(&Bytes::from(sink.into_inner()?), close)?;
    }
    rg.close()?;
    Ok(rows)
}

fn convert(db: &str, out: &str) -> Result<()> {
    let started = Instant::now();
    let conn = open(db)?;

    let mut props = WriterProperties::builder()
        .set_compression(Compression::ZSTD(ZstdLevel::try_new(3)?))
        .set_statistics_enabled(EnabledStatistics::Page);
    for col in ["series", "time", "start_time", "int_value"] {
        props = props
            .set_column_dictionary_enabled(ColumnPath::from(col), false)
            .set_column_encoding(ColumnPath::from(col), Encoding::DELTA_BINARY_PACKED);
    }
    props = props
        .set_column_dictionary_enabled(ColumnPath::from("real_value"), false)
        .set_column_encoding(ColumnPath::from("real_value"), Encoding::BYTE_STREAM_SPLIT);
    let props = Arc::new(props.build());

    let mut file = SerializedFileWriter::new(
        File::create(out)?,
        Arc::new(parse_message_type(SCHEMA)?),
        props.clone(),
    )?;
    let schema = file.schema_descr().clone();
    let mut source = Source::new(&conn)?;
    let mut batch = Batch::default();
    let mut total = 0;
    loop {
        let rows = write_row_group(&mut file, &schema, &props, &mut source, &mut batch)?;
        if rows == 0 {
            break;
        }
        total += rows;
    }
    let meta = file.close()?;
    println!(
        "converted {total} points into {} row groups in {:.1}s, peak RSS {} MiB",
        meta.num_row_groups(),
        started.elapsed().as_secs_f64(),
        peak_rss_mib()
    );
    Ok(())
}

/// Per step: number of points, and the sum of their values (histograms: of their counts).
type Steps = BTreeMap<i64, (u64, f64)>;

fn query(db: &str, pq: &str, name: &str, step_secs: i64) -> Result<()> {
    let conn = open(db)?;
    let mut ids: Vec<i64> = conn
        .prepare("SELECT id FROM series WHERE name = ?")?
        .query_map([name], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    ensure!(!ids.is_empty(), "no series named {name}");
    ids.sort_unstable();
    let (start, end): (i64, i64) =
        conn.query_row("SELECT min(time), max(time) + 1 FROM points", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
    let step = step_secs * 1_000_000_000;

    let t = Instant::now();
    let from_sqlite = query_sqlite(&conn, &ids, start, end, step)?;
    let sqlite_secs = t.elapsed().as_secs_f64();
    let sqlite_rss = peak_rss_mib();
    drop(conn);

    let t = Instant::now();
    let (from_parquet, groups_read, groups_total) =
        query_parquet(pq, name, &ids, start, end, step)?;
    let parquet_secs = t.elapsed().as_secs_f64();

    let points: u64 = from_sqlite.values().map(|v| v.0).sum();
    ensure!(
        same(&from_sqlite, &from_parquet),
        "results differ: sqlite {} steps, parquet {} steps",
        from_sqlite.len(),
        from_parquet.len()
    );
    println!(
        "{name}: {} series, {points} points, {} steps, results equal\n  sqlite  {sqlite_secs:.3}s (peak RSS {sqlite_rss} MiB)\n  parquet {parquet_secs:.3}s (peak RSS {} MiB), read {groups_read}/{groups_total} row groups",
        ids.len(),
        from_sqlite.len(),
        peak_rss_mib()
    );
    Ok(())
}

fn same(a: &Steps, b: &Steps) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|((ka, (na, sa)), (kb, (nb, sb)))| {
            ka == kb && na == nb && (sa == sb || (sa - sb).abs() <= 1e-9 * sa.abs().max(1.0))
        })
}

#[allow(clippy::cast_precision_loss)] // aggregation is approximate by nature
fn query_sqlite(conn: &Connection, ids: &[i64], start: i64, end: i64, step: i64) -> Result<Steps> {
    let mut steps = Steps::new();
    let mut stmt =
        conn.prepare("SELECT time, value FROM points WHERE series = ? AND time >= ? AND time < ?")?;
    for id in ids {
        let mut rows = stmt.query((id, start, end))?;
        while let Some(row) = rows.next()? {
            let time: i64 = row.get(0)?;
            let value = match row.get_ref(1)? {
                ValueRef::Integer(v) => v as f64,
                ValueRef::Real(v) => v,
                ValueRef::Null => continue,
                // Decoded in full, as the adapter does to read bucket counts.
                ValueRef::Blob(b) => Histogram::decode(b)?.count as f64,
                ValueRef::Text(_) => bail!("text value"),
            };
            let entry = steps.entry((time - start) / step).or_default();
            entry.0 += 1;
            entry.1 += value;
        }
    }
    Ok(steps)
}

/// A column chunk read a batch of records at a time.
struct ColumnBatches<T: DataType> {
    reader: ColumnReaderImpl<T>,
    optional: bool,
    repeated: bool,
    values: Vec<T::T>,
    def: Vec<i16>,
    rep: Vec<i16>,
}

impl<T: DataType> ColumnBatches<T> {
    fn new(rg: &dyn RowGroupReader, index: usize) -> Result<Self> {
        let descr = rg.metadata().column(index).column_descr_ptr();
        Ok(Self {
            reader: get_typed_column_reader::<T>(rg.get_column_reader(index)?),
            optional: descr.max_def_level() > 0,
            repeated: descr.max_rep_level() > 0,
            values: Vec::new(),
            def: Vec::new(),
            rep: Vec::new(),
        })
    }

    /// Replaces the buffers with the next `rows` records.
    fn next(&mut self, rows: usize) -> Result<()> {
        self.values.clear();
        self.def.clear();
        self.rep.clear();
        let (read, _, _) = self.reader.read_records(
            rows,
            self.optional.then_some(&mut self.def),
            self.repeated.then_some(&mut self.rep),
            &mut self.values,
        )?;
        ensure!(read == rows, "read {read} of {rows} records");
        Ok(())
    }
}

impl<T: DataType> ColumnBatches<T>
where
    T::T: Copy,
{
    /// The value of each record of an optional, non-repeated column.
    fn per_row(&self) -> impl Iterator<Item = Option<T::T>> + '_ {
        let mut values = self.values.iter();
        self.def.iter().map(move |d| {
            if *d == 1 {
                values.next().copied()
            } else {
                None
            }
        })
    }
}

fn int_stats(stats: Option<&Statistics>) -> Option<(i64, i64)> {
    match stats? {
        Statistics::Int64(s) => Some((*s.min_opt()?, *s.max_opt()?)),
        _ => None,
    }
}

#[allow(clippy::cast_precision_loss)] // aggregation is approximate by nature
fn query_parquet(
    path: &str,
    name: &str,
    ids: &[i64],
    start: i64,
    end: i64,
    step: i64,
) -> Result<(Steps, usize, usize)> {
    let reader = SerializedFileReader::new(File::open(path)?)?;
    let meta = reader.metadata();
    let total = meta.num_row_groups();
    let mut steps = Steps::new();
    let mut read = 0;
    for i in 0..total {
        let rg_meta = meta.row_group(i);
        // Rows are sorted by name, so the name range prunes; hashed series ids do not.
        let name_hit = match rg_meta.column(NAME).statistics() {
            Some(Statistics::ByteArray(s)) => match (s.min_opt(), s.max_opt()) {
                (Some(lo), Some(hi)) => {
                    lo.data() <= name.as_bytes() && name.as_bytes() <= hi.data()
                }
                _ => true,
            },
            _ => true,
        };
        let time_hit = int_stats(rg_meta.column(TIME).statistics())
            .is_none_or(|(lo, hi)| lo < end && hi >= start);
        if !(name_hit && time_hit) {
            continue;
        }
        read += 1;
        let rg = reader.get_row_group(i)?;
        let rg = rg.as_ref();
        let mut series = ColumnBatches::<Int64Type>::new(rg, SERIES)?;
        let mut time = ColumnBatches::<Int64Type>::new(rg, TIME)?;
        let mut ints = ColumnBatches::<Int64Type>::new(rg, INT_VALUE)?;
        let mut reals = ColumnBatches::<DoubleType>::new(rg, REAL_VALUE)?;
        let mut counts = ColumnBatches::<Int64Type>::new(rg, H_COUNT)?;
        // Decoded too, as a p95 query would.
        let mut buckets = ColumnBatches::<Int64Type>::new(rg, H_COUNTS)?;
        let mut left = usize::try_from(rg_meta.num_rows())?;
        while left > 0 {
            let n = left.min(BATCH_ROWS);
            series.next(n)?;
            time.next(n)?;
            ints.next(n)?;
            reals.next(n)?;
            counts.next(n)?;
            buckets.next(n)?;
            left -= n;
            let rows = series
                .values
                .iter()
                .zip(&time.values)
                .zip(ints.per_row().zip(reals.per_row()).zip(counts.per_row()));
            for ((id, t), ((int, real), count)) in rows {
                if *t < start || *t >= end || ids.binary_search(id).is_err() {
                    continue;
                }
                let Some(value) = int.map(|v| v as f64).or(real).or(count.map(|v| v as f64)) else {
                    continue;
                };
                let entry = steps.entry((t - start) / step).or_default();
                entry.0 += 1;
                entry.1 += value;
            }
        }
    }
    Ok((steps, read, total))
}

fn peak_rss_mib() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmHWM:"))
                .and_then(|l| l.split_whitespace().nth(1)?.parse::<u64>().ok())
        })
        .map_or(0, |kib| kib / 1024)
}
