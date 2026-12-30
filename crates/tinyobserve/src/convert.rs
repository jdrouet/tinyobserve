//! `tinyobserve convert`: puts the stored `SQLite` days in the Parquet engine.

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tinyobserve_telemetry::{DayIdentity, Signal, day_name};
use tinyobserve_telemetry_parquet::{
    Conversion, ConvertError, ParquetLogStore, ParquetMetricStore, ParquetTraceStore,
};
use tinyobserve_telemetry_sqlite::{
    DayFile, Error as SqliteError, LogDay, MetricDay, SqliteDay, TraceDay, day_file, day_files,
};
use tokio::signal::unix::{SignalKind, signal};

use crate::config::Config;
use crate::store;

/// How the output names a signal.
struct Names {
    signal: Signal,
    /// Ahead of what a line says of a day.
    prefix: &'static str,
    row: &'static str,
    shown: &'static str,
}

const METRICS: Names = Names {
    signal: Signal::Metrics,
    prefix: "",
    row: "metric point",
    shown: "your dashboards show",
};
const LOGS: Names = Names {
    signal: Signal::Logs,
    prefix: "logs ",
    row: "log record",
    shown: "your log searches show",
};
const TRACES: Names = Names {
    signal: Signal::Traces,
    prefix: "traces ",
    row: "span",
    shown: "your trace searches show",
};

/// The days the Parquet store holds, by signal in the order of the run. Every line of a run is
/// printed under this lock, so that none follows the summary of a signal.
type Finished = Mutex<Vec<(&'static Names, Vec<DayFile>)>>;

fn locked(finished: &Finished) -> MutexGuard<'_, Vec<(&'static Names, Vec<DayFile>)>> {
    finished.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn run(path: &Path) -> anyhow::Result<()> {
    let finished = Arc::new(Finished::default());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .build()?;
    runtime.block_on(async {
        let mut terminate = signal(SignalKind::terminate())?;
        let mut interrupt = signal(SignalKind::interrupt())?;
        let (path, days) = (path.to_owned(), Arc::clone(&finished));
        // The config is read there too, so that a signal can stop a read that blocks.
        let work = tokio::task::spawn_blocking(move || convert(&path, &days));
        tokio::select! {
            result = work => {
                summary(&locked(&finished));
                result?
            }
            _ = terminate.recv() => stop("SIGTERM", &finished),
            _ = interrupt.recv() => stop("SIGINT", &finished),
        }
    })
}

/// Exits at once, with the lock held so that the summary stays last.
fn stop(by: &str, finished: &Finished) -> ! {
    let finished = locked(finished);
    summary(&finished);
    eprintln!("error: stopped by {by}. Run the command again to convert the days left");
    std::process::exit(1)
}

fn convert(path: &Path, finished: &Finished) -> anyhow::Result<()> {
    let storage = Config::load(path)?.storage;
    store::lock(&storage.data_dir)?;
    {
        let _printing = locked(finished);
        for (signal, engine) in [
            (Signal::Logs, &storage.logs),
            (Signal::Traces, &storage.traces),
            (Signal::Metrics, &storage.metrics),
        ] {
            if engine != "parquet" {
                let name = signal.as_str();
                println!("{name}: not converted, storage.{name} is \"{engine}\"");
            }
        }
    }
    // The printed commands must delete the same files from any directory.
    let root = std::path::absolute(&storage.data_dir)
        .map_err(|err| store::unusable(&storage.data_dir, &err))?;
    let mut failed = Vec::new();
    // Metrics first: dashboards and Monitors need them most.
    if storage.metrics == "parquet" {
        failed.extend(convert_days(
            &METRICS,
            &root,
            finished,
            ParquetMetricStore::open,
            |parquet, day| {
                let (source, sqlite) = identified(MetricDay::open(&root, day))?;
                Ok((source.rows, parquet.convert_day(day, source, sqlite)?))
            },
        )?);
    }
    if storage.logs == "parquet" {
        failed.extend(convert_days(
            &LOGS,
            &root,
            finished,
            ParquetLogStore::open,
            |parquet, day| {
                let (source, sqlite) = identified(LogDay::open(&root, day))?;
                Ok((source.rows, parquet.convert_day(day, source, sqlite)?))
            },
        )?);
    }
    if storage.traces == "parquet" {
        failed.extend(convert_days(
            &TRACES,
            &root,
            finished,
            ParquetTraceStore::open,
            |parquet, day| {
                let (source, sqlite) = identified(TraceDay::open(&root, day))?;
                Ok((source.rows, parquet.convert_day(day, source, sqlite)?))
            },
        )?);
    }
    anyhow::ensure!(failed.is_empty(), "{}", failed.join(", "));
    Ok(())
}

/// A day with what identifies it.
fn identified<T>(
    day: Result<SqliteDay<T>, SqliteError>,
) -> Result<(DayIdentity, SqliteDay<T>), ConvertError<SqliteError>> {
    day.and_then(|sqlite| Ok((sqlite.identity()?, sqlite)))
        .map_err(ConvertError::Source)
}

/// Says what was not converted, if anything.
fn convert_days<S, E: std::fmt::Display>(
    names: &'static Names,
    root: &Path,
    finished: &Finished,
    open: impl FnOnce(&Path) -> Result<S, E>,
    convert: impl Fn(&S, u64) -> Result<(u64, Conversion), ConvertError<SqliteError>>,
) -> anyhow::Result<Option<String>> {
    locked(finished).push((names, Vec::new()));
    let days = day_files(root, names.signal).map_err(|err| store::unusable(root, &err))?;
    if days.is_empty() {
        let _printing = locked(finished);
        println!("{}: no SQLite days to convert", names.signal.as_str());
        return Ok(None);
    }
    let parquet = open(root).map_err(|err| store::unusable(root, &err))?;
    let prefix = names.prefix;
    let mut failed = 0;
    for file in days {
        let day = file.day;
        let name = day_name(day);
        match convert(&parquet, day) {
            Ok((rows, conversion)) => {
                // Listed again: reading a day can add a file to it.
                let listed = day_file(root, names.signal, day).unwrap_or(file);
                let mut finished = locked(finished);
                match conversion {
                    Conversion::Converted => {
                        let s = if rows == 1 { "" } else { "s" };
                        println!("{name}: {rows} {}{s} converted", names.row);
                    }
                    Conversion::AlreadyConverted => println!("{name}: {prefix}already converted"),
                }
                if let Some((_, days)) = finished.last_mut() {
                    days.push(listed);
                }
            }
            // The next day would meet the same failure.
            Err(ConvertError::Store(err)) => anyhow::bail!(
                "stopped at {prefix}{name}: {err}. Run the command again to convert the days left"
            ),
            Err(err) => {
                let _printing = locked(finished);
                eprintln!("{name}: {prefix}not converted: {err}");
                failed += 1;
            }
        }
    }
    let noun = store::noun(names.signal);
    Ok((failed > 0).then(|| format!("{noun} days not converted: {failed}")))
}

fn summary(finished: &[(&Names, Vec<DayFile>)]) {
    for (names, days) in finished {
        let bytes: u64 = days.iter().map(|day| day.bytes).sum();
        println!(
            "{} days converted: {}, their SQLite files use {} MB",
            store::noun(names.signal),
            days.len(),
            bytes.div_ceil(1_000_000)
        );
        if days.is_empty() {
            continue;
        }
        println!(
            "Once {} these days, delete their SQLite files with:",
            names.shown
        );
        for day in days {
            let files: Vec<_> = day.files.iter().map(|file| quoted(file)).collect();
            println!("rm -- {}", files.join(" "));
        }
    }
}

/// `path` as one word of a shell command.
fn quoted(path: &Path) -> String {
    let path = path.display().to_string();
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || b"/-_.".contains(&byte);
    if path.bytes().all(plain) {
        path
    } else {
        format!("'{}'", path.replace('\'', r"'\''"))
    }
}
