//! Prototype: a closed metrics day file rewritten as Parquet, read without a query engine.
//!
//!   convert <day.sqlite> <day.parquet>
//!   query   <day.sqlite> <day.parquet> <metric name> [step seconds]
//!
//! `query` aggregates the metric over the whole day from both files, checks they agree, and
//! prints time and peak memory for each.

use std::{collections::BTreeMap, env, fs::File, sync::Arc, time::Instant};

use anyhow::{Result, bail, ensure};
use arrow_array::{
    Array, ArrayRef, Float64Array, Int64Array, ListArray, RecordBatch, UInt64Array,
    builder::{
        BinaryBuilder, Float64Builder, Int32Builder, Int64Builder, ListBuilder, StringBuilder,
        UInt64Builder,
    },
    cast::AsArray,
    types::{Float64Type, Int64Type, UInt64Type},
};
use arrow_schema::{DataType, Field, Schema};
use parquet::{
    arrow::{ArrowWriter, ProjectionMask, arrow_reader::ParquetRecordBatchReaderBuilder},
    basic::{Compression, Encoding, ZstdLevel},
    file::{
        properties::{EnabledStatistics, WriterProperties},
        statistics::Statistics,
    },
    schema::types::ColumnPath,
};
use prost::Message;
use rusqlite::{Connection, OpenFlags, types::ValueRef};

const KIND_HISTOGRAM: i64 = 3;
const ROW_GROUP_ROWS: usize = 131_072;
const BATCH_ROWS: usize = 8_192;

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

fn schema() -> Arc<Schema> {
    let list = |t: DataType| DataType::List(Arc::new(Field::new("item", t, false)));
    Arc::new(Schema::new(vec![
        Field::new("name", DataType::Utf8, false),
        Field::new("series", DataType::Int64, false),
        Field::new("time", DataType::Int64, false),
        Field::new("start_time", DataType::Int64, false),
        Field::new("flags", DataType::Int32, false),
        Field::new("int_value", DataType::Int64, true),
        Field::new("real_value", DataType::Float64, true),
        Field::new("h_count", DataType::UInt64, true),
        Field::new("h_sum", DataType::Float64, true),
        Field::new("h_min", DataType::Float64, true),
        Field::new("h_max", DataType::Float64, true),
        Field::new("h_counts", list(DataType::UInt64), true),
        Field::new("h_bounds", list(DataType::Float64), true),
        // Summaries, kept as the adapter stores them.
        Field::new("blob", DataType::Binary, true),
    ]))
}

struct Builders {
    name: StringBuilder,
    series: Int64Builder,
    time: Int64Builder,
    start_time: Int64Builder,
    flags: Int32Builder,
    int_value: Int64Builder,
    real_value: Float64Builder,
    h_count: UInt64Builder,
    h_sum: Float64Builder,
    h_min: Float64Builder,
    h_max: Float64Builder,
    h_counts: ListBuilder<UInt64Builder>,
    h_bounds: ListBuilder<Float64Builder>,
    blob: BinaryBuilder,
    len: usize,
}

impl Builders {
    fn new() -> Self {
        let item = |f: &Field| f.clone();
        let schema = schema();
        let inner = |name: &str| match schema.field_with_name(name).unwrap().data_type() {
            DataType::List(f) => item(f),
            _ => unreachable!(),
        };
        Self {
            name: StringBuilder::new(),
            series: Int64Builder::new(),
            time: Int64Builder::new(),
            start_time: Int64Builder::new(),
            flags: Int32Builder::new(),
            int_value: Int64Builder::new(),
            real_value: Float64Builder::new(),
            h_count: UInt64Builder::new(),
            h_sum: Float64Builder::new(),
            h_min: Float64Builder::new(),
            h_max: Float64Builder::new(),
            h_counts: ListBuilder::new(UInt64Builder::new()).with_field(inner("h_counts")),
            h_bounds: ListBuilder::new(Float64Builder::new()).with_field(inner("h_bounds")),
            blob: BinaryBuilder::new(),
            len: 0,
        }
    }

    fn histogram_nulls(&mut self) {
        self.h_count.append_null();
        self.h_sum.append_null();
        self.h_min.append_null();
        self.h_max.append_null();
        self.h_counts.append_null();
        self.h_bounds.append_null();
    }

    fn finish(&mut self) -> Result<RecordBatch> {
        self.len = 0;
        let columns: Vec<ArrayRef> = vec![
            Arc::new(self.name.finish()),
            Arc::new(self.series.finish()),
            Arc::new(self.time.finish()),
            Arc::new(self.start_time.finish()),
            Arc::new(self.flags.finish()),
            Arc::new(self.int_value.finish()),
            Arc::new(self.real_value.finish()),
            Arc::new(self.h_count.finish()),
            Arc::new(self.h_sum.finish()),
            Arc::new(self.h_min.finish()),
            Arc::new(self.h_max.finish()),
            Arc::new(self.h_counts.finish()),
            Arc::new(self.h_bounds.finish()),
            Arc::new(self.blob.finish()),
        ];
        Ok(RecordBatch::try_new(schema(), columns)?)
    }
}

fn convert(db: &str, out: &str) -> Result<()> {
    let started = Instant::now();
    let conn = open(db)?;
    // Name order keeps a metric's series in neighbouring row groups, so a query reads few of them.
    let series: Vec<(i64, i64, String)> = conn
        .prepare("SELECT id, kind, name FROM series ORDER BY name, id")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;

    let delta = |b: parquet::file::properties::WriterPropertiesBuilder, col: &str| {
        b.set_column_dictionary_enabled(ColumnPath::from(col), false)
            .set_column_encoding(ColumnPath::from(col), Encoding::DELTA_BINARY_PACKED)
    };
    let mut props = WriterProperties::builder()
        .set_compression(Compression::ZSTD(ZstdLevel::try_new(3)?))
        .set_max_row_group_row_count(Some(ROW_GROUP_ROWS))
        .set_statistics_enabled(EnabledStatistics::Page);
    for col in ["series", "time", "start_time", "int_value"] {
        props = delta(props, col);
    }
    props = props
        .set_column_dictionary_enabled(ColumnPath::from("real_value"), false)
        .set_column_encoding(ColumnPath::from("real_value"), Encoding::BYTE_STREAM_SPLIT);

    let mut writer = ArrowWriter::try_new(File::create(out)?, schema(), Some(props.build()))?;
    let mut b = Builders::new();
    let mut stmt = conn.prepare(
        "SELECT series, time, start_time, flags, value FROM points WHERE series = ? ORDER BY time",
    )?;
    let mut total = 0u64;
    for (id, kind, name) in series {
        let mut rows = stmt.query([id])?;
        while let Some(row) = rows.next()? {
            b.name.append_value(&name);
            b.series.append_value(row.get(0)?);
            b.time.append_value(row.get(1)?);
            b.start_time.append_value(row.get(2)?);
            b.flags.append_value(row.get(3)?);
            match row.get_ref(4)? {
                ValueRef::Integer(v) => {
                    b.int_value.append_value(v);
                    b.real_value.append_null();
                    b.histogram_nulls();
                    b.blob.append_null();
                }
                ValueRef::Real(v) => {
                    b.int_value.append_null();
                    b.real_value.append_value(v);
                    b.histogram_nulls();
                    b.blob.append_null();
                }
                ValueRef::Null => {
                    b.int_value.append_null();
                    b.real_value.append_null();
                    b.histogram_nulls();
                    b.blob.append_null();
                }
                ValueRef::Blob(bytes) if kind == KIND_HISTOGRAM => {
                    let h = Histogram::decode(bytes)?;
                    b.int_value.append_null();
                    b.real_value.append_null();
                    b.h_count.append_value(h.count);
                    b.h_sum.append_option(h.sum);
                    b.h_min.append_option(h.min);
                    b.h_max.append_option(h.max);
                    b.h_counts
                        .append_value(h.bucket_counts.into_iter().map(Some));
                    b.h_bounds
                        .append_value(h.explicit_bounds.into_iter().map(Some));
                    b.blob.append_null();
                }
                ValueRef::Blob(bytes) => {
                    b.int_value.append_null();
                    b.real_value.append_null();
                    b.histogram_nulls();
                    b.blob.append_value(bytes);
                }
                ValueRef::Text(_) => bail!("text value in series {id}"),
            }
            b.len += 1;
            total += 1;
            if b.len == BATCH_ROWS {
                writer.write(&b.finish()?)?;
            }
        }
    }
    if b.len > 0 {
        writer.write(&b.finish()?)?;
    }
    let meta = writer.close()?;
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

fn int_stats(stats: Option<&Statistics>) -> Option<(i64, i64)> {
    match stats? {
        Statistics::Int64(s) => Some((*s.min_opt()?, *s.max_opt()?)),
        _ => None,
    }
}

fn query_parquet(
    path: &str,
    name: &str,
    ids: &[i64],
    start: i64,
    end: i64,
    step: i64,
) -> Result<(Steps, usize, usize)> {
    let builder = ParquetRecordBatchReaderBuilder::try_new(File::open(path)?)?;
    let meta = builder.metadata().clone();
    let total = meta.num_row_groups();
    // Row-group pruning from the series and time column statistics.
    let groups: Vec<usize> = (0..total)
        .filter(|&i| {
            let rg = meta.row_group(i);
            let time = int_stats(rg.column(2).statistics());
            // Rows are sorted by name, so the name range prunes; hashed series ids do not.
            let series_hit = match rg.column(0).statistics() {
                Some(Statistics::ByteArray(s)) => match (s.min_opt(), s.max_opt()) {
                    (Some(lo), Some(hi)) => {
                        lo.data() <= name.as_bytes() && name.as_bytes() <= hi.data()
                    }
                    _ => true,
                },
                _ => true,
            };
            let time_hit = time.is_none_or(|(lo, hi)| lo < end && hi >= start);
            series_hit && time_hit
        })
        .collect();
    let read = groups.len();
    let mask = ProjectionMask::roots(
        builder.parquet_schema(),
        [1, 2, 5, 6, 7, 11], // series, time, int_value, real_value, h_count, h_counts
    );
    let reader = builder
        .with_row_groups(groups)
        .with_projection(mask)
        .with_batch_size(BATCH_ROWS)
        .build()?;

    let mut steps = Steps::new();
    for batch in reader {
        let batch = batch?;
        let series = batch.column(0).as_primitive::<Int64Type>();
        let time = batch.column(1).as_primitive::<Int64Type>();
        let ints: &Int64Array = batch.column(2).as_primitive::<Int64Type>();
        let reals: &Float64Array = batch.column(3).as_primitive::<Float64Type>();
        let counts: &UInt64Array = batch.column(4).as_primitive::<UInt64Type>();
        // Touch the buckets so the comparison includes decoding them, as a p95 query would.
        let buckets: &ListArray = batch.column(5).as_list::<i32>();
        let _ = buckets.values().len();
        for row in 0..batch.num_rows() {
            let t = time.value(row);
            if t < start || t >= end || ids.binary_search(&series.value(row)).is_err() {
                continue;
            }
            let value = if ints.is_valid(row) {
                ints.value(row) as f64
            } else if reals.is_valid(row) {
                reals.value(row)
            } else if counts.is_valid(row) {
                counts.value(row) as f64
            } else {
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
