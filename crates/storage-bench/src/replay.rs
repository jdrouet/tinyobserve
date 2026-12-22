//! `replay`: one day of a `SQLite` store appended again, into a new store of either engine.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use tinyobserve_telemetry::Point;
use tinyobserve_telemetry_sqlite::{STATEMENT_DEADLINE, SqliteStore};

use crate::{
    Backend, Batch, Call, Engine, Failure, Measured, NANOS, Store, claim, metric_query, nanos,
};

pub(crate) const DAY_SECONDS: u64 = 86_400;
pub(crate) const WINDOW_SECONDS: u64 = 300;

/// A UTC day, as `SQLite` names its file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Day {
    name: String,
    /// Unix seconds of its midnight.
    pub(crate) start: u64,
}

impl Day {
    pub(crate) fn parse(name: &str) -> Option<Self> {
        let shaped = name.len() == 10
            && name.bytes().enumerate().all(|(i, byte)| match i {
                4 | 7 => byte == b'-',
                _ => byte.is_ascii_digit(),
            });
        if !shaped {
            return None;
        }
        let part = |range: std::ops::Range<usize>| name.get(range)?.parse::<u64>().ok();
        let (year, month, day) = (part(0..4)?, part(5..7)?, part(8..10)?);
        let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
        let length = match month {
            2 => 28 + u64::from(leap),
            4 | 6 | 9 | 11 => 30,
            1..=12 => 31,
            _ => return None,
        };
        if year < 1970 || !(1..=length).contains(&day) {
            return None;
        }
        // Days of the civil calendar, with the year starting in March.
        let year = year - u64::from(month <= 2);
        let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
        let day_of_era = year % 400 * 365 + year % 400 / 4 - year % 400 / 100 + day_of_year;
        let days = year / 400 * 146_097 + day_of_era - 719_468;
        Some(Self {
            name: name.into(),
            start: days * DAY_SECONDS,
        })
    }

    /// The bench query of `scenario`: the last 6 hours of the day, `names` the whole day.
    pub(crate) fn call(&self, scenario: &str, metric: Option<&str>) -> Call {
        let (start, end) = (self.start, self.start + DAY_SECONDS);
        if scenario == "names" {
            return Call::Names(start * NANOS, end * NANOS);
        }
        let mut query = metric_query(scenario, start, end);
        if let Some(metric) = metric {
            query.name = metric.into();
        }
        Call::Aggregate(query)
    }

    /// Fails unless `source` holds a closed file of this day. `SQLite` opens it for writing, and
    /// opening one with a pending journal would rewrite it.
    pub(crate) fn check_source(&self, source: &Path) -> Result<(), Failure> {
        let file = source.join("metrics").join(format!("{}.sqlite", self.name));
        if !file.is_file() {
            return Err(Failure::Usage(format!("{} does not exist", file.display())));
        }
        let journal = file.with_extension("sqlite-wal");
        if journal.metadata().is_ok_and(|wal| wal.len() > 0) {
            return Err(Failure::Usage(format!(
                "{} is not empty: the day file is not closed",
                journal.display()
            )));
        }
        Ok(())
    }
}

/// The options that only replayed stores take.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Args {
    pub(crate) from: Option<PathBuf>,
    pub(crate) day: Option<Day>,
    pub(crate) metric: Option<String>,
    pub(crate) batch_points: Option<usize>,
}

impl Args {
    pub(crate) fn check(
        &self,
        scenario: &str,
        store: Store,
        data: bool,
        runs: Option<usize>,
    ) -> Result<(), String> {
        let replaying = scenario == "replay";
        let verifying = scenario == "verify";
        if replaying && (self.from.is_none() || self.day.is_none() || self.batch_points.is_none()) {
            return Err("replay needs --from, --day and --batch-points".into());
        }
        if replaying && runs.is_some_and(|runs| runs > 1) {
            return Err("replay takes --runs 1".into());
        }
        if self.day.is_some() {
            if data {
                return Err("--day replaces --data".into());
            }
            if store != Store::Metrics || scenario == "ingest" {
                return Err("--day reads a replayed metrics store".into());
            }
        }
        if verifying && self.day.is_some() != self.from.is_some() {
            return Err("verify takes --from and --day together".into());
        }
        if self.from.is_some() && !(replaying || verifying) {
            return Err("only replay and verify take --from".into());
        }
        if self.batch_points.is_some() && !replaying {
            return Err("only replay takes --batch-points".into());
        }
        let queried = ["p95-by-service", "rate", "verify"].contains(&scenario);
        if self.metric.is_some() && !(queried && self.day.is_some()) {
            return Err("--metric goes with --day, on p95-by-service, rate or verify".into());
        }
        Ok(())
    }
}

/// Rebuilds Batches, whose boundaries are not stored: consecutive Points of one resource and one
/// second stay together, and such groups are joined up to `limit` Points.
struct Batcher {
    limit: usize,
    batch: Vec<Point>,
    group: Vec<Point>,
}

impl Batcher {
    fn new(limit: usize) -> Self {
        Self {
            limit,
            batch: Vec::new(),
            group: Vec::new(),
        }
    }

    /// The Batch that `point` shows to be complete.
    fn push(&mut self, point: Point) -> Option<Vec<Point>> {
        let grouped = self.group.last().is_none_or(|last| {
            last.time_unix_nano / NANOS == point.time_unix_nano / NANOS
                && last.resource_attributes == point.resource_attributes
        });
        let full = if grouped { None } else { self.join() };
        self.group.push(point);
        full
    }

    /// Adds the group to the Batch, first handing out a Batch that has no room for it.
    fn join(&mut self) -> Option<Vec<Point>> {
        let fits = self.batch.is_empty() || self.batch.len() + self.group.len() <= self.limit;
        let full = (!fits).then(|| std::mem::take(&mut self.batch));
        self.batch.append(&mut self.group);
        full
    }

    fn finish(mut self) -> impl Iterator<Item = Vec<Point>> {
        let full = self.join();
        full.into_iter()
            .chain(Some(self.batch).filter(|batch| !batch.is_empty()))
    }
}

/// What the `append` calls of a replay added up to.
#[derive(Default)]
struct Appended {
    spent: Duration,
    slowest: Duration,
    points: u64,
    batches: u64,
}

impl Appended {
    async fn append(&mut self, backend: &Backend, points: Vec<Point>) -> Result<(), Failure> {
        self.points += points.len() as u64;
        self.batches += 1;
        let batch = Batch::Metrics(points);
        let started = Instant::now();
        // Metrics take no receipt time.
        batch
            .append(backend, 0)
            .await
            .map_err(|e| Failure::Io(format!("replay: append {}: {e}", self.batches)))?;
        let taken = started.elapsed();
        self.spent += taken;
        self.slowest = self.slowest.max(taken);
        Ok(())
    }
}

/// Appends the day to a new store in `db/run-1`, returning the timings and the number of Batches.
pub(crate) async fn replay(
    args: &Args,
    engine: Engine,
    db: &Path,
) -> Result<(Measured, u64), Failure> {
    let (Some(from), Some(day), Some(limit)) = (&args.from, &args.day, args.batch_points) else {
        unreachable!("replay is parsed with all three")
    };
    day.check_source(from)?;
    let failed =
        |e: tinyobserve_telemetry_sqlite::Error| Failure::Io(format!("{}: {e}", from.display()));
    let source = SqliteStore::open(from).map_err(failed)?;
    let dir = claim(db, 1)?.remove(0);
    let backend = Backend::open(engine, &dir, STATEMENT_DEADLINE)?;
    let mut batcher = Batcher::new(limit);
    let mut appended = Appended::default();
    for window in 0..DAY_SECONDS / WINDOW_SECONDS {
        let low = (day.start + window * WINDOW_SECONDS) * NANOS;
        let points = source
            .scan_metrics(low..low + WINDOW_SECONDS * NANOS)
            .map_err(failed)?;
        for point in points {
            if let Some(batch) = batcher.push(point) {
                appended.append(&backend, batch).await?;
            }
        }
    }
    for batch in batcher.finish() {
        appended.append(&backend, batch).await?;
    }
    if appended.points == 0 {
        return Err(Failure::Io(format!("{} holds no Points", from.display())));
    }
    let sample = nanos(appended.spent)?;
    eprintln!(
        "{sample} ns for {} items in {} Batches",
        appended.points, appended.batches
    );
    let measured = Measured {
        samples: vec![sample],
        items: appended.points,
        append_max: Some(nanos(appended.slowest)?),
    };
    Ok((measured, appended.batches))
}

#[cfg(test)]
mod tests;
