use std::fs;
use std::path::PathBuf;
use std::thread;

use tinyobserve_telemetry::{
    AnyValue, Buckets, Histogram, KeyValue, MetricStore, Number, Point, PointValue, Temporality,
};
use tinyobserve_telemetry_parquet::ParquetMetricStore;
use tinyobserve_telemetry_sqlite::{SqliteLogStore, SqliteStore};

use super::*;
use crate::{exit_status, run};

/// 2026-12-10T00:00:00Z.
const MIDNIGHT: u64 = 1_796_860_800;

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn point(name: &str, service: &str, millis: u64, value: i64) -> Point {
    Point {
        name: name.into(),
        unit: "1".into(),
        resource_attributes: vec![KeyValue {
            key: "service.name".into(),
            value: Some(AnyValue::String(service.into())),
        }]
        .into(),
        attributes: vec![],
        start_time_unix_nano: 0,
        time_unix_nano: MIDNIGHT * NANOS + millis * 1_000_000,
        flags: 0,
        value: PointValue::Gauge(Number::Int(value)),
    }
}

/// Two Batches that tie on the time of one Series, and Points in the first and last windows.
fn source(dir: &Path) {
    let batches = [
        vec![
            point("secret.tie", "a", 1_000, 1),
            point("secret.other", "a", 1_500, 5),
            point("secret.other", "b", 301_000, 6),
        ],
        vec![
            point("secret.tie", "a", 1_000, 2),
            point("secret.other", "b", 86_399_000, 7),
        ],
    ];
    write(dir, batches);
}

fn write(dir: &Path, batches: impl IntoIterator<Item = Vec<Point>>) {
    let store = SqliteLogStore::start(dir).unwrap();
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(async {
            for batch in batches {
                MetricStore::append(&store, batch).await.unwrap();
            }
        });
    drop(store);
    // The writer thread closes the day file after the store is dropped.
    let journal = dir.join("metrics/2026-12-10.sqlite-wal");
    while journal.metadata().is_ok_and(|wal| wal.len() > 0) {
        thread::yield_now();
    }
}

fn execute(list: &[&str]) -> Result<serde_json::Value, Failure> {
    let mut stdout = Vec::new();
    let args = list.iter().map(ToString::to_string).collect::<Vec<_>>();
    run(args.into_iter(), &mut stdout, STATEMENT_DEADLINE)?;
    Ok(serde_json::from_slice(&stdout).unwrap())
}

fn words(line: &str) -> Vec<&str> {
    line.split(' ').collect()
}

#[test]
fn a_replayed_day_is_the_same_in_both_engines() {
    let dir =
        TempDir(std::env::temp_dir().join(format!("storage-bench-{}-replay", std::process::id())));
    let _ = fs::remove_dir_all(&dir.0);
    let path = |name: &str| dir.0.join(name).to_str().unwrap().to_string();
    source(&dir.0.join("source"));
    let file = dir.0.join("source/metrics/2026-12-10.sqlite");
    let before = fs::read(&file).unwrap();
    let from = path("source");
    let day = ["--from", from.as_str(), "--day", "2026-12-10"];
    let journal = dir.0.join("source/metrics/2026-12-10.sqlite-wal");
    fs::write(&journal, b"uncommitted").unwrap();
    let mut open_day = words("--scenario replay --engine sqlite --batch-points 2 --commit c");
    let unused = path("unused");
    open_day.extend(day);
    open_day.extend(["--db", &unused]);
    let Err(Failure::Usage(message)) = execute(&open_day) else {
        panic!("a day still being written")
    };
    assert!(message.contains("day file is not closed"), "{message}");
    fs::remove_file(&journal).unwrap();

    for engine in ["sqlite", "parquet"] {
        let db = path(engine);
        let mut list = words("--scenario replay --batch-points 2 --commit c");
        list.extend(day);
        list.extend(["--engine", engine, "--db", &db]);
        let report = execute(&list).unwrap();
        assert_eq!(report["engine"], engine);
        assert_eq!(
            (report["items"].as_u64(), report["batches"].as_u64()),
            (Some(5), Some(2))
        );
        assert!(report["items_per_second"].as_f64().unwrap() > 0.0);
        assert!(report["append_max_ns"].as_u64().unwrap() <= report["max"].as_u64().unwrap());
    }
    let (sqlite, parquet) = (path("sqlite/run-1"), path("parquet/run-1"));
    let midnight = MIDNIGHT * NANOS;
    let end = midnight + DAY_SECONDS * NANOS;
    let stored = SqliteStore::open(Path::new(&from))
        .unwrap()
        .scan_metrics(midnight..end)
        .unwrap();
    let replayed = ParquetMetricStore::open(Path::new(&parquet))
        .unwrap()
        .scan_metrics(midnight, end)
        .unwrap();
    // The stored order of the tie is the one that decides `last`.
    assert_eq!(replayed, stored);

    let mut verify = words("--scenario verify --metric secret.tie");
    verify.extend(day);
    verify.extend(["--db", &sqlite, "--against", &parquet]);
    let summary = execute(&verify).unwrap();
    assert_eq!(summary["points"], 5);
    assert_eq!(summary["metrics_per_kind"]["Gauge"], 2);
    assert_eq!(summary["metrics_compared"], 2);
    assert!(!summary.to_string().contains("secret"), "{summary}");

    for (engine, db) in [("sqlite", &sqlite), ("parquet", &parquet)] {
        let mut list =
            words("--store metrics --scenario names --day 2026-12-10 --commit c --warmup 0");
        list.extend(["--engine", engine, "--db", db]);
        assert_eq!(execute(&list).unwrap()["items"], 2);
    }
    assert_eq!(
        fs::read(&file).unwrap(),
        before,
        "the source day file changed"
    );

    let mut absent = words("--scenario verify --metric secret.absent");
    absent.extend(day);
    absent.extend(["--db", &sqlite, "--against", &parquet]);
    let Err(Failure::Io(message)) = execute(&absent) else {
        panic!("a metric the day lacks")
    };
    assert_eq!(
        message,
        "verify: the day has no metric of the name given to --metric"
    );

    // A Point that only one store holds: neither its value nor its resource reaches the message.
    ParquetMetricStore::open(Path::new(&parquet))
        .unwrap()
        .append(vec![point("secret.tie", "hidden", 1_000, 424_242)])
        .unwrap();
    let Err(Failure::Io(message)) = execute(&verify) else {
        panic!("a difference")
    };
    assert!(message.starts_with("verify: "), "{message}");
    assert!(
        !message.contains("hidden") && !message.contains("424242"),
        "{message}"
    );
}

/// Histograms of so many buckets that a few hundred of them fill the write buffer several times.
/// The merge thread needs the appends to outlast its pause, which hundreds of fsyncs do.
#[test]
fn a_replay_that_merges_stores_the_same_points() {
    let dir =
        TempDir(std::env::temp_dir().join(format!("storage-bench-{}-merge", std::process::id())));
    let _ = fs::remove_dir_all(&dir.0);
    let path = |name: &str| dir.0.join(name).to_str().unwrap().to_string();
    let buckets = 20_000_u32;
    let bounds: Vec<f64> = (1..buckets).map(f64::from).collect();
    let points: Vec<Point> = (0..400_u32)
        .map(|second| {
            let mut point = point("big", "a", u64::from(second) * 1_000, 0);
            point.value = PointValue::Histogram {
                histogram: Histogram {
                    count: u64::from(buckets),
                    sum: Some(f64::from(second)),
                    min: None,
                    max: None,
                    buckets: Buckets::new("big", vec![1; buckets as usize], bounds.clone())
                        .unwrap(),
                },
                temporality: Temporality::Delta,
            };
            point
        })
        .collect();
    write(&dir.0.join("source"), points.chunks(100).map(<[_]>::to_vec));

    let from = path("source");
    let scan = |db: &str| {
        let midnight = MIDNIGHT * NANOS;
        ParquetMetricStore::open(Path::new(&format!("{db}/run-1")))
            .unwrap()
            .scan_metrics(midnight, midnight + DAY_SECONDS * NANOS)
            .unwrap()
    };
    let replayed = |name: &str, extra: &[&str]| {
        let db = path(name);
        let mut list = words("--scenario replay --batch-points 1 --commit c --engine parquet");
        list.extend(["--from", &from, "--day", "2026-12-10", "--db", &db]);
        list.extend(extra);
        (execute(&list).unwrap(), scan(&db))
    };
    let (plain, without) = replayed("plain", &[]);
    let (merging, with) = replayed("merging", &["--merge-every", "1"]);
    assert!(plain.get("merges").is_none());
    assert_eq!(merging["merge_every"], 1);
    assert!(merging["merges"].as_u64().unwrap() > 0, "{merging}");
    assert!(merging["merge_max_ns"].as_u64() <= merging["merge_total_ns"].as_u64());
    assert!(
        dir.0
            .join("merging/run-1/metrics/2026-12-10.parquet")
            .is_file()
    );
    assert_eq!(without.len(), 400);
    assert!(with == without, "the merged store holds other Points");
}

#[test]
fn batches_keep_a_resource_and_second_together() {
    let mut rebuild = Batcher::new(3);
    let points = [
        ("a", 0),
        ("a", 10),
        // Another resource, then the next second: both close a group.
        ("b", 20),
        ("b", 1_000),
        // A group above the limit stays whole.
        ("b", 2_000),
        ("b", 2_001),
        ("b", 2_002),
        ("b", 2_003),
        ("b", 3_000),
    ];
    let mut batches: Vec<Vec<Point>> = points
        .iter()
        .filter_map(|&(service, millis)| rebuild.push(point("m", service, millis, 0)))
        .collect();
    batches.extend(rebuild.finish());
    let sizes: Vec<usize> = batches.iter().map(Vec::len).collect();
    assert_eq!(sizes, [3, 1, 4, 1]);
}

#[test]
fn days_are_named_as_the_calendar_does() {
    assert_eq!(Day::parse("2026-12-10").unwrap().start, MIDNIGHT);
    assert_eq!(Day::parse("1970-01-01").unwrap().start, 0);
    assert_eq!(Day::parse("2028-03-01").unwrap().start, 1_835_481_600);
    assert!(Day::parse("2028-02-29").is_some());
    for name in [
        "2027-02-29",
        "2026-13-01",
        "2026-00-01",
        "2026-1-01",
        "today",
    ] {
        assert!(Day::parse(name).is_none(), "{name}");
    }
}

#[test]
fn day_queries_cover_the_last_six_hours_and_names_the_day() {
    let day = Day::parse("2026-12-10").unwrap();
    let (start, end) = (MIDNIGHT * NANOS, (MIDNIGHT + DAY_SECONDS) * NANOS);
    let Call::Aggregate(query) = day.call("rate", Some("m")) else {
        panic!("an aggregate")
    };
    assert_eq!(
        (
            query.name.as_str(),
            query.start_unix_nano,
            query.end_unix_nano
        ),
        ("m", end - 6 * 3600 * NANOS, end)
    );
    assert!(matches!(day.call("names", None), Call::Names(s, e) if (s, e) == (start, end)));
}

#[test]
fn replayed_options_are_refused_where_they_do_not_apply() {
    let replay = "--scenario replay --db b --commit c --from f --day 2026-12-10";
    let query = "--store metrics --scenario rate --db b --commit c";
    let verify = "--scenario verify --db b --against p";
    let cases = [
        (replay, "", "replay needs --from, --day and --batch-points"),
        (
            replay,
            " --batch-points 0",
            "--batch-points must be at least 1",
        ),
        (
            replay,
            " --batch-points 5 --runs 2",
            "replay takes --runs 1",
        ),
        (
            replay,
            " --batch-points 5 --data d",
            "--day replaces --data",
        ),
        (
            replay,
            " --batch-points 5 --store logs",
            "logs has no scenario replay",
        ),
        (query, " --data d --day 2026-12-10", "--day replaces --data"),
        (query, " --day 10-12-2026", "--day is YYYY-MM-DD"),
        (
            query,
            " --data d --from f",
            "only replay and verify take --from",
        ),
        (
            query,
            " --data d --batch-points 5",
            "only replay takes --batch-points",
        ),
        (query, " --data d --metric m", "--metric goes with --day"),
        (
            replay,
            " --batch-points 5 --merge-every 2",
            "--merge-every goes with ingest or replay, --engine parquet",
        ),
        (
            replay,
            " --batch-points 5 --engine parquet --merge-every 0",
            "--merge-every must be at least 1",
        ),
        (
            query,
            " --data d --engine parquet --merge-every 2",
            "--merge-every goes with ingest or replay, --engine parquet",
        ),
        (query, "", "--data is required"),
        (
            verify,
            " --day 2026-12-10",
            "verify takes --from and --day together",
        ),
        (
            verify,
            " --from f",
            "verify takes --from and --day together",
        ),
    ];
    for (base, extra, expected) in cases {
        let line = format!("{base}{extra}");
        let error = execute(&words(&line)).unwrap_err();
        assert!(
            matches!(&error, Failure::Usage(m) if m.starts_with(expected)),
            "{line}: {error:?}"
        );
        assert_eq!(exit_status(Err(error), &mut Vec::new()), 2);
    }
    // A day the source does not hold.
    let line = format!("{replay} --batch-points 5");
    assert!(
        matches!(execute(&words(&line)), Err(Failure::Usage(m)) if m.ends_with("does not exist"))
    );
}
