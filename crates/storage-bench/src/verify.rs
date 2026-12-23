//! `verify`: a `SQLite` store and a Parquet store of the same Points give the same answers. Values are
//! compared through `Debug`, which tells every `f64` apart except one NaN from another.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Display;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

use serde_json::json;
use tinyobserve_telemetry::{
    self as telemetry, Aggregation, MetricNameKind, MetricQuery, MetricStore, Number, PointValue,
    Quantile, QueryError,
};
use tinyobserve_telemetry_parquet::ParquetMetricStore;
use tinyobserve_telemetry_sqlite::{SqliteLogStore, SqliteStore};

use crate::replay::{self, DAY_SECONDS, Day, WINDOW_SECONDS};
use crate::{
    Batch, Call, DATASET_START, Failure, NANOS, STEP_SECONDS, Store, check_dataset_start, discover,
    window_end,
};

/// What the two stores were written from.
pub(crate) enum Input<'a> {
    Dataset(&'a Path),
    /// One day of a source store, whose names and values are private.
    Day {
        source: &'a Path,
        day: &'a Day,
        metric: Option<&'a str>,
    },
}

impl<'a> Input<'a> {
    pub(crate) fn new(data: Option<&'a Path>, replayed: &'a replay::Args) -> Self {
        match (data, &replayed.from, &replayed.day) {
            (Some(data), ..) => Self::Dataset(data),
            (None, Some(source), Some(day)) => Self::Day {
                source,
                day,
                metric: replayed.metric.as_deref(),
            },
            _ => unreachable!("verify is parsed with --data, or --from and --day"),
        }
    }
}
/// Far past the 10 s of the server, so a slow `SQLite` query is not reported as a difference.
const DEADLINE: Duration = Duration::from_hours(1);

fn failed(what: impl Display) -> Failure {
    Failure::Io(format!("verify: {what}"))
}

/// Names `what` and, unless the data is private, shows both sides around their first difference.
fn same(what: impl Display, sqlite: &str, parquet: &str, private: bool) -> Result<(), Failure> {
    if sqlite == parquet {
        return Ok(());
    }
    if private {
        return Err(failed(format!("{what} differs")));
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
    private: bool,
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
            self.private,
        )
    }

    async fn tags(&mut self, name: &str, start: u64, end: u64) -> Result<(), Failure> {
        let sqlite = MetricStore::tags(&self.sqlite, name.into(), start, end).await;
        let parquet = MetricStore::tags(&self.parquet, name.into(), start, end).await;
        for result in [&sqlite, &parquet] {
            if let Err(
                error @ (QueryError::ReadFailed(_)
                | QueryError::TimedOut
                | QueryError::StorageUnavailable),
            ) = result
            {
                return Err(failed(format!("tags of {name}: {error}")));
            }
        }
        self.queries += 1;
        self.refused += u64::from(sqlite.is_err());
        same(
            format!("tags of {name} in {start}..{end}"),
            &format!("{sqlite:?}"),
            &format!("{parquet:?}"),
            self.private,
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
        same(
            "names",
            &format!("{sqlite:?}"),
            &format!("{parquet:?}"),
            self.private,
        )?;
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

#[derive(Default)]
struct Scanned {
    points: u64,
    /// The metrics that hold a double.
    doubles: BTreeSet<String>,
}

/// Compares every Point of one window of both stores, and their number with the source's.
fn scan_window(
    sqlite: &SqliteStore,
    parquet: &ParquetMetricStore,
    source: Option<&SqliteStore>,
    from: u64,
    scanned: &mut Scanned,
) -> Result<(), Failure> {
    let (low, high) = (from * NANOS, (from + WINDOW_SECONDS) * NANOS);
    let private = source.is_some();
    let left = sqlite.scan_metrics(low..high).map_err(failed)?;
    let right = parquet.scan_metrics(low, high).map_err(failed)?;
    for (index, (a, b)) in left.iter().zip(&right).enumerate() {
        let (a_text, b_text) = (format!("{a:?}"), format!("{b:?}"));
        if a_text != b_text {
            let metric = if private {
                format!(", metric {},", a.name)
            } else {
                String::new()
            };
            let what = format!("Point {index} of the window from {from} s{metric}");
            same(what, &a_text, &b_text, private)?;
        }
        if let PointValue::Gauge(Number::Double(_))
        | PointValue::Sum {
            value: Number::Double(_),
            ..
        } = a.value
        {
            scanned.doubles.insert(a.name.to_string());
        }
    }
    same(
        format!("the Point count of the window from {from} s"),
        &left.len().to_string(),
        &right.len().to_string(),
        false,
    )?;
    if let Some(source) = source {
        let expected = source.scan_metrics(low..high).map_err(failed)?.len();
        if expected != left.len() {
            return Err(failed(format!(
                "the window from {from} s holds {expected} Points in the source, {} in both stores",
                left.len()
            )));
        }
    }
    scanned.points += left.len() as u64;
    Ok(())
}

/// Scans the windows from `start` through the one that holds `end` on several threads. Returns the
/// difference of the earliest window that has one.
fn scan(
    db: &Path,
    parquet: &ParquetMetricStore,
    source: Option<&Path>,
    start: u64,
    end: u64,
) -> Result<Scanned, Failure> {
    let windows = (end - start) / WINDOW_SECONDS + 1;
    let next = AtomicU64::new(0);
    let worker = || -> Result<Scanned, (u64, Failure)> {
        let open = |dir: &Path| SqliteStore::open(dir).map_err(|e| (0, failed(e)));
        let (sqlite, source) = (open(db)?, source.map(open).transpose()?);
        let mut scanned = Scanned::default();
        loop {
            let window = next.fetch_add(1, Ordering::Relaxed);
            if window >= windows {
                return Ok(scanned);
            }
            let from = start + window * WINDOW_SECONDS;
            scan_window(&sqlite, parquet, source.as_ref(), from, &mut scanned).map_err(|e| {
                // The windows before this one are already taken, the later ones are not needed.
                next.store(windows, Ordering::Relaxed);
                (window, e)
            })?;
        }
    };
    // Each thread holds a window of Points from three stores; more than 4 cost memory, not time.
    let threads = thread::available_parallelism()
        .map_or(1, usize::from)
        .min(4);
    let results: Vec<_> = thread::scope(|scope| {
        let running: Vec<_> = (0..threads).map(|_| scope.spawn(worker)).collect();
        running
            .into_iter()
            .map(|thread| {
                thread
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            })
            .collect()
    });
    let (mut total, mut first) = (Scanned::default(), None::<(u64, Failure)>);
    for result in results {
        match result {
            Ok(scanned) => {
                total.points += scanned.points;
                total.doubles.extend(scanned.doubles);
            }
            Err(error) => {
                if first.as_ref().is_none_or(|(window, _)| error.0 < *window) {
                    first = Some(error);
                }
            }
        }
    }
    match first {
        Some((_, error)) => Err(error),
        None => Ok(total),
    }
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
    input: Input<'_>,
    db: &Path,
    against: &Path,
) -> Result<serde_json::Value, Failure> {
    if !against.is_dir() {
        return Err(Failure::Usage(format!(
            "{} is not an existing directory",
            against.display()
        )));
    }
    let (start, end, files, source, extra) = match input {
        Input::Dataset(data) => {
            check_dataset_start(data)?;
            let files = discover(data, Store::Metrics)?;
            let end = window_end(Store::Metrics, files.len());
            (DATASET_START, end, files, None, None)
        }
        Input::Day {
            source,
            day,
            metric,
        } => {
            day.check_source(source)?;
            let end = day.start + DAY_SECONDS;
            (day.start, end, Vec::new(), Some(source), metric)
        }
    };
    let private = source.is_some();
    let parquet = ParquetMetricStore::open(against).map_err(failed)?;

    // One window past the end, where neither store may hold anything the other lacks.
    let Scanned { points, doubles } = scan(db, &parquet, source, start, end)?;
    if !private {
        let expected = dataset_points(&files)?;
        if points != expected {
            return Err(failed(format!(
                "both stores scan {points} Points, the dataset holds {expected}"
            )));
        }
    }

    let mut stores = Stores {
        sqlite: SqliteLogStore::start_with(db, DEADLINE).map_err(failed)?,
        parquet,
        queries: 0,
        refused: 0,
        private,
    };
    let mut names = Vec::new();
    if private {
        names = stores.names(start * NANOS, end * NANOS).await?;
    } else {
        for scenario in ["p95-by-service", "rate", "names"] {
            match Call::new(scenario, &files, Store::Metrics)? {
                Call::Aggregate(query) => stores.aggregate(query).await?,
                Call::Names(start, end) => names = stores.names(start, end).await?,
                _ => unreachable!("a metrics scenario"),
            }
        }
    }
    if extra.is_some_and(|extra| !names.iter().any(|metric| metric.name == extra)) {
        return Err(failed(
            "the day has no metric of the name given to --metric",
        ));
    }

    let half = (end - start) / 2;
    let length = half.min(3600);
    let (mut kinds, mut metrics, mut without_last) = (BTreeMap::new(), Vec::new(), Vec::new());
    for metric in names {
        // The first metric of each kind stands for it.
        let listed = kinds.entry(metric.kind).or_insert(0_u64);
        *listed += 1;
        if *listed > 1 && extra != Some(metric.name.as_str()) {
            continue;
        }
        for aggregation in aggregations(metric.kind)? {
            // The domain adds the last values of a group in an order that varies, which only
            // integers below 2^53 survive.
            if aggregation == Aggregation::Last && doubles.contains(&metric.name) {
                without_last.push(metric.name.clone());
                continue;
            }
            for from in [start, start + half] {
                for by in [vec![], vec!["service.name".to_string()]] {
                    stores
                        .aggregate(MetricQuery {
                            name: metric.name.clone(),
                            start_unix_nano: from * NANOS,
                            end_unix_nano: (from + length) * NANOS,
                            step_nanos: STEP_SECONDS * NANOS,
                            attributes: vec![],
                            by,
                            aggregation,
                        })
                        .await?;
                }
            }
        }
        for from in [start, start + half] {
            let (low, high) = (from * NANOS, (from + length) * NANOS);
            stores.tags(&metric.name, low, high).await?;
        }
        metrics.push(metric.name);
    }
    let mut summary = json!({
        "points": points,
        "queries": stores.queries,
        "queries_refused_by_both": stores.refused,
    });
    if private {
        let per_kind: BTreeMap<_, _> = kinds
            .into_iter()
            .map(|(kind, listed)| (format!("{kind:?}"), listed))
            .collect();
        summary["metrics_per_kind"] = json!(per_kind);
        summary["metrics_compared"] = metrics.len().into();
        summary["last_not_compared"] = without_last.len().into();
    } else {
        summary["metrics"] = metrics.into();
        summary["last_not_compared"] = without_last.into();
    }
    Ok(summary)
}
