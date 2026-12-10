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
use parquet::{
    basic::{Compression, Encoding, ZstdLevel},
    column::reader::get_typed_column_reader,
    data_type::{ByteArray, ByteArrayType, DataType, DoubleType, Int32Type, Int64Type},
    file::{
        properties::{EnabledStatistics, WriterProperties},
        reader::{FileReader, RowGroupReader, SerializedFileReader},
        statistics::Statistics,
        writer::{SerializedFileWriter, SerializedRowGroupWriter},
    },
    schema::{parser::parse_message_type, types::ColumnPath},
};
use prost::Message;
use rusqlite::{Connection, OpenFlags, types::ValueRef};

const KIND_HISTOGRAM: i64 = 3;
const ROW_GROUP_ROWS: usize = 131_072;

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

/// Values and levels of one column for the current row group.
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

    fn write<D: DataType<T = T>>(
        &mut self,
        rg: &mut SerializedRowGroupWriter<'_, File>,
    ) -> Result<()> {
        let mut col = rg.next_column()?.expect("schema and writer agree");
        let def = (!self.def.is_empty()).then_some(self.def.as_slice());
        let rep = (!self.rep.is_empty()).then_some(self.rep.as_slice());
        col.typed::<D>().write_batch(&self.values, def, rep)?;
        col.close()?;
        self.values.clear();
        self.def.clear();
        self.rep.clear();
        Ok(())
    }
}

#[derive(Default)]
struct RowGroup {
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
    rows: usize,
}

impl RowGroup {
    fn no_histogram(&mut self) {
        self.h_count.opt(None);
        self.h_sum.opt(None);
        self.h_min.opt(None);
        self.h_max.opt(None);
        self.h_counts.list([]);
        self.h_bounds.list([]);
    }

    fn flush(&mut self, file: &mut SerializedFileWriter<File>) -> Result<()> {
        let mut rg = file.next_row_group()?;
        self.name.write::<ByteArrayType>(&mut rg)?;
        self.series.write::<Int64Type>(&mut rg)?;
        self.time.write::<Int64Type>(&mut rg)?;
        self.start_time.write::<Int64Type>(&mut rg)?;
        self.flags.write::<Int32Type>(&mut rg)?;
        self.int_value.write::<Int64Type>(&mut rg)?;
        self.real_value.write::<DoubleType>(&mut rg)?;
        self.h_count.write::<Int64Type>(&mut rg)?;
        self.h_sum.write::<DoubleType>(&mut rg)?;
        self.h_min.write::<DoubleType>(&mut rg)?;
        self.h_max.write::<DoubleType>(&mut rg)?;
        self.h_counts.write::<Int64Type>(&mut rg)?;
        self.h_bounds.write::<DoubleType>(&mut rg)?;
        self.blob.write::<ByteArrayType>(&mut rg)?;
        rg.close()?;
        self.rows = 0;
        Ok(())
    }
}

#[allow(clippy::cast_possible_wrap)] // OTLP counts are stored as int64 and fit
fn convert(db: &str, out: &str) -> Result<()> {
    let started = Instant::now();
    let conn = open(db)?;
    // Name order keeps a metric's series in neighbouring row groups, so a query reads few of them.
    let series: Vec<(i64, i64, String)> = conn
        .prepare("SELECT id, kind, name FROM series ORDER BY name, id")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;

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

    let mut file = SerializedFileWriter::new(
        File::create(out)?,
        Arc::new(parse_message_type(SCHEMA)?),
        Arc::new(props.build()),
    )?;
    let mut g = RowGroup::default();
    let mut stmt = conn.prepare(
        "SELECT series, time, start_time, flags, value FROM points WHERE series = ? ORDER BY time",
    )?;
    let mut total = 0u64;
    for (id, kind, name) in series {
        let name = ByteArray::from(name.as_str());
        let mut rows = stmt.query([id])?;
        while let Some(row) = rows.next()? {
            g.name.set(name.clone());
            g.series.set(row.get(0)?);
            g.time.set(row.get(1)?);
            g.start_time.set(row.get(2)?);
            g.flags.set(row.get(3)?);
            match row.get_ref(4)? {
                ValueRef::Blob(bytes) if kind == KIND_HISTOGRAM => {
                    let h = Histogram::decode(bytes)?;
                    g.int_value.opt(None);
                    g.real_value.opt(None);
                    g.h_count.opt(Some(h.count as i64));
                    g.h_sum.opt(h.sum);
                    g.h_min.opt(h.min);
                    g.h_max.opt(h.max);
                    g.h_counts
                        .list(h.bucket_counts.into_iter().map(|c| c as i64));
                    g.h_bounds.list(h.explicit_bounds);
                    g.blob.opt(None);
                }
                value => {
                    let (int, real, blob) = match value {
                        ValueRef::Integer(v) => (Some(v), None, None),
                        ValueRef::Real(v) => (None, Some(v), None),
                        ValueRef::Null => (None, None, None),
                        ValueRef::Blob(b) => (None, None, Some(ByteArray::from(b.to_vec()))),
                        ValueRef::Text(_) => bail!("text value in series {id}"),
                    };
                    g.int_value.opt(int);
                    g.real_value.opt(real);
                    g.no_histogram();
                    g.blob.opt(blob);
                }
            }
            g.rows += 1;
            total += 1;
            if g.rows == ROW_GROUP_ROWS {
                g.flush(&mut file)?;
            }
        }
    }
    if g.rows > 0 {
        g.flush(&mut file)?;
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

/// One column chunk read whole: its values, and its definition levels unless it is required.
fn read_column<T: DataType>(
    rg: &dyn RowGroupReader,
    index: usize,
    rows: usize,
) -> Result<(Vec<T::T>, Vec<i16>)> {
    let descr = rg.metadata().column(index).column_descr_ptr();
    let mut reader = get_typed_column_reader::<T>(rg.get_column_reader(index)?);
    let (mut values, mut def, mut rep) = (Vec::new(), Vec::new(), Vec::new());
    let (read, _, _) = reader.read_records(
        rows,
        (descr.max_def_level() > 0).then_some(&mut def),
        (descr.max_rep_level() > 0).then_some(&mut rep),
        &mut values,
    )?;
    ensure!(read == rows, "column {index}: read {read} of {rows} rows");
    Ok((values, def))
}

/// Expands an optional column to one entry per row.
fn per_row<T: Copy>(values: &[T], def: &[i16]) -> Vec<Option<T>> {
    let mut values = values.iter();
    def.iter()
        .map(|d| {
            if *d == 1 {
                values.next().copied()
            } else {
                None
            }
        })
        .collect()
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
        let rows = usize::try_from(rg_meta.num_rows())?;
        let rg = reader.get_row_group(i)?;
        let rg = rg.as_ref();
        let (series, _) = read_column::<Int64Type>(rg, SERIES, rows)?;
        let (time, _) = read_column::<Int64Type>(rg, TIME, rows)?;
        let (ints, def) = read_column::<Int64Type>(rg, INT_VALUE, rows)?;
        let ints = per_row(&ints, &def);
        let (reals, def) = read_column::<DoubleType>(rg, REAL_VALUE, rows)?;
        let reals = per_row(&reals, &def);
        let (counts, def) = read_column::<Int64Type>(rg, H_COUNT, rows)?;
        let counts = per_row(&counts, &def);
        // Decode the buckets too, as a p95 query would.
        let _buckets = read_column::<Int64Type>(rg, H_COUNTS, rows)?;
        for row in 0..rows {
            let t = time[row];
            if t < start || t >= end || ids.binary_search(&series[row]).is_err() {
                continue;
            }
            let Some(value) = ints[row]
                .map(|v| v as f64)
                .or(reals[row])
                .or(counts[row].map(|v| v as f64))
            else {
                continue;
            };
            let entry = steps.entry((t - start) / step).or_default();
            entry.0 += 1;
            entry.1 += value;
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
