//! `verify`: a `SQLite` store and a Parquet store of one dataset give the same answers. Values are
//! compared through `Debug`, which tells every `f64` apart except one NaN from another.

use std::collections::BTreeSet;
use std::fmt::Display;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::json;
use tinyobserve_telemetry::{
    self as telemetry, Aggregation, MetricNameKind, MetricQuery, MetricStore, Number, PointValue,
    Quantile, QueryError,
};
use tinyobserve_telemetry_parquet::ParquetMetricStore;
use tinyobserve_telemetry_sqlite::{SqliteLogStore, SqliteStore};

use crate::{
    Batch, Call, DATASET_START, Failure, NANOS, STEP_SECONDS, Store, check_dataset_start, discover,
    window_end,
};

const SCAN_SECONDS: u64 = 300;
/// Far past the 10 s of the server, so a slow `SQLite` query is not reported as a difference.
const DEADLINE: Duration = Duration::from_hours(1);

fn failed(what: impl Display) -> Failure {
    Failure::Io(format!("verify: {what}"))
}

/// Names `what` and shows both sides around their first difference.
fn same(what: impl Display, sqlite: &str, parquet: &str) -> Result<(), Failure> {
    if sqlite == parquet {
        return Ok(());
    }
    let at = sqlite
        .bytes()
        .zip(parquet.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    let around = |text: &str| {
        let bytes = &text.as_bytes()[at.saturating_sub(100).min(text.len())..];
        String::from_utf8_lossy(&bytes[..bytes.len().min(300)]).into_owned()
    };
    Err(failed(format!(
        "{what} differs\n  sqlite:  {}\n  parquet: {}",
        around(sqlite),
        around(parquet)
    )))
}

struct Stores {
    sqlite: SqliteLogStore,
    parquet: ParquetMetricStore,
    queries: u64,
    /// Queries that both stores refused alike.
    refused: u64,
}

impl Stores {
    async fn aggregate(&mut self, query: MetricQuery) -> Result<(), Failure> {
        let sqlite = MetricStore::aggregate(&self.sqlite, query.clone()).await;
        let parquet = MetricStore::aggregate(&self.parquet, query.clone()).await;
        for result in [&sqlite, &parquet] {
            if let Err(
                error @ (QueryError::ReadFailed(_)
                | QueryError::TimedOut
                | QueryError::StorageUnavailable),
            ) = result
            {
                return Err(failed(format!("{query:?}: {error}")));
            }
        }
        self.queries += 1;
        self.refused += u64::from(sqlite.is_err());
        same(
            format!("{query:?}"),
            &format!("{sqlite:?}"),
            &format!("{parquet:?}"),
        )
    }

    async fn names(&mut self, start: u64, end: u64) -> Result<Vec<telemetry::MetricName>, Failure> {
        let limit = telemetry::MAX_NAMES + 1;
        let sqlite = MetricStore::names(&self.sqlite, start, end, limit)
            .await
            .map_err(failed)?;
        let parquet = MetricStore::names(&self.parquet, start, end, limit)
            .await
            .map_err(failed)?;
        self.queries += 1;
        same("names", &format!("{sqlite:?}"), &format!("{parquet:?}"))?;
        Ok(sqlite)
    }
}

/// Every aggregation the kind accepts; the summaries of the dataset hold quartiles.
fn aggregations(kind: MetricNameKind) -> Result<Vec<Aggregation>, Failure> {
    use Aggregation::{Avg, Last, Max, Min, P50, P95, P99, Rate, Sum};
    let quantile = |q| Quantile::try_from(q).map(Aggregation::Quantile);
    let numbers = vec![Sum, Avg, Min, Max, Last];
    Ok(match kind {
        MetricNameKind::Gauge => numbers,
        MetricNameKind::Counter | MetricNameKind::UpDownCounter => [numbers, vec![Rate]].concat(),
        MetricNameKind::Histogram => vec![P50, P95, P99, quantile(0.9).map_err(failed)?],
        MetricNameKind::Summary => vec![Avg, Rate, P50, quantile(0.75).map_err(failed)?],
    })
}

/// Compares every Point, returning their number and the metrics that hold a double.
fn scan(
    db: &Path,
    parquet: &ParquetMetricStore,
    end: u64,
) -> Result<(u64, BTreeSet<String>), Failure> {
    let sqlite = SqliteStore::open(db).map_err(failed)?;
    let (mut points, mut doubles) = (0, BTreeSet::new());
    // One window past the end, where neither store may hold anything the other lacks.
    for from in (DATASET_START..=end).step_by(usize::try_from(SCAN_SECONDS).map_err(failed)?) {
        let (low, high) = (from * NANOS, (from + SCAN_SECONDS) * NANOS);
        let left = sqlite.scan_metrics(low..high).map_err(failed)?;
        let right = parquet.scan_metrics(low, high).map_err(failed)?;
        for (index, (a, b)) in left.iter().zip(&right).enumerate() {
            same(
                format!("Point {index} of the window from {from} s"),
                &format!("{a:?}"),
                &format!("{b:?}"),
            )?;
            if let PointValue::Gauge(Number::Double(_))
            | PointValue::Sum {
                value: Number::Double(_),
                ..
            } = a.value
            {
                doubles.insert(a.name.to_string());
            }
        }
        same(
            format!("the Point count of the window from {from} s"),
            &left.len().to_string(),
            &right.len().to_string(),
        )?;
        points += left.len() as u64;
    }
    Ok((points, doubles))
}

fn dataset_points(files: &[PathBuf]) -> Result<u64, Failure> {
    let mut points = 0;
    for file in files {
        let at = |e: &dyn Display| Failure::Io(format!("{}: {e}", file.display()));
        let bytes = std::fs::read(file).map_err(|e| at(&e))?;
        points += Batch::load(Store::Metrics, &bytes)
            .map_err(|e| at(&e))?
            .len() as u64;
    }
    Ok(points)
}

pub(crate) async fn verify(
    data: &Path,
    db: &Path,
    against: &Path,
) -> Result<serde_json::Value, Failure> {
    if !against.is_dir() {
        return Err(Failure::Usage(format!(
            "{} is not an existing directory",
            against.display()
        )));
    }
    check_dataset_start(data)?;
    let files = discover(data, Store::Metrics)?;
    let end = window_end(Store::Metrics, files.len());
    let parquet = ParquetMetricStore::open(against).map_err(failed)?;

    let (points, doubles) = scan(db, &parquet, end)?;
    let expected = dataset_points(&files)?;
    if points != expected {
        return Err(failed(format!(
            "both stores scan {points} Points, the dataset holds {expected}"
        )));
    }

    let mut stores = Stores {
        sqlite: SqliteLogStore::start_with(db, DEADLINE).map_err(failed)?,
        parquet,
        queries: 0,
        refused: 0,
    };
    let mut names = Vec::new();
    for scenario in ["p95-by-service", "rate", "names"] {
        match Call::new(scenario, &files, Store::Metrics)? {
            Call::Aggregate(query) => stores.aggregate(query).await?,
            Call::Names(start, end) => names = stores.names(start, end).await?,
            _ => unreachable!("a metrics scenario"),
        }
    }

    let half = (end - DATASET_START) / 2;
    let length = half.min(3600);
    let (mut kinds, mut metrics, mut without_last) = (BTreeSet::new(), Vec::new(), Vec::new());
    for metric in names {
        // The first metric of each kind stands for it.
        if !kinds.insert(metric.kind) {
            continue;
        }
        for aggregation in aggregations(metric.kind)? {
            // The domain adds the last values of a group in an order that varies, which only
            // integers below 2^53 survive.
            if aggregation == Aggregation::Last && doubles.contains(&metric.name) {
                without_last.push(metric.name.clone());
                continue;
            }
            for start in [DATASET_START, DATASET_START + half] {
                for by in [vec![], vec!["service.name".to_string()]] {
                    stores
                        .aggregate(MetricQuery {
                            name: metric.name.clone(),
                            start_unix_nano: start * NANOS,
                            end_unix_nano: (start + length) * NANOS,
                            step_nanos: STEP_SECONDS * NANOS,
                            attributes: vec![],
                            by,
                            aggregation,
                        })
                        .await?;
                }
            }
        }
        metrics.push(metric.name);
    }
    Ok(json!({
        "points": points,
        "queries": stores.queries,
        "queries_refused_by_both": stores.refused,
        "metrics": metrics,
        "last_not_compared": without_last,
    }))
}
