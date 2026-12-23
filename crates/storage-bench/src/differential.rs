//! The `SQLite` and Parquet adapters on the cases the bench dataset lacks, in every state a
//! Parquet store goes through. Values are compared through `Debug`, which tells `-0.0` from `0.0`.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use tinyobserve_telemetry::{
    Aggregation, AnyValue, Buckets, Histogram, KeyValue, MetricQuery, MetricStore, Number, Point,
    PointValue, Quantile, Summary, Temporality,
};
use tinyobserve_telemetry_parquet::ParquetMetricStore;
use tinyobserve_telemetry_sqlite::{SqliteLogStore, SqliteStore};

const SECOND: u64 = 1_000_000_000;
/// 2026-12-10T00:00:00Z.
const MIDNIGHT: u64 = 1_796_860_800 * SECOND;
const BIG: i64 = (1 << 53) + 1;

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn point(name: &str, offset: i64, value: PointValue) -> Point {
    Point {
        name: name.into(),
        unit: "1".into(),
        resource_attributes: vec![KeyValue {
            key: "service.name".into(),
            value: Some(AnyValue::String("a".into())),
        }]
        .into(),
        attributes: vec![],
        start_time_unix_nano: 0,
        time_unix_nano: MIDNIGHT.checked_add_signed(offset * 1_000_000_000).unwrap(),
        flags: 0,
        value,
    }
}

fn on(mut point: Point, service: &str) -> Point {
    point.resource_attributes = vec![KeyValue {
        key: "service.name".into(),
        value: Some(AnyValue::String(service.into())),
    }]
    .into();
    point
}

fn flagged(mut point: Point, flags: u32) -> Point {
    point.flags = flags;
    point
}

fn gauge(offset: i64, value: f64) -> Point {
    point("odd", offset, PointValue::Gauge(Number::Double(value)))
}

fn sum(name: &str, offset: i64, value: i64, temporality: Temporality) -> Point {
    let value = PointValue::Sum {
        value: Number::Int(value),
        monotonic: true,
        temporality,
    };
    point(name, offset, value)
}

fn big(offset: i64, value: i64) -> Point {
    sum("big", offset, value, Temporality::Cumulative)
}

fn delta(offset: i64, value: i64) -> Point {
    sum("delta", offset, value, Temporality::Delta)
}

fn histogram(
    name: &str,
    offset: i64,
    counts: &[u64],
    bounds: &[f64],
    sum: Option<f64>,
    temporality: Temporality,
) -> Point {
    let value = PointValue::Histogram {
        histogram: Histogram {
            count: counts.iter().sum(),
            sum,
            min: sum.map(|_| 0.0),
            max: sum,
            buckets: Buckets::new(name, counts.to_vec(), bounds.to_vec()).unwrap(),
        },
        temporality,
    };
    point(name, offset, value)
}

fn cumulative(offset: i64, counts: &[u64], bounds: &[f64], sum: Option<f64>) -> Point {
    histogram("h", offset, counts, bounds, sum, Temporality::Cumulative)
}

fn summary(offset: i64, count: u64, sum: f64) -> Point {
    let value = PointValue::Summary(Summary {
        count,
        sum,
        quantiles: vec![(0.5, sum / 2.0), (0.95, f64::NAN)],
    });
    point("s", offset, value)
}

/// Attributes of every type, with values that tie on their Series count.
fn tagged(offset: i64) -> Vec<Point> {
    let values = [
        None,
        Some(AnyValue::Empty),
        Some(AnyValue::String("z".into())),
        Some(AnyValue::String("a".into())),
        Some(AnyValue::Bool(true)),
        Some(AnyValue::Int(-1)),
        Some(AnyValue::Double(1.5)),
        Some(AnyValue::Bytes(vec![1])),
        Some(AnyValue::Array(vec![AnyValue::Int(1)])),
    ];
    let mut points = Vec::new();
    for (index, value) in values.into_iter().enumerate() {
        let mut point = point("tagged", offset, PointValue::Gauge(Number::Int(1)));
        point.attributes = vec![KeyValue {
            key: "kind".into(),
            value,
        }];
        // More values than a tag lists.
        for id in 0..3 {
            let mut point = point.clone();
            point.attributes.push(KeyValue {
                key: "id".into(),
                value: Some(AnyValue::Int(i64::try_from(index * 3).unwrap() + id)),
            });
            points.push(point);
        }
    }
    points
}

fn united(offset: i64, unit: &str, value: i64) -> Point {
    let mut point = point("units", offset, PointValue::Gauge(Number::Int(value)));
    point.unit = unit.into();
    point
}

/// Points on both sides of midnight, stored in this order of Batches.
fn batches() -> Vec<Vec<Point>> {
    let delta_histogram =
        |offset, counts: &[u64]| histogram("hd", offset, counts, &[1.0], None, Temporality::Delta);
    vec![
        vec![
            big(-90, BIG),
            big(-60, BIG + 2),
            on(big(-90, i64::MAX - 10), "b"),
            on(big(-30, i64::MAX), "b"),
            on(big(-90, i64::MIN), "c"),
            gauge(-90, f64::NAN),
            gauge(-80, f64::INFINITY),
            gauge(-70, f64::NEG_INFINITY),
            gauge(-60, -0.0),
            gauge(-50, 0.0),
            flagged(gauge(-40, 4.0), 1),
            flagged(gauge(-30, 5.0), u32::MAX),
            delta(-90, 1),
            delta(-45, 2),
            cumulative(-90, &[1, 2, 3], &[1.0, 2.0], Some(4.0)),
            cumulative(-60, &[2, 4, 6], &[1.0, 2.0], None),
            delta_histogram(-90, &[1, 1]),
            summary(-90, 2, 3.0),
            united(-30, "s", 1),
            united(-30, "ms", 1000),
            // Equal times within a Batch.
            big(-30, BIG + 5),
            big(-30, BIG + 6),
        ],
        // Out of order within the Batch, and it spans midnight.
        vec![
            big(30, BIG + 20),
            big(-10, BIG + 8),
            big(0, BIG + 9),
            gauge(10, -0.0),
            gauge(-1, 0.0),
            gauge(0, f64::NAN),
            delta(20, 3),
            delta(-5, 4),
            cumulative(30, &[3, 6, 9, 12], &[1.0, 2.0, 4.0], Some(f64::NAN)),
            cumulative(-30, &[2, 5, 7, 9], &[1.0, 2.0, 4.0], Some(9.0)),
            cumulative(0, &[], &[], None),
            delta_histogram(0, &[0, 0]),
            delta_histogram(10, &[5, 1]),
            summary(10, 6, 9.0),
            summary(-10, 4, 5.0),
            united(10, "s", 2),
            on(big(5, i64::MIN + 3), "c"),
            on(gauge(5, 7.5), "b"),
        ],
        // Equal times across Batches, and earlier than what is stored.
        vec![
            big(-30, BIG + 7),
            big(30, BIG + 21),
            big(-75, BIG + 1),
            gauge(-60, 1.0),
            gauge(10, 2.0),
            delta(20, 30),
            cumulative(30, &[4, 7, 10], &[1.0, 2.0], None),
            summary(10, 7, 10.0),
            united(10, "s", 3),
        ],
        vec![
            big(60, BIG + 30),
            big(90, 5),
            on(big(60, 12), "b"),
            gauge(60, f64::INFINITY),
            cumulative(60, &[9, 9, 9], &[1.0, 2.0], Some(30.0)),
            delta_histogram(60, &[2, 2]),
            summary(60, 9, 20.0),
        ],
    ]
}

/// Points that arrive after a compaction, at times it already holds and between them.
fn late() -> Vec<Point> {
    vec![
        big(-60, BIG + 3),
        big(-30, BIG + 4),
        big(0, BIG + 10),
        big(45, BIG + 25),
        gauge(-60, 3.0),
        gauge(30, -0.0),
        delta(-45, 40),
        cumulative(-60, &[3, 5, 7], &[1.0, 2.0], Some(8.0)),
        summary(-90, 3, 4.0),
        united(-30, "ms", 500),
    ]
}

struct Stores {
    sqlite: SqliteLogStore,
    sqlite_dir: PathBuf,
    parquet: ParquetMetricStore,
    parquet_dir: PathBuf,
}

impl Stores {
    async fn append(&self, batch: &[Point]) {
        MetricStore::append(&self.sqlite, batch.to_vec())
            .await
            .unwrap();
        self.parquet.append(batch.to_vec()).unwrap();
    }

    fn reopen(self) -> Self {
        drop(self.parquet);
        Self {
            parquet: ParquetMetricStore::open(&self.parquet_dir).unwrap(),
            ..self
        }
    }

    /// Every difference between the engines, over several windows.
    async fn differences(&self, state: &str) -> Vec<String> {
        let mut differences = Vec::new();
        let mut same = |what: String, sqlite: String, parquet: String| {
            if sqlite != parquet {
                differences.push(format!(
                    "{state}: {what}\n  sqlite:  {sqlite}\n  parquet: {parquet}"
                ));
            }
        };
        let reference = SqliteStore::open(&self.sqlite_dir).unwrap();
        let at = |offset: i64| MIDNIGHT.checked_add_signed(offset * 1_000_000_000).unwrap();
        for (start, end) in [(-100, 100), (-30, 31), (0, 100), (-75, 0), (31, 100)] {
            let (start, end) = (at(start), at(end));
            let left = reference.scan_metrics(start..end).unwrap();
            let right = self.parquet.scan_metrics(start, end).unwrap();
            same(
                format!("scan {start}..{end}"),
                format!("{left:?}"),
                format!("{right:?}"),
            );
            for limit in [1, 100] {
                same(
                    format!("names {start}..{end} limit {limit}"),
                    format!("{:?}", self.sqlite.names(start, end, limit).await),
                    format!("{:?}", self.parquet.names(start, end, limit).await),
                );
            }
            for name in ["big", "h", "tagged", "missing"] {
                same(
                    format!("tags {name} {start}..{end}"),
                    format!("{:?}", self.sqlite.tags(name.into(), start, end).await),
                    format!("{:?}", self.parquet.tags(name.into(), start, end).await),
                );
            }
            for query in queries(start, end) {
                same(
                    format!("{query:?}"),
                    format!(
                        "{:?}",
                        MetricStore::aggregate(&self.sqlite, query.clone()).await
                    ),
                    format!(
                        "{:?}",
                        MetricStore::aggregate(&self.parquet, query.clone()).await
                    ),
                );
            }
        }
        differences
    }
}

fn queries(start: u64, end: u64) -> Vec<MetricQuery> {
    use Aggregation::{Avg, Last, Max, Min, P50, P95, Rate, Sum};
    let numbers = [Sum, Avg, Min, Max, Rate];
    let quantiles = [
        P50,
        P95,
        Aggregation::Quantile(Quantile::try_from(0.9).unwrap()),
    ];
    let metrics: [(&str, &[Aggregation]); 8] = [
        ("big", &numbers),
        ("odd", &numbers),
        ("delta", &numbers),
        ("units", &numbers),
        ("h", &quantiles),
        ("hd", &quantiles),
        ("s", &[Avg, Rate, P50, P95]),
        ("missing", &[Sum]),
    ];
    let mut queries = Vec::new();
    for (name, aggregations) in metrics {
        // `Last` adds up a group in an order that varies from run to run, which shows on
        // doubles and on integers above 2^53.
        let last = matches!(name, "big" | "delta").then_some(Last);
        for aggregation in aggregations.iter().copied().chain(last) {
            for step in [end - start, 7 * SECOND] {
                for (by, service) in [(false, None), (true, None), (false, Some("b"))] {
                    // Only one Series per group makes `Last` independent of the summing order.
                    if aggregation == Last && !by && service.is_none() {
                        continue;
                    }
                    queries.push(MetricQuery {
                        name: name.into(),
                        start_unix_nano: start,
                        end_unix_nano: end,
                        step_nanos: step,
                        attributes: service
                            .map(|s| ("service.name".into(), AnyValue::String(s.into())))
                            .into_iter()
                            .collect(),
                        by: by.then(|| "service.name".into()).into_iter().collect(),
                        aggregation,
                    });
                }
            }
        }
    }
    queries
}

#[test]
fn the_engines_answer_alike_in_every_state() {
    let dir = TempDir(
        std::env::temp_dir().join(format!("storage-bench-{}-differential", std::process::id())),
    );
    let _ = fs::remove_dir_all(&dir.0);
    let (sqlite_dir, parquet_dir) = (dir.0.join("sqlite"), dir.0.join("parquet"));
    fs::create_dir_all(&sqlite_dir).unwrap();
    fs::create_dir_all(&parquet_dir).unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    runtime.block_on(async {
        let mut stores = Stores {
            sqlite: SqliteLogStore::start(&sqlite_dir).unwrap(),
            parquet: ParquetMetricStore::open(&parquet_dir).unwrap(),
            sqlite_dir,
            parquet_dir,
        };
        let mut found = Vec::new();
        let batches = batches();

        stores.append(&tagged(-20)).await;
        stores.append(&batches[0]).await;
        stores.append(&batches[1]).await;
        // An exact retry.
        stores.append(&batches[1]).await;
        found.extend(stores.differences("buffered").await);
        stores.parquet.flush().unwrap();
        stores.append(&batches[0]).await;
        found.extend(stores.differences("flushed").await);
        stores.append(&batches[2]).await;
        found.extend(stores.differences("segments and buffer").await);
        stores.parquet.flush().unwrap();
        stores.append(&batches[3]).await;
        stores = stores.reopen();
        found.extend(stores.differences("reopened").await);
        stores.parquet.compact().unwrap();
        stores.append(&batches[2]).await;
        found.extend(stores.differences("compacted").await);
        stores.append(&late()).await;
        found.extend(stores.differences("late, buffered").await);
        stores.parquet.flush().unwrap();
        stores = stores.reopen();
        found.extend(stores.differences("late, flushed and reopened").await);
        stores.parquet.compact().unwrap();
        stores.append(&late()).await;
        found.extend(stores.differences("compacted again").await);

        // The distinct states of a difference, then the first few in full.
        let states: BTreeSet<&str> = found
            .iter()
            .filter_map(|d| Some(d.split_once(':')?.0))
            .collect();
        assert!(
            found.is_empty(),
            "{} differences in {states:?}:\n{}",
            found.len(),
            found[..found.len().min(8)].join("\n")
        );
    });
}
