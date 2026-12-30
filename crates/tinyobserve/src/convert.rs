//! `tinyobserve convert`: puts the stored metrics days in the Parquet engine.

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tinyobserve_telemetry::{Signal, day_name};
use tinyobserve_telemetry_parquet::{Conversion, ConvertError, ParquetMetricStore};
use tinyobserve_telemetry_sqlite::{MetricDay, MetricDayFile, metric_day_file, metric_day_files};
use tokio::signal::unix::{SignalKind, signal};

use crate::config::Config;
use crate::store;

/// The days the Parquet store holds, or `None` for a run that has no summary. Every line of a
/// run is printed under this lock, so that none follows the summary of a signal.
type Finished = Mutex<Option<Vec<MetricDayFile>>>;

fn locked(finished: &Finished) -> MutexGuard<'_, Option<Vec<MetricDayFile>>> {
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
                summary(locked(&finished).as_deref());
                result?
            }
            _ = terminate.recv() => stop("SIGTERM", &finished),
            _ = interrupt.recv() => stop("SIGINT", &finished),
        }
    })
}

/// Exits at once, with the lock held so that the summary stays last.
fn stop(by: &str, finished: &Finished) -> ! {
    let days = locked(finished);
    summary(days.as_deref());
    eprintln!("error: stopped by {by}. Run the command again to convert the days left");
    std::process::exit(1)
}

fn convert(path: &Path, finished: &Finished) -> anyhow::Result<()> {
    let storage = Config::load(path)?.storage;
    store::lock(&storage.data_dir)?;
    {
        let mut printing = locked(finished);
        for (signal, engine) in [
            (Signal::Logs, &storage.logs),
            (Signal::Traces, &storage.traces),
        ] {
            let name = signal.as_str();
            if engine == "parquet" {
                println!("{name}: not converted, this version converts only metrics");
            } else {
                println!("{name}: not converted, storage.{name} is \"{engine}\"");
            }
        }
        if storage.metrics != "parquet" {
            println!(
                "metrics: not converted, storage.metrics is \"{}\"",
                storage.metrics
            );
            return Ok(());
        }
        *printing = Some(Vec::new());
    }
    // The printed commands must delete the same files from any directory.
    let root = std::path::absolute(&storage.data_dir)
        .map_err(|err| store::unusable(&storage.data_dir, &err))?;
    convert_days(&root, finished)
}

fn convert_days(root: &Path, finished: &Finished) -> anyhow::Result<()> {
    let days = metric_day_files(root).map_err(|err| store::unusable(root, &err))?;
    if days.is_empty() {
        let _printing = locked(finished);
        println!("metrics: no SQLite days to convert");
        return Ok(());
    }
    let parquet = ParquetMetricStore::open(root).map_err(|err| store::unusable(root, &err))?;
    let mut failed = 0;
    for file in days {
        let day = file.day;
        let name = day_name(day);
        let converted = MetricDay::open(root, day)
            .and_then(|sqlite| Ok((sqlite.rows()?, sqlite)))
            .map_err(ConvertError::Source)
            .and_then(|(rows, sqlite)| Ok((rows, parquet.convert_day(day, rows, sqlite)?)));
        match converted {
            Ok((rows, conversion)) => {
                // Listed again: reading a day can add a file to it.
                let listed = metric_day_file(root, day).unwrap_or(file);
                let mut finished = locked(finished);
                match conversion {
                    Conversion::Converted => println!("{name}: {rows} metric points converted"),
                    Conversion::AlreadyConverted => println!("{name}: already converted"),
                }
                if let Some(finished) = finished.as_mut() {
                    finished.push(listed);
                }
            }
            // The next day would meet the same failure.
            Err(ConvertError::Store(err)) => anyhow::bail!(
                "stopped at {name}: {err}. Run the command again to convert the days left"
            ),
            Err(err) => {
                let _printing = locked(finished);
                eprintln!("{name}: not converted: {err}");
                failed += 1;
            }
        }
    }
    anyhow::ensure!(failed == 0, "metric days not converted: {failed}");
    Ok(())
}

fn summary(days: Option<&[MetricDayFile]>) {
    let Some(days) = days else {
        return;
    };
    let bytes: u64 = days.iter().map(|day| day.bytes).sum();
    println!(
        "metric days converted: {}, their SQLite files use {} MB",
        days.len(),
        bytes.div_ceil(1_000_000)
    );
    if days.is_empty() {
        return;
    }
    println!("Once your dashboards show these days, delete their SQLite files with:");
    for day in days {
        let files: Vec<_> = day.files.iter().map(|file| quoted(file)).collect();
        println!("rm -- {}", files.join(" "));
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
