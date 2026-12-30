use std::cell::Cell;
use std::collections::BTreeMap;
use std::convert::Infallible;
use std::ffi::OsStr;
use std::fs::Permissions;
use std::io::Write;
use std::ops::Range;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileExt, PermissionsExt};
use std::pin::Pin;
use std::pin::pin;
use std::sync::Barrier;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll, Waker};

use parquet::file::reader::{FileReader, SerializedFileReader};
use tinyobserve_telemetry::{
    self as telemetry, Aggregation, AnyValue, Buckets, DEFAULT_METRIC_LIMITS, DayIdentity,
    Histogram, KeyValue, MetricStore, MetricTags, Number, PointValue, StoredDay, Summary,
    Temporality,
};

use super::*;
use crate::metrics::codec;
use crate::metrics::read;
use crate::metrics::segment::test_reader;
use std::sync::Arc;
use tinyobserve_telemetry::{MetricQuery, Point};

pub(crate) struct TempDir(pub(crate) PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(crate) fn temp_dir(name: &str) -> TempDir {
    let dir = std::env::temp_dir().join(format!("tinyobserve-pq-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    TempDir(dir)
}

fn open(dir: &TempDir) -> ParquetMetricStore {
    ParquetMetricStore::open(&dir.0).unwrap()
}

fn point(name: &str, time: u64, value: PointValue) -> Point {
    Point {
        name: name.into(),
        unit: "1".into(),
        resource_attributes: vec![].into(),
        attributes: vec![],
        start_time_unix_nano: 0,
        time_unix_nano: time,
        flags: 0,
        value,
    }
}

fn gauge(time: u64, value: i64) -> Point {
    point("g", time, PointValue::Gauge(Number::Int(value)))
}

fn files(dir: &TempDir) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir.0.join("metrics"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name != "lock")
        .collect();
    names.sort();
    names
}

/// Debug strings of the Points in every segment, in file order.
fn flushed(dir: &TempDir) -> Vec<String> {
    let mut points = Vec::new();
    for name in files(dir).iter().filter(|n| n.ends_with(".seg.parquet")) {
        let (catalogue, rows) = test_reader::read(&dir.0.join("metrics").join(name));
        for entry in &catalogue {
            let first = usize::try_from(entry.first_row).unwrap();
            let count = usize::try_from(entry.rows).unwrap();
            for row in &rows[first..first + count] {
                assert_eq!(row.series, entry.id);
                points.push(format!("{:?}", codec::decode_point(entry, row).unwrap()));
            }
        }
        assert_eq!(
            catalogue.iter().map(|s| s.rows).sum::<u64>(),
            rows.len() as u64
        );
    }
    points
}

fn buffered(store: &ParquetMetricStore) -> Vec<String> {
    let inner = store.inner.lock().unwrap();
    let days = inner.days.values();
    days.flat_map(|day| {
        day.buffer.rows.iter().map(|row| {
            let series = &day.buffer.series[&row.series];
            format!("{:?}", codec::decode_point(series, row).unwrap())
        })
    })
    .collect()
}

fn debug(points: &[Point]) -> Vec<String> {
    points.iter().map(|p| format!("{p:?}")).collect()
}

#[test]
fn exact_retry_is_stored_once() {
    let dir = temp_dir("retry");
    let batch = vec![gauge(1, 1), gauge(NANOS_PER_DAY, 2)];
    let store = open(&dir);
    store.append(batch.clone()).unwrap();
    store.append(batch.clone()).unwrap();
    assert_eq!(buffered(&store), debug(&batch));

    drop(store);
    let store = open(&dir);
    store.append(batch.clone()).unwrap();
    assert_eq!(buffered(&store), debug(&batch), "after a WAL replay");

    store.flush().unwrap();
    store.append(batch.clone()).unwrap();
    assert!(buffered(&store).is_empty(), "after flush");

    drop(store);
    let store = open(&dir);
    store.append(batch.clone()).unwrap();
    assert!(buffered(&store).is_empty(), "after reopening");
    assert_eq!(flushed(&dir), debug(&batch));
}

#[test]
fn keys_of_a_day_file_are_loaded() {
    let dir = temp_dir("day_file");
    let store = open(&dir);
    store.append(vec![gauge(1, 1)]).unwrap();
    store.compact().unwrap();
    drop(store);
    assert!(dir.0.join("metrics/1970-01-01.parquet").exists());
    assert!(!dir.0.join("metrics/1970-01-01.0.seg.parquet").exists());
    let store = open(&dir);
    store.append(vec![gauge(1, 1)]).unwrap();
    assert!(buffered(&store).is_empty());
}

#[test]
fn torn_tail_is_truncated() {
    let dir = temp_dir("torn");
    let store = open(&dir);
    store.append(vec![gauge(1, 1)]).unwrap();
    let wal = dir.0.join("metrics/1970-01-01.0.wal");
    let intact = fs::metadata(&wal).unwrap().len();
    store.append(vec![gauge(2, 2)]).unwrap();
    drop(store);
    let full = fs::metadata(&wal).unwrap().len();
    let file = OpenOptions::new().write(true).open(&wal).unwrap();
    file.set_len(full - 1).unwrap();

    let store = open(&dir);
    assert_eq!(buffered(&store), debug(&[gauge(1, 1)]));
    assert_eq!(fs::metadata(&wal).unwrap().len(), intact);

    drop(store);
    let mut file = OpenOptions::new().append(true).open(&wal).unwrap();
    file.write_all(&[0; 64]).unwrap();
    let store = open(&dir);
    assert_eq!(fs::metadata(&wal).unwrap().len(), intact);
    store.append(vec![gauge(2, 2)]).unwrap();
    drop(store);
    assert_eq!(buffered(&open(&dir)), debug(&[gauge(1, 1), gauge(2, 2)]));
}

#[test]
fn leftover_tmp_is_removed() {
    let dir = temp_dir("tmp");
    drop(open(&dir));
    fs::write(
        dir.0.join("metrics/1970-01-01.0.seg.parquet.tmp"),
        "partial",
    )
    .unwrap();
    drop(open(&dir));
    assert!(files(&dir).is_empty());
}

#[test]
fn stale_wal_next_to_its_segment_is_deleted() {
    let dir = temp_dir("stale");
    let store = open(&dir);
    store.append(vec![gauge(1, 1)]).unwrap();
    let wal = dir.0.join("metrics/1970-01-01.0.wal");
    let copy = fs::read(&wal).unwrap();
    store.flush().unwrap();
    drop(store);
    fs::write(&wal, copy).unwrap();

    let store = open(&dir);
    assert!(buffered(&store).is_empty());
    assert_eq!(flushed(&dir), debug(&[gauge(1, 1)]));
    assert_eq!(files(&dir), ["1970-01-01.0.seg.parquet"]);
    store.append(vec![gauge(2, 2)]).unwrap();
    assert_eq!(
        files(&dir),
        ["1970-01-01.0.seg.parquet", "1970-01-01.1.wal"]
    );
}

#[test]
fn failed_write_refuses_later_appends() {
    let dir = temp_dir("failed");
    let store = open(&dir);
    let wal = dir.0.join("metrics/1970-01-01.0.wal");
    fs::create_dir(&wal).unwrap();
    assert!(matches!(store.append(vec![gauge(1, 1)]), Err(Error::Io(_))));
    fs::remove_dir(&wal).unwrap();
    assert!(matches!(
        store.append(vec![gauge(1, 1)]),
        Err(Error::Refused(_))
    ));
    assert!(matches!(store.flush(), Err(Error::Refused(_))));
    assert!(buffered(&store).is_empty());
}

#[test]
fn full_buffers_flush_the_largest_day() {
    let dir = temp_dir("full");
    let store = open(&dir);
    store.append(vec![gauge(1, 1)]).unwrap();
    let small = store.inner.lock().unwrap().days["1970-01-01"].bytes;
    store.inner.lock().unwrap().flush_bytes = 2 * small + 1;
    store
        .append(vec![gauge(NANOS_PER_DAY, 2), gauge(NANOS_PER_DAY + 1, 3)])
        .unwrap();
    assert_eq!(
        files(&dir),
        ["1970-01-01.0.wal", "1970-01-02.0.seg.parquet"]
    );
}

#[test]
fn segment_is_sorted_by_name_series_and_time() {
    let dir = temp_dir("sorted");
    let store = open(&dir);
    let at = |name, time, value| point(name, time, PointValue::Gauge(Number::Int(value)));
    store
        .append(vec![at("b", 1, 0), at("a", 2, 1), at("a", 1, 2)])
        .unwrap();
    store.append(vec![at("a", 1, 3)]).unwrap();
    store.flush().unwrap();
    assert_eq!(
        flushed(&dir),
        debug(&[at("a", 1, 2), at("a", 1, 3), at("a", 2, 1), at("b", 1, 0)])
    );
}

/// Every kind, with enough rows for several data pages.
fn every_kind() -> Vec<Point> {
    let attribute = |key: &str, value| KeyValue {
        key: key.into(),
        value: Some(value),
    };
    let histogram = |counts: Vec<u64>, bounds: Vec<f64>, sum| PointValue::Histogram {
        histogram: Histogram {
            count: u64::MAX,
            sum,
            min: sum,
            max: sum,
            buckets: Buckets::new("h", counts, bounds).unwrap(),
        },
        temporality: Temporality::Delta,
    };
    let mut full = point("a", 1, PointValue::Gauge(Number::Int(i64::MIN)));
    full.resource_attributes = vec![attribute("service.name", AnyValue::String("s".into()))].into();
    full.attributes = vec![
        attribute(
            "array",
            AnyValue::Array(vec![AnyValue::Bool(true), AnyValue::Empty]),
        ),
        attribute(
            "list",
            AnyValue::KeyValueList(vec![attribute("bytes", AnyValue::Bytes(vec![0, 1]))]),
        ),
    ];
    full.start_time_unix_nano = u64::MAX;
    full.flags = u32::MAX;
    let mut points = vec![full];
    let values = [
        PointValue::Gauge(Number::Double(f64::NAN)),
        PointValue::Gauge(Number::Double(-0.0)),
        PointValue::Sum {
            value: Number::Int(7),
            monotonic: true,
            temporality: Temporality::Cumulative,
        },
        PointValue::Sum {
            value: Number::Double(1.5),
            monotonic: false,
            temporality: Temporality::Unspecified,
        },
        histogram(vec![1, u64::MAX], vec![0.5], Some(2.0)),
        histogram(vec![3, 4], vec![0.5], None),
        histogram(vec![], vec![], None),
        PointValue::Summary(Summary {
            count: 2,
            sum: 3.0,
            quantiles: vec![(0.5, 1.0), (0.99, 2.0)],
        }),
    ];
    // Distinct names in ascending order keep the flush order equal to this one.
    for (i, value) in values.into_iter().enumerate() {
        points.push(point(&format!("b{i}"), 1, value));
    }
    points.extend((0..3000).map(|time| gauge(time, 1)));
    points
}

#[test]
fn every_kind_round_trips() {
    let dir = temp_dir("kinds");
    let points = every_kind();
    open(&dir).append(points.clone()).unwrap();

    let store = open(&dir);
    assert_eq!(buffered(&store), debug(&points), "WAL replay");
    store.flush().unwrap();
    assert_eq!(flushed(&dir), debug(&points), "segment");
}

const SECOND: u64 = 1_000_000_000;

/// The store's futures finish on their first poll.
fn query(name: &str, aggregation: Aggregation, start: u64, end: u64) -> MetricQuery {
    MetricQuery {
        name: name.into(),
        start_unix_nano: start,
        end_unix_nano: end,
        step_nanos: (end - start).div_ceil(10),
        attributes: vec![],
        by: vec![],
        aggregation,
    }
}

fn aggregate(store: &ParquetMetricStore, query: &MetricQuery) -> String {
    format!("{:?}", store.aggregate(query).unwrap())
}

fn scanned(store: &ParquetMetricStore, start: u64, end: u64) -> Vec<String> {
    debug(&store.scan_metrics(start, end).unwrap())
}

fn counter(time: u64, value: i64) -> Point {
    let value = PointValue::Sum {
        value: Number::Int(value),
        monotonic: true,
        temporality: Temporality::Cumulative,
    };
    point("c", time, value)
}

fn labelled(mut point: Point, host: &str) -> Point {
    point.attributes = vec![KeyValue {
        key: "host".into(),
        value: Some(AnyValue::String(host.into())),
    }];
    point
}

/// Stores each Batch, flushing after those whose index is in `flushes`.
fn stored(dir: &TempDir, batches: &[Vec<Point>], flushes: &[usize]) -> ParquetMetricStore {
    let store = open(dir);
    for (index, batch) in batches.iter().enumerate() {
        store.append(batch.clone()).unwrap();
        if flushes.contains(&index) {
            store.flush().unwrap();
        }
    }
    store
}

/// Three days of gauges, counters and histograms, with times repeated between Batches.
fn batches() -> Vec<Vec<Point>> {
    let mut batches = vec![every_kind()];
    for batch in 0..6u32 {
        let mut points = Vec::new();
        for i in 0..40u32 {
            let time = NANOS_PER_DAY - 200 * SECOND
                + u64::from(batch / 2 * 40 + i) * 3 * SECOND
                + u64::from(batch / 4) * NANOS_PER_DAY;
            for host in ["a", "b", "c"] {
                let double = f64::from(batch * 100 + i) * 0.1;
                let gauge = point("d", time, PointValue::Gauge(Number::Double(double)));
                points.push(labelled(gauge, host));
                points.push(labelled(counter(time, i64::from(batch * 50 + i)), host));
                let histogram = PointValue::Histogram {
                    histogram: Histogram {
                        count: u64::from(batch * 100 + 2 * i),
                        sum: Some(double),
                        min: None,
                        max: None,
                        buckets: Buckets::new(
                            "h",
                            vec![u64::from(batch * 100 + i), u64::from(i)],
                            vec![1.0],
                        )
                        .unwrap(),
                    },
                    temporality: Temporality::Cumulative,
                };
                points.push(labelled(point("h", time, histogram), host));
            }
        }
        batches.push(points);
    }
    batches
}

fn answers(store: &ParquetMetricStore) -> Vec<String> {
    let end = 2 * NANOS_PER_DAY + 200 * SECOND;
    let mut answers = Vec::new();
    for (start, end) in [
        (0, end),
        (NANOS_PER_DAY - 50 * SECOND, NANOS_PER_DAY + 50 * SECOND),
        (NANOS_PER_DAY, end),
    ] {
        for (name, aggregation) in [
            ("d", Aggregation::Sum),
            ("d", Aggregation::Avg),
            ("c", Aggregation::Rate),
            ("h", Aggregation::P50),
        ] {
            let mut query = query(name, aggregation, start, end);
            answers.push(aggregate(store, &query));
            query.by = vec!["host".into()];
            answers.push(aggregate(store, &query));
        }
        answers.extend(scanned(store, start, end));
        for limit in [3, 100] {
            answers.push(format!("{:?}", store.names(start, end, limit).unwrap()));
        }
    }
    answers
}

#[test]
fn buffer_segments_and_a_mix_answer_alike() {
    let batches = batches();
    let dirs = [temp_dir("buffer"), temp_dir("segments"), temp_dir("mix")];
    let buffer = answers(&stored(&dirs[0], &batches, &[]));
    let segments = answers(&stored(&dirs[1], &batches, &[0, 1, 2, 3, 4, 5, 6]));
    let mix = answers(&stored(&dirs[2], &batches, &[1, 4]));
    let extensions = |dir| -> HashSet<String> {
        let names = files(dir).into_iter();
        names
            .filter_map(|name| Some(name.rsplit_once('.')?.1.to_string()))
            .collect()
    };
    assert_eq!(extensions(&dirs[0]), HashSet::from(["wal".to_string()]));
    assert_eq!(extensions(&dirs[1]), HashSet::from(["parquet".to_string()]));
    assert!(buffer.iter().any(|answer| answer.contains("Some(")));
    assert_eq!(segments, buffer);
    assert_eq!(mix, buffer);
}

#[test]
fn ties_keep_their_rule_across_a_flush() {
    let start = 100 * SECOND;
    let result = |name: &str, batches: &[Vec<Point>], flushes: &[usize], q: &MetricQuery| {
        aggregate(&stored(&temp_dir(name), batches, flushes), q)
    };

    // In range the first stored Point wins.
    let q = query("g", Aggregation::Sum, start, 200 * SECOND);
    let both = [vec![gauge(start, 1)], vec![gauge(start, 2)]];
    let first = result("tie_first", &both[..1], &[], &q);
    assert_ne!(first, result("tie_second", &both[1..], &[], &q));
    for (name, flushes) in [("tie_mix", &[0][..]), ("tie_two", &[0, 1])] {
        assert_eq!(result(name, &both, flushes, &q), first);
    }

    // Before the range the last stored Point is the reference.
    let q = query("c", Aggregation::Rate, start, 200 * SECOND);
    let batches = |values: &[i64]| -> Vec<Vec<Point>> {
        let before = values.iter().map(|&v| vec![counter(90 * SECOND, v)]);
        before.chain([vec![counter(start, 30)]]).collect()
    };
    let last = result("base_last", &batches(&[20]), &[], &q);
    assert_ne!(last, result("base_first", &batches(&[10]), &[], &q));
    for (name, flushes) in [("base_mix", &[0][..]), ("base_two", &[0, 1, 2])] {
        assert_eq!(result(name, &batches(&[10, 20]), flushes, &q), last);
    }
}

#[test]
fn baseline_comes_from_an_earlier_day_or_segment() {
    let q = query(
        "c",
        Aggregation::Rate,
        NANOS_PER_DAY + 100 * SECOND,
        NANOS_PER_DAY + 200 * SECOND,
    );
    let range = vec![counter(q.start_unix_nano, 30)];
    let without = aggregate(
        &stored(&temp_dir("no_base"), std::slice::from_ref(&range), &[0]),
        &q,
    );
    for (name, time) in [
        ("base_day", NANOS_PER_DAY - SECOND),
        ("base_segment", NANOS_PER_DAY + SECOND),
    ] {
        let batches = [vec![counter(time, 10)], range.clone()];
        let dir = temp_dir(name);
        let got = aggregate(&stored(&dir, &batches, &[0, 1]), &q);
        assert_eq!(files(&dir).len(), 2);
        assert_ne!(got, without, "{name}");
        let buffer_dir = temp_dir(&format!("{name}_buffer"));
        let buffered = stored(&buffer_dir, &batches, &[]);
        assert_eq!(got, aggregate(&buffered, &q), "{name}");
    }
}

#[test]
fn a_series_absent_from_the_first_day_of_a_range_has_its_baseline() {
    let day = |n: u64| n * NANOS_PER_DAY;
    let mut q = query("c", Aggregation::Rate, day(1), day(3));
    q.by = vec!["host".into()];
    let batches = [
        vec![labelled(counter(day(1) - SECOND, 10), "a")],
        vec![labelled(counter(day(1) + SECOND, 7), "b")],
        vec![
            labelled(counter(day(2) + SECOND, 30), "a"),
            labelled(counter(day(2) + SECOND, 9), "b"),
        ],
    ];
    let dirs = ["absent_none", "absent_files", "absent_buffer"].map(temp_dir);
    let without = stored(&dirs[0], &batches[1..], &[0, 1]);
    let files = stored(&dirs[1], &batches, &[0, 1, 2]);
    let buffer = stored(&dirs[2], &batches, &[]);
    let got = aggregate(&files, &q);
    assert_ne!(got, aggregate(&without, &q));
    assert_eq!(got, aggregate(&buffer, &q));
}

#[test]
fn ranges_across_pages_and_row_groups_match_a_naive_filter() {
    let mut points: Vec<Point> = Vec::new();
    for time in 0..100 {
        for host in ["a", "b", "c"] {
            points.push(labelled(gauge(time * SECOND, 1), host));
            // Flagged points carry no value, so the baseline search walks past them.
            let mut count = labelled(counter(time * SECOND, 5 * time.cast_signed()), host);
            count.flags = u32::from((20..70).contains(&time));
            points.push(count);
        }
    }
    let dirs = [temp_dir("pages"), temp_dir("pages_buffer")];
    let paged = open(&dirs[0]);
    {
        let mut inner = paged.inner.lock().unwrap();
        inner.page_rows = 4;
        inner.group_rows = 10;
    }
    paged.append(points.clone()).unwrap();
    paged.flush().unwrap();
    let buffer = stored(&dirs[1], std::slice::from_ref(&points), &[]);

    let id = |p: &Point| {
        codec::encode_point(p, &codec::encode_sorted(&p.resource_attributes))
            .0
            .series
    };
    for (start, end) in [(0, 100), (3, 4), (17, 61), (70, 71), (99, 200), (200, 300)] {
        let (start, end) = (start * SECOND, end * SECOND);
        let mut naive: Vec<&Point> = points
            .iter()
            .filter(|p| (start..end).contains(&p.time_unix_nano))
            .collect();
        naive.sort_by_key(|p| (p.time_unix_nano, id(p)));
        let naive: Vec<String> = naive.iter().map(|p| format!("{p:?}")).collect();
        assert_eq!(scanned(&paged, start, end), naive, "{start}..{end}");
        for (name, aggregation) in [("g", Aggregation::Sum), ("c", Aggregation::Rate)] {
            let mut q = query(name, aggregation, start, end);
            q.by = vec!["host".into()];
            assert_eq!(aggregate(&paged, &q), aggregate(&buffer, &q), "{q:?}");
        }
    }
}

#[test]
fn filters_group_and_cap_rows() {
    let dir = temp_dir("filters");
    let batch = vec![
        labelled(gauge(1, 1), "a"),
        labelled(gauge(1, 10), "b"),
        labelled(gauge(2, 2), "a"),
    ];
    let store = stored(&dir, &[batch], &[0]);
    let mut q = query("g", Aggregation::Sum, 0, 100);
    q.step_nanos = 100;
    q.by = vec!["host".into()];
    let groups = |q: &MetricQuery| -> Vec<(Option<AnyValue>, Option<f64>)> {
        let result = store.aggregate(q).unwrap();
        result
            .groups
            .into_iter()
            .map(|g| (g.labels[0].1.clone(), g.values[0]))
            .collect()
    };
    let host = |h: &str| Some(AnyValue::String(h.into()));
    let mut all = groups(&q);
    all.sort_by_key(|(label, _)| format!("{label:?}"));
    assert_eq!(all, [(host("a"), Some(3.0)), (host("b"), Some(10.0))]);
    q.attributes = vec![("host".into(), AnyValue::String("a".into()))];
    assert_eq!(groups(&q), [(host("a"), Some(3.0))]);

    store.inner.lock().unwrap().limits.max_rows = 2;
    assert_eq!(groups(&q).len(), 1, "two matching rows are within the cap");
    store.inner.lock().unwrap().limits.max_rows = 1;
    assert!(matches!(
        store.aggregate(&q),
        Err(QueryError::InvalidQuery(message)) if message.starts_with("query reads too many")
    ));
}

/// Small pages and row groups, so that a few hundred rows span several of each.
fn shrink(store: &ParquetMetricStore) {
    let mut inner = store.inner.lock().unwrap();
    inner.page_rows = 4;
    inner.compact_page_rows = 8;
    inner.group_rows = 100;
}

fn row_groups(dir: &TempDir, name: &str) -> usize {
    let file = File::open(dir.0.join("metrics").join(name)).unwrap();
    SerializedFileReader::new(file).unwrap().num_row_groups()
}

#[test]
fn compaction_does_not_change_any_answer() {
    let batches = batches();
    let dir = temp_dir("compact");
    let store = open(&dir);
    shrink(&store);
    for (index, batch) in batches.iter().enumerate() {
        store.append(batch.clone()).unwrap();
        match index {
            // A day file built early, then merged again with later segments.
            2 => store.compact().unwrap(),
            0 | 4 => store.flush().unwrap(),
            _ => {}
        }
    }
    let before = answers(&store);
    let buffer_dir = temp_dir("compact_buffer");
    assert_eq!(before, answers(&stored(&buffer_dir, &batches, &[])));

    store.compact().unwrap();
    assert_eq!(
        files(&dir),
        [
            "1970-01-01.parquet",
            "1970-01-02.parquet",
            "1970-01-03.parquet"
        ]
    );
    assert!(row_groups(&dir, "1970-01-01.parquet") > 1);
    assert_eq!(answers(&store), before);
    drop(store);
    assert_eq!(answers(&open(&dir)), before);
}

#[test]
fn stale_segments_are_ignored_then_deleted() {
    let dir = temp_dir("stale_segments");
    let store = stored(&dir, &[vec![gauge(1, 1)], vec![gauge(2, 2)]], &[0, 1]);
    let metrics = dir.0.join("metrics");
    let copies: Vec<(String, Vec<u8>)> = files(&dir)
        .into_iter()
        .map(|name| (name.clone(), fs::read(metrics.join(name)).unwrap()))
        .collect();
    assert_eq!(copies.len(), 2);
    let points = scanned(&store, 0, 10);
    let q = query("g", Aggregation::Sum, 0, 10);
    let sum = aggregate(&store, &q);
    store.compact().unwrap();
    for (name, bytes) in &copies {
        fs::write(metrics.join(name), bytes).unwrap();
    }

    assert_eq!(scanned(&store, 0, 10), points);
    assert_eq!(aggregate(&store, &q), sum);
    store.compact().unwrap();
    assert_eq!(scanned(&store, 0, 10), points, "not merged twice");
    drop(store);
    let store = open(&dir);
    assert_eq!(files(&dir), ["1970-01-01.parquet"]);
    assert_eq!(scanned(&store, 0, 10), points);
}

#[test]
fn retry_after_compaction_is_stored_once() {
    let dir = temp_dir("compact_retry");
    let (first, second) = (vec![gauge(1, 1)], vec![gauge(2, 2)]);
    let both = debug(&[gauge(1, 1), gauge(2, 2)]);
    let store = stored(&dir, &[first.clone(), second.clone()], &[0]);
    store.compact().unwrap();
    let retried = |store: &ParquetMetricStore| {
        store.append(first.clone()).unwrap();
        store.append(second.clone()).unwrap();
        assert!(buffered(store).is_empty());
        assert_eq!(scanned(store, 0, 10), both);
    };
    retried(&store);
    drop(store);
    retried(&open(&dir));
}

#[test]
fn late_points_of_a_compacted_day() {
    let start = 100 * SECOND;
    let sum = query("g", Aggregation::Sum, start, 200 * SECOND);
    let rate = query("c", Aggregation::Rate, start, 200 * SECOND);
    let early = vec![
        gauge(start, 1),
        counter(90 * SECOND, 10),
        counter(start, 30),
    ];
    let late = vec![gauge(start, 2), counter(90 * SECOND, 20)];
    // In range the first stored Point wins, before it the last one.
    let expected_dir = temp_dir("late_expected");
    let expected = stored(
        &expected_dir,
        &[vec![
            gauge(start, 1),
            counter(90 * SECOND, 20),
            counter(start, 30),
        ]],
        &[],
    );
    let check = |store: &ParquetMetricStore, stage: &str| {
        for q in [&sum, &rate] {
            assert_eq!(aggregate(store, q), aggregate(&expected, q), "{stage}");
        }
        assert_eq!(scanned(store, 0, 200 * SECOND).len(), 5, "{stage}");
    };

    let dir = temp_dir("late");
    let store = stored(&dir, &[early], &[]);
    store.compact().unwrap();
    assert_ne!(aggregate(&store, &rate), aggregate(&expected, &rate));
    drop(store);
    let store = open(&dir);
    store.append(late).unwrap();
    assert_eq!(files(&dir), ["1970-01-01.1.wal", "1970-01-01.parquet"]);
    check(&store, "buffered");
    drop(store);
    let store = open(&dir);
    check(&store, "replayed");
    store.flush().unwrap();
    check(&store, "flushed");
    drop(store);
    let store = open(&dir);
    check(&store, "flushed and reopened");
    store.compact().unwrap();
    assert_eq!(files(&dir), ["1970-01-01.parquet"]);
    check(&store, "compacted again");
    drop(store);
    check(&open(&dir), "compacted and reopened");
}

#[test]
fn leftover_compaction_tmp_is_removed() {
    let dir = temp_dir("compact_tmp");
    drop(stored(&dir, &[vec![gauge(1, 1)]], &[0]));
    fs::write(dir.0.join("metrics/1970-01-01.parquet.tmp"), "partial").unwrap();
    let store = open(&dir);
    assert_eq!(files(&dir), ["1970-01-01.0.seg.parquet"]);
    assert_eq!(scanned(&store, 0, 10), debug(&[gauge(1, 1)]));
}

#[test]
fn failed_merge_leaves_the_store_usable() {
    let dir = temp_dir("compact_failed");
    let store = stored(&dir, &[vec![gauge(1, 1)]], &[0]);
    let tmp = dir.0.join("metrics/1970-01-01.parquet.tmp");
    fs::create_dir(&tmp).unwrap();
    assert!(matches!(store.compact(), Err(Error::Io(_))));
    store.append(vec![gauge(2, 2)]).unwrap();
    assert_eq!(scanned(&store, 0, 10), debug(&[gauge(1, 1), gauge(2, 2)]));
    fs::remove_dir(&tmp).unwrap();
    store.compact().unwrap();
    assert_eq!(files(&dir), ["1970-01-01.parquet"]);
}

#[test]
fn bounds_are_remapped_between_inputs() {
    let histogram = |time, bound: f64| {
        let value = PointValue::Histogram {
            histogram: Histogram {
                count: 3,
                sum: None,
                min: None,
                max: None,
                buckets: Buckets::new("h", vec![1, 2], vec![bound]).unwrap(),
            },
            temporality: Temporality::Delta,
        };
        point("h", time, value)
    };
    // The second segment numbers its bounds in another order than the first.
    let batches = [
        vec![histogram(1, 1.0), histogram(2, 2.0)],
        vec![histogram(3, 2.0), histogram(4, 3.0), histogram(5, 1.0)],
    ];
    let dir = temp_dir("bounds");
    let store = stored(&dir, &batches, &[0, 1]);
    store.compact().unwrap();
    assert_eq!(scanned(&store, 0, 10), debug(&batches.concat()));
    let (_, rows) = test_reader::read(&dir.0.join("metrics/1970-01-01.parquet"));
    let distinct: HashSet<_> = rows.iter().map(|row| row.bounds.clone()).collect();
    assert_eq!(distinct.len(), 3);
}

#[test]
fn row_groups_are_cut_by_bytes() {
    let dir = temp_dir("bytes");
    let points: Vec<Point> = (0..100).map(|time| gauge(time, 1)).collect();
    let store = open(&dir);
    store.inner.lock().unwrap().group_bytes = 400;
    store.append(points.clone()).unwrap();
    store.flush().unwrap();
    assert_eq!(row_groups(&dir, "1970-01-01.0.seg.parquet"), 10);
    store.inner.lock().unwrap().group_bytes = 1000;
    store.compact().unwrap();
    assert_eq!(row_groups(&dir, "1970-01-01.parquet"), 4);
    assert_eq!(scanned(&store, 0, 100), debug(&points));
}

const DAY_FILE: &str = "1970-01-01.parquet";

/// One flushed segment per value, each holding the gauge of that time.
fn segments(store: &ParquetMetricStore, times: Range<u64>) {
    for time in times {
        store.append(vec![gauge(time, 1)]).unwrap();
        store.flush().unwrap();
    }
}

fn gauges(times: Range<u64>) -> Vec<String> {
    debug(&times.map(|time| gauge(time, 1)).collect::<Vec<_>>())
}

#[test]
fn appends_flushes_and_queries_proceed_during_a_merge() {
    let dir = temp_dir("merge_paused");
    let store = open(&dir);
    segments(&store, 1..3);
    *store.paused.lock().unwrap() = Some(|store| {
        assert!(
            store.inner.try_lock().is_ok(),
            "the merge holds the store lock"
        );
        store.append(vec![gauge(3, 1)]).unwrap();
        store.flush().unwrap();
        store.append(vec![gauge(4, 1)]).unwrap();
        assert_eq!(scanned(store, 0, 10), gauges(1..5));
    });
    assert_eq!(store.merge_segments(2).unwrap(), 1);
    assert!(
        store.paused.lock().unwrap().is_none(),
        "the merge did not pause"
    );
    // The segment flushed and the WAL written meanwhile survive.
    let mut left = [DAY_FILE, "1970-01-01.2.seg.parquet", "1970-01-01.3.wal"].map(String::from);
    left.sort();
    assert_eq!(files(&dir), left);
    assert_eq!(scanned(&store, 0, 10), gauges(1..5));
    drop(store);
    assert_eq!(scanned(&open(&dir), 0, 10), gauges(1..5));
}

#[test]
fn a_store_that_fails_during_a_merge_keeps_its_inputs() {
    let dir = temp_dir("merge_refused");
    let store = open(&dir);
    segments(&store, 1..3);
    let before = files(&dir);
    *store.paused.lock().unwrap() = Some(|store| store.inner.lock().unwrap().failed = true);
    assert!(matches!(store.merge_segments(2), Err(Error::Refused(_))));
    assert_eq!(files(&dir), before);
}

#[test]
fn retry_of_a_batch_merged_by_segment_count_is_stored_once() {
    let dir = temp_dir("merge_retry");
    let store = open(&dir);
    segments(&store, 1..3);
    store.append(vec![gauge(3, 1)]).unwrap();
    assert_eq!(store.merge_segments(2).unwrap(), 1);
    store.append(vec![gauge(1, 1)]).unwrap();
    store.append(vec![gauge(3, 1)]).unwrap();
    assert_eq!(scanned(&store, 0, 10), gauges(1..4));
    drop(store);
    let store = open(&dir);
    store.append(vec![gauge(1, 1)]).unwrap();
    store.append(vec![gauge(3, 1)]).unwrap();
    assert_eq!(scanned(&store, 0, 10), gauges(1..4));
}

#[test]
fn recovers_a_merge_cut_after_its_rename() {
    let dir = temp_dir("merge_cut");
    let store = open(&dir);
    segments(&store, 1..3);
    let metrics = dir.0.join("metrics");
    let old = ["1970-01-01.0.seg.parquet", "1970-01-01.1.seg.parquet"];
    let bytes = old.map(|name| fs::read(metrics.join(name)).unwrap());
    store.merge_segments(2).unwrap();
    segments(&store, 3..4);
    store.append(vec![gauge(4, 1)]).unwrap();
    drop(store);
    for (name, bytes) in old.iter().zip(bytes) {
        fs::write(metrics.join(name), bytes).unwrap();
    }
    fs::write(metrics.join("1970-01-01.parquet.tmp"), b"half").unwrap();

    let store = open(&dir);
    let left = [DAY_FILE, "1970-01-01.2.seg.parquet", "1970-01-01.3.wal"];
    let mut left = left.map(String::from);
    left.sort();
    assert_eq!(files(&dir), left);
    for time in 1..5 {
        store.append(vec![gauge(time, 1)]).unwrap();
    }
    assert_eq!(scanned(&store, 0, 10), gauges(1..5));
}

#[test]
fn merges_a_day_once_it_has_enough_segments() {
    let dir = temp_dir("merge_threshold");
    let store = open(&dir);
    store.append(vec![gauge(1, 1)]).unwrap();
    assert_eq!(store.merge_segments(0).unwrap(), 0, "no segment");
    store.flush().unwrap();
    segments(&store, 2..3);
    assert_eq!(store.merge_segments(3).unwrap(), 0);
    assert!(!files(&dir).contains(&DAY_FILE.to_string()));
    segments(&store, 3..4);
    assert_eq!(store.merge_segments(3).unwrap(), 1);
    assert_eq!(files(&dir), [DAY_FILE]);
    assert_eq!(store.merge_segments(0).unwrap(), 0, "a day file alone");
    segments(&store, 4..7);
    assert_eq!(store.merge_segments(3).unwrap(), 1);
    assert_eq!(files(&dir), [DAY_FILE]);
    assert_eq!(scanned(&store, 0, 10), gauges(1..7));
}

/// Gauges with values that do not compress.
fn large_points(times: Range<u64>) -> Vec<Point> {
    let value = |time: u64| i64::from_le_bytes(hash(&time.to_le_bytes()).to_le_bytes());
    times.map(|time| gauge(time, value(time))).collect()
}

/// The Points of `large_day`.
fn large_day_points() -> Vec<String> {
    [debug(&large_points(0..20_000)), gauges(20_000..20_002)].concat()
}

/// A day file of 20,000 Points and two smaller segments.
fn large_day(dir: &TempDir) -> ParquetMetricStore {
    let store = open(dir);
    store.append(large_points(0..20_000)).unwrap();
    store.compact().unwrap();
    segments(&store, 20_000..20_002);
    store
}

#[test]
fn small_segments_leave_a_larger_day_file_alone_until_the_compaction() {
    let dir = temp_dir("merge_tiers");
    let store = large_day(&dir);
    let day_file = fs::read(dir.0.join("metrics").join(DAY_FILE)).unwrap();
    assert_eq!(store.merge_segments(3).unwrap(), 0);
    assert_eq!(store.merge_segments(2).unwrap(), 1);
    let merged = ["1970-01-01.2.seg.parquet", DAY_FILE];
    assert_eq!(files(&dir), merged);
    let left = fs::read(dir.0.join("metrics").join(DAY_FILE)).unwrap();
    assert!(left == day_file, "the day file was written again");
    assert_eq!(store.merge_segments(1).unwrap(), 0, "a segment alone");
    assert_eq!(scanned(&store, 0, 30_000), large_day_points());
    drop(store);

    let store = open(&dir);
    assert_eq!(files(&dir), merged);
    store.append(vec![gauge(20_000, 1)]).unwrap();
    assert_eq!(scanned(&store, 0, 30_000), large_day_points());
    store.compact().unwrap();
    assert_eq!(files(&dir), [DAY_FILE]);
    assert_eq!(scanned(&store, 0, 30_000), large_day_points());
}

#[test]
fn a_segment_a_little_smaller_than_the_others_is_merged_with_them() {
    let dir = temp_dir("merge_smaller");
    let store = open(&dir);
    let batches = [0..5000, 5000..10_000, 10_000..14_500].map(large_points);
    for points in &batches {
        store.append(points.clone()).unwrap();
        store.flush().unwrap();
    }
    let size = |n| {
        let name = format!("metrics/1970-01-01.{n}.seg.parquet");
        fs::metadata(dir.0.join(name)).unwrap().len()
    };
    assert!(size(2) < size(1));
    assert_eq!(store.merge_segments(3).unwrap(), 1);
    assert_eq!(files(&dir), [DAY_FILE]);
    assert_eq!(scanned(&store, 0, 20_000), debug(&batches.concat()));
}

#[test]
fn a_read_after_a_failed_merge_of_segments_sees_no_point_twice() {
    let dir = temp_dir("merge_tiers_failed");
    let store = large_day(&dir);
    // The sync of the directory, after the rename.
    fail_syncs(&store, 1, 1);
    assert!(store.merge_segments(2).is_err());
    assert!(files(&dir).contains(&"1970-01-01.1.seg.parquet".to_string()));
    assert_eq!(scanned(&store, 0, 30_000), large_day_points());
    drop(store);
    assert_eq!(scanned(&open(&dir), 0, 30_000), large_day_points());
}

#[test]
fn a_merged_segment_holds_the_batch_keys_of_its_inputs_only() {
    let dir = temp_dir("merge_tiers_keys");
    let store = large_day(&dir);
    store.merge_segments(2).unwrap();
    let mut keys = HashSet::new();
    metrics::Metrics::load(&mut keys, &dir.0.join("metrics/1970-01-01.2.seg.parquet")).unwrap();
    assert_eq!(keys.len(), 2);
}

#[test]
fn recovers_a_merge_of_segments_cut_after_its_rename() {
    let dir = temp_dir("merge_tiers_cut");
    let store = large_day(&dir);
    let metrics = dir.0.join("metrics");
    let old = metrics.join("1970-01-01.1.seg.parquet");
    let bytes = fs::read(&old).unwrap();
    store.merge_segments(2).unwrap();
    store.append(vec![gauge(20_002, 1)]).unwrap();
    drop(store);
    fs::write(&old, bytes).unwrap();
    // The removal of a log may not be durable either.
    fs::write(metrics.join("1970-01-01.1.wal"), b"").unwrap();

    let store = open(&dir);
    let left = ["1970-01-01.2.seg.parquet", "1970-01-01.3.wal", DAY_FILE];
    assert_eq!(files(&dir), left);
    assert_eq!(scanned(&store, 0, 20_002), large_day_points());
    assert_eq!(scanned(&store, 20_002, 30_000), gauges(20_002..20_003));
}

#[test]
fn rows_of_a_page_longer_than_a_chunk_are_all_read() {
    use crate::metrics::read::{Order, SegmentFile, SharedSeries, file_cursors, merge};

    let dir = temp_dir("chunks");
    let store = open(&dir);
    let points: Vec<Point> = (0..3000).map(|time| gauge(time, 1)).collect();
    store.append(points.clone()).unwrap();
    store.compact().unwrap();
    let scanned = store.scan_metrics(700, 2900).unwrap();
    assert_eq!(debug(&scanned), debug(&points[700..2900]));

    let file = File::open(dir.0.join("metrics/1970-01-01.parquet")).unwrap();
    let mut shared = SharedSeries::new();
    let mut files = [SegmentFile::open(file, None, &mut shared).unwrap()];
    let id = *shared.keys().next().unwrap();
    let order = Order::Backward(2900);
    let mut times = Vec::new();
    let cursors = file_cursors(&mut files, id, codec::metric_kind(&shared[&id]).unwrap()).unwrap();
    merge(cursors, order, &|| Ok(()), |row| {
        times.push(row.time);
        Ok(true)
    })
    .unwrap();
    assert!(times.into_iter().eq((0..2900).rev()));
}

thread_local! {
    /// Syncs that pass before the failing ones, and how many then fail.
    static FAILING_SYNCS: Cell<(u32, u32)> = const { Cell::new((0, 0)) };
}

pub(crate) fn fail_syncs<K: Kind>(store: &ParquetStore<K>, after: u32, times: u32) {
    FAILING_SYNCS.set((after, times));
    store.inner.lock().unwrap().fault = || match FAILING_SYNCS.get() {
        (0, 0) => Ok(()),
        (0, times) => {
            FAILING_SYNCS.set((0, times - 1));
            Err(std::io::Error::other("injected sync failure"))
        }
        (after, times) => {
            FAILING_SYNCS.set((after - 1, times));
            Ok(())
        }
    };
}

fn wal_length(dir: &TempDir) -> u64 {
    fs::metadata(dir.0.join("metrics/1970-01-01.0.wal"))
        .unwrap()
        .len()
}

#[test]
fn a_record_whose_sync_failed_is_cut_and_its_retry_stored_once() {
    let dir = temp_dir("sync_failed");
    let store = open(&dir);
    store.append(vec![gauge(1, 1)]).unwrap();
    let durable = wal_length(&dir);
    fail_syncs(&store, 0, 1);
    assert!(matches!(store.append(vec![gauge(2, 1)]), Err(Error::Io(_))));
    assert_eq!(wal_length(&dir), durable, "the record was not cut");
    assert!(matches!(
        store.append(vec![gauge(3, 1)]),
        Err(Error::Refused(_))
    ));
    drop(store);
    let store = open(&dir);
    store.append(vec![gauge(2, 1)]).unwrap();
    store.append(vec![gauge(2, 1)]).unwrap();
    assert_eq!(scanned(&store, 0, 10), gauges(1..3));
}

#[test]
fn a_store_whose_cut_also_failed_stays_refused() {
    let dir = temp_dir("cut_failed");
    let store = open(&dir);
    store.append(vec![gauge(1, 1)]).unwrap();
    fail_syncs(&store, 0, 2);
    assert!(matches!(store.append(vec![gauge(2, 1)]), Err(Error::Io(_))));
    assert!(matches!(
        store.append(vec![gauge(2, 1)]),
        Err(Error::Refused(_))
    ));
    assert!(matches!(store.flush(), Err(Error::Refused(_))));
    drop(store);
    let store = open(&dir);
    store.append(vec![gauge(2, 1)]).unwrap();
    assert_eq!(scanned(&store, 0, 10), gauges(1..3));
}

#[test]
fn a_retried_batch_with_a_nan_payload_is_stored_once() {
    let dir = temp_dir("nan_retry");
    let nan = f64::from_bits(0x7ff8_0000_0000_0001);
    let batch = vec![point("g", 1, PointValue::Gauge(Number::Double(nan)))];
    let store = open(&dir);
    fail_syncs(&store, 0, 1);
    assert!(store.append(batch.clone()).is_err());
    drop(store);
    let store = open(&dir);
    store.append(batch.clone()).unwrap();
    drop(store);
    let store = open(&dir);
    store.append(batch.clone()).unwrap();
    assert_eq!(scanned(&store, 0, 10).len(), 1);
}

#[test]
fn a_failed_sync_in_a_flush_or_a_merge_loses_no_point() {
    // The sync of the written file, then the one of the directory.
    for (name, after) in [("flush_file", 0), ("flush_dir", 1)] {
        let dir = temp_dir(name);
        let store = open(&dir);
        store.append(vec![gauge(1, 1)]).unwrap();
        fail_syncs(&store, after, 1);
        assert!(store.flush().is_err(), "{name}");
        drop(store);
        let store = open(&dir);
        store.append(vec![gauge(1, 1)]).unwrap();
        assert_eq!(scanned(&store, 0, 10), gauges(1..2), "{name}");
    }
    for (name, after) in [("merge_file", 0), ("merge_dir", 1)] {
        let dir = temp_dir(name);
        let store = open(&dir);
        segments(&store, 1..3);
        fail_syncs(&store, after, 1);
        assert!(store.merge_segments(2).is_err(), "{name}");
        drop(store);
        let store = open(&dir);
        store.append(vec![gauge(1, 1)]).unwrap();
        assert_eq!(scanned(&store, 0, 10), gauges(1..3), "{name}");
    }
}

/// A store with a Point in a day file, one in a segment and one buffered.
fn three_sources(dir: &TempDir) -> ParquetMetricStore {
    let store = open(dir);
    segments(&store, 1..2);
    store.compact().unwrap();
    segments(&store, 2..3);
    store.append(vec![gauge(3, 1)]).unwrap();
    store
}

#[test]
fn a_read_past_its_deadline_times_out() {
    let dir = temp_dir("deadline");
    let store = three_sources(&dir);
    store.inner.lock().unwrap().deadline = Duration::ZERO;
    let query = query("g", Aggregation::Sum, 0, 10);
    let aggregate = store.aggregate(&query);
    assert!(matches!(aggregate, Err(QueryError::TimedOut)));
    let names = store.names(0, 10, 10);
    assert!(matches!(names, Err(QueryError::TimedOut)));
    let tags = store.tags("g", 0, 10);
    assert!(matches!(tags, Err(QueryError::TimedOut)));
}

#[test]
fn a_cancelled_read_stops_at_its_next_check() {
    let dir = temp_dir("cancelled");
    let store = three_sources(&dir);
    let query = query("g", Aggregation::Sum, 0, 10);
    // Cancelled from the first check, and once some files were read.
    for passing in [0, 2] {
        let checks = Cell::new(0);
        let cancelled = || {
            checks.set(checks.get() + 1);
            checks.get() > passing
        };
        let aggregate = read::aggregate(&store, &query, &cancelled).unwrap();
        assert!(aggregate.groups.is_empty());
        assert_eq!(checks.replace(0), passing + 1);
        assert!(
            read::names(&store, 0..10, 10, &cancelled)
                .unwrap()
                .is_empty()
        );
        assert_eq!(checks.replace(0), passing + 1);
        let tags = read::tags(&store, "g", 0..10, &cancelled).unwrap();
        assert_eq!(tags, MetricTags::default());
        assert_eq!(checks.replace(0), passing + 1);
    }
}

pub(crate) fn wait<T>(future: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(future)
}

fn poll<T>(future: Pin<&mut impl Future<Output = T>>) -> Poll<T> {
    future.poll(&mut Context::from_waker(Waker::noop()))
}

/// A handle whose clock stays before 01:00, so it never compacts on its own.
fn handle(dir: &TempDir) -> (Arc<ParquetMetricStore>, ParquetMetricHandle) {
    let store = Arc::new(open(dir));
    let handle = ParquetMetricHandle::spawn(Arc::clone(&store), dir.0.clone(), || 0).unwrap();
    (store, handle)
}

#[test]
fn the_handle_stores_lists_and_drops_a_day() {
    let dir = temp_dir("handle");
    let (_, handle) = handle(&dir);
    wait(async {
        handle.append(vec![gauge(1, 1)]).await.unwrap();
        assert_eq!(handle.names(0, 10, 10).await.unwrap().len(), 1);
        assert_eq!(handle.tags("g".into(), 0, 10).await.unwrap().series, 1);
        let sum = query("g", Aggregation::Sum, 0, 10);
        assert_eq!(handle.aggregate(sum).await.unwrap().groups.len(), 1);
        let day = StoredDay {
            day: 0,
            has_main: true,
        };
        assert_eq!(handle.stored_days().await.unwrap(), [day]);
        handle.drop_day(0).await.unwrap();
        assert_eq!(handle.stored_days().await.unwrap(), []);
    });
}

#[test]
fn the_handle_merges_after_flushes() {
    let dir = temp_dir("handle_merge");
    let (store, handle) = handle(&dir);
    store.inner.lock().unwrap().flush_bytes = 1;
    wait(async {
        for time in 1..5 {
            handle.append(vec![gauge(time, 1)]).await.unwrap();
        }
    });
    while files(&dir) != [DAY_FILE] {
        std::thread::yield_now();
    }
    assert_eq!(scanned(&store, 0, 10), gauges(1..5));
}

#[test]
fn a_full_write_queue_refuses() {
    let dir = temp_dir("full_writes");
    let (store, handle) = handle(&dir);
    let held = store.inner.lock().unwrap();
    let mut first = pin!(handle.append(vec![gauge(1, 1)]));
    assert!(poll(first.as_mut()).is_pending());
    // Until the writer holds the first one.
    while handle.jobs.capacity() < store::QUEUE_DEPTH {
        std::thread::yield_now();
    }
    let mut queued: Vec<_> = (2..6)
        .map(|time| Box::pin(handle.append(vec![gauge(time, 1)])))
        .collect();
    for append in &mut queued {
        assert!(poll(append.as_mut()).is_pending());
    }
    let refused = wait(handle.append(vec![gauge(6, 1)]));
    assert!(matches!(refused, Err(telemetry::Error::StorageUnavailable)));
    drop(held);
    wait(async {
        first.await.unwrap();
        for append in queued {
            append.await.unwrap();
        }
    });
    assert_eq!(scanned(&store, 0, 10), gauges(1..6));
}

#[test]
fn a_full_read_queue_refuses() {
    let dir = temp_dir("full_reads");
    let (store, handle) = handle(&dir);
    let held = store.inner.lock().unwrap();
    let mut first = pin!(handle.names(0, 10, 10));
    assert!(poll(first.as_mut()).is_pending());
    while handle.reads.capacity() < store::READ_QUEUE_DEPTH {
        std::thread::yield_now();
    }
    let mut queued: Vec<_> = (0..store::READ_QUEUE_DEPTH)
        .map(|_| Box::pin(handle.names(0, 10, 10)))
        .collect();
    for read in &mut queued {
        assert!(poll(read.as_mut()).is_pending());
    }
    let refused = wait(handle.names(0, 10, 10));
    assert!(matches!(refused, Err(QueryError::StorageUnavailable)));
    drop(held);
    wait(async {
        first.await.unwrap();
        for read in queued {
            read.await.unwrap();
        }
    });
}

#[test]
fn a_failed_or_panicking_write_stops_the_writer() {
    let faults: [(&str, Fault); 2] = [
        ("writer_failed", || Err(std::io::Error::other("injected"))),
        ("writer_panic", || panic!("injected")),
    ];
    for (name, fault) in faults {
        let dir = temp_dir(name);
        let (store, handle) = handle(&dir);
        store.inner.lock().unwrap().fault = fault;
        wait(async {
            let failed = handle.append(vec![gauge(1, 1)]).await;
            assert!(
                matches!(failed, Err(telemetry::Error::WriteFailed(_))),
                "{name}"
            );
            handle.writer_stopped().await;
            let after = handle.append(vec![gauge(2, 1)]).await;
            assert!(
                matches!(after, Err(telemetry::Error::StorageUnavailable)),
                "{name}"
            );
        });
    }
}

#[test]
fn a_panicking_read_fails_and_the_reader_goes_on() {
    let dir = temp_dir("reader_panic");
    let (_, handle) = handle(&dir);
    wait(async {
        let failed = handle.read(|_, _| -> Result<(), Error> { panic!("injected") });
        assert!(matches!(failed.await, Err(QueryError::ReadFailed(_))));
        handle.read(|_, _| Ok(())).await.unwrap();
    });
}

#[test]
fn a_panicking_merger_is_reported() {
    let dir = temp_dir("merger_panic");
    let (store, handle) = handle(&dir);
    store.inner.lock().unwrap().fault = || panic!("injected");
    wait(async {
        let dropped = handle.drop_day(0).await;
        assert!(matches!(dropped, Err(telemetry::Error::WriteFailed(_))));
        handle.merger_stopped().await;
    });
}

#[test]
fn a_listing_waits_for_a_place_in_the_read_queue() {
    let dir = temp_dir("list_waits");
    let (store, handle) = handle(&dir);
    let held = store.inner.lock().unwrap();
    let mut first = pin!(handle.names(0, 10, 10));
    assert!(poll(first.as_mut()).is_pending());
    while handle.reads.capacity() < store::READ_QUEUE_DEPTH {
        std::thread::yield_now();
    }
    let mut queued: Vec<_> = (0..store::READ_QUEUE_DEPTH)
        .map(|_| Box::pin(handle.names(0, 10, 10)))
        .collect();
    for read in &mut queued {
        assert!(poll(read.as_mut()).is_pending());
    }
    let mut listed = pin!(handle.stored_days());
    assert!(
        poll(listed.as_mut()).is_pending(),
        "the listing was refused"
    );
    drop(held);
    wait(async { assert_eq!(listed.await.unwrap(), []) });
}

#[test]
fn a_drop_waits_for_the_merge_that_runs() {
    static PAUSE: Barrier = Barrier::new(2);
    let dir = temp_dir("drop_merge");
    let store = open(&dir);
    segments(&store, 1..3);
    *store.paused.lock().unwrap() = Some(|_| {
        PAUSE.wait();
        PAUSE.wait();
    });
    std::thread::scope(|scope| {
        let merging = scope.spawn(|| store.merge_segments(2));
        PAUSE.wait();
        let (done, dropped) = std::sync::mpsc::channel();
        let store = &store;
        scope.spawn(move || done.send(store.drop_day(0)));
        // A drop that did not wait would be done well within this.
        let early = dropped.recv_timeout(Duration::from_millis(200));
        PAUSE.wait();
        assert!(early.is_err(), "the day was dropped during its merge");
        dropped.recv().unwrap().unwrap();
        merging.join().unwrap().unwrap();
    });
    assert!(files(&dir).is_empty());
}

#[test]
fn a_late_point_of_a_dropped_day_starts_it_again() {
    let dir = temp_dir("drop_late");
    let store = open(&dir);
    segments(&store, 1..3);
    store.compact().unwrap();
    store.drop_day(0).unwrap();
    assert!(files(&dir).is_empty());
    // Its keys went with the day.
    store.append(vec![gauge(1, 1)]).unwrap();
    assert_eq!(scanned(&store, 0, 10), gauges(1..2));
    drop(store);
    assert_eq!(scanned(&open(&dir), 0, 10), gauges(1..2));
}

#[test]
fn a_drop_cut_between_removals_neither_duplicates_nor_corrupts() {
    let mut cuts = 0;
    loop {
        let dir = temp_dir(&format!("drop_cut_{cuts}"));
        let store = open(&dir);
        segments(&store, 1..3);
        store.compact().unwrap();
        segments(&store, 3..5);
        store.append(vec![gauge(5, 1)]).unwrap();
        fail_syncs(&store, cuts, 1);
        if store.drop_day(0).is_ok() {
            break;
        }
        assert!(matches!(
            store.append(vec![gauge(9, 1)]),
            Err(Error::Refused(_))
        ));
        drop(store);
        let store = open(&dir);
        let left = scanned(&store, 0, 10);
        let all = gauges(1..6);
        assert!(left.iter().all(|point| all.contains(point)), "cut {cuts}");
        let unique: HashSet<&String> = left.iter().collect();
        assert_eq!(unique.len(), left.len(), "cut {cuts} duplicated a Point");
        store.drop_day(0).unwrap();
        assert!(files(&dir).is_empty(), "cut {cuts}");
        cuts += 1;
    }
    // Three files, the sync, the day file and the last sync.
    assert_eq!(cuts, 6);
}

#[test]
fn days_are_listed_and_dropped_without_an_open_store() {
    let dir = temp_dir("plain");
    assert_eq!(stored_days(&dir.0, Signal::Metrics).unwrap(), []);
    drop_day(&dir.0, Signal::Metrics, 0).unwrap();
    let store = open(&dir);
    store
        .append(vec![gauge(1, 1), gauge(NANOS_PER_DAY, 1)])
        .unwrap();
    drop(store);
    fs::write(dir.0.join("metrics/1970-01-03.parquet.tmp"), b"half").unwrap();
    // Files of the SQLite adapter, in the same directory.
    let others = ["1970-01-01.sqlite", "1970-01-04.sqlite-wal", "notes.wal"];
    for name in others {
        fs::write(dir.0.join("metrics").join(name), b"x").unwrap();
    }
    assert_eq!(listed(&dir), [(0, true), (1, true), (2, false)]);
    let own = |name: &String| !others.contains(&name.as_str());
    let own: u64 = files(&dir)
        .into_iter()
        .filter(own)
        .map(|name| {
            fs::metadata(dir.0.join("metrics").join(name))
                .unwrap()
                .len()
        })
        .sum();
    assert_eq!(stored_bytes(&dir.0, Signal::Metrics).unwrap(), own);
    for day in 0..4 {
        drop_day(&dir.0, Signal::Metrics, day).unwrap();
        if day == 0 {
            assert_eq!(listed(&dir), [(1, true), (2, false)]);
        }
    }
    assert_eq!(listed(&dir), []);
    let left = files(&dir);
    assert!(
        others
            .iter()
            .all(|name| left.contains(&(*name).to_string())),
        "{left:?}"
    );
}

fn listed(dir: &TempDir) -> Vec<(u64, bool)> {
    let days = stored_days(&dir.0, Signal::Metrics).unwrap().into_iter();
    days.map(|stored| (stored.day, stored.has_main)).collect()
}

thread_local! {
    static NOW: Cell<u64> = const { Cell::new(0) };
}

#[test]
fn days_before_today_are_compacted_once_a_day_from_one_o_clock() {
    const HOUR: u64 = 3_600 * 1_000_000_000;
    let dir = temp_dir("daily");
    let store = Arc::new(open(&dir));
    let day = |n: u64| n * NANOS_PER_DAY;
    store.append(vec![gauge(1, 1), gauge(day(1), 1)]).unwrap();
    let mut merger = store::Merger::new(Arc::clone(&store), || NOW.get());
    let mut at = |now: u64| {
        NOW.set(now);
        merger.tick();
        files(&dir)
    };
    let before = files(&dir);
    assert_eq!(at(day(1) + HOUR - 1), before);
    let first = ["1970-01-01.parquet", "1970-01-02.0.wal"];
    assert_eq!(at(day(1) + HOUR), first);
    // Once a day: a late Point stays until the next one.
    store.append(vec![gauge(2, 1)]).unwrap();
    assert_eq!(at(day(1) + 2 * HOUR).len(), 3);
    // A failed merge is tried again, but not at once.
    let obstacle = dir.0.join("metrics/1970-01-02.parquet.tmp");
    fs::create_dir(&obstacle).unwrap();
    let failed = at(day(2) + HOUR);
    assert!(!failed.contains(&"1970-01-02.parquet".to_string()));
    fs::remove_dir(&obstacle).unwrap();
    assert!(!at(day(2) + HOUR + 1).contains(&"1970-01-02.parquet".to_string()));
    let both = ["1970-01-01.parquet", "1970-01-02.parquet"];
    assert_eq!(at(day(2) + 2 * HOUR), both);
}

#[test]
fn a_second_open_is_refused_and_leaves_the_first_alone() {
    let dir = temp_dir("locked");
    let store = open(&dir);
    store.append(vec![gauge(1, 1)]).unwrap();
    let wal = wal_length(&dir);
    for _ in 0..2 {
        let second = ParquetMetricStore::open(&dir.0);
        assert!(matches!(second, Err(Error::Locked(..))));
        assert!(matches!(
            drop_day(&dir.0, Signal::Metrics, 0),
            Err(Error::Locked(..))
        ));
    }
    assert_eq!(wal_length(&dir), wal);
    store.append(vec![gauge(2, 1)]).unwrap();
    assert_eq!(scanned(&store, 0, 10), gauges(1..3));
    drop(store);
    assert_eq!(scanned(&open(&dir), 0, 10), gauges(1..3));
    drop_day(&dir.0, Signal::Metrics, 0).unwrap();
    assert!(files(&dir).is_empty());
}

#[test]
fn a_failed_deletion_stops_the_merger() {
    let dir = temp_dir("merger_drop");
    let (store, handle) = handle(&dir);
    store.inner.lock().unwrap().fault = || Err(std::io::Error::other("injected"));
    wait(async {
        let dropped = handle.drop_day(0).await;
        assert!(matches!(dropped, Err(telemetry::Error::WriteFailed(_))));
        handle.merger_stopped().await;
    });
}

/// A handle on day 1, after 01:00.
fn late_handle(dir: &TempDir) -> (Arc<ParquetMetricStore>, ParquetMetricHandle) {
    let store = Arc::new(open(dir));
    let clock = || NANOS_PER_DAY + 2 * 3_600 * 1_000_000_000;
    let handle = ParquetMetricHandle::spawn(Arc::clone(&store), dir.0.clone(), clock).unwrap();
    (store, handle)
}

#[test]
fn a_failed_compaction_flush_stops_the_merger() {
    let dir = temp_dir("merger_flush");
    let (store, handle) = late_handle(&dir);
    store.append(vec![gauge(1, 1)]).unwrap();
    fs::create_dir(dir.0.join("metrics/1970-01-01.0.seg.parquet.tmp")).unwrap();
    handle.commands.send(store::Command::Flushed).unwrap();
    wait(handle.merger_stopped());
    assert!(store.failed());
}

#[test]
fn a_merge_that_fails_before_its_commit_keeps_the_merger() {
    let dir = temp_dir("merger_merge");
    let (store, handle) = self::handle(&dir);
    segments(&store, 1..5);
    fs::create_dir(dir.0.join("metrics/1970-01-01.parquet.tmp")).unwrap();
    handle.commands.send(store::Command::Flushed).unwrap();
    // Answered after the merge, so the merger outlived it.
    wait(handle.drop_day(7)).unwrap();
    assert!(!store.failed());
    assert!(!files(&dir).contains(&"1970-01-01.parquet".to_string()));
}

#[test]
fn a_deletion_queued_at_start_runs_before_the_compaction() {
    let dir = temp_dir("merger_order");
    let store = Arc::new(open(&dir));
    store
        .append(vec![gauge(1, 1), gauge(NANOS_PER_DAY, 1)])
        .unwrap();
    let mut merger = store::Merger::new(Arc::clone(&store), || 2 * NANOS_PER_DAY - 1);
    let (commands, received) = std::sync::mpsc::channel();
    let (reply, _dropped) = tokio::sync::oneshot::channel();
    commands.send(store::Command::Drop(1, reply)).unwrap();
    drop(commands);
    merger.run(&received);
    // A compaction would have turned the log of day 0 into a day file.
    assert_eq!(files(&dir), ["1970-01-01.0.wal"]);
}

#[test]
fn a_damaged_record_loses_it_and_the_records_after_it() {
    let dir = temp_dir("damaged");
    let store = open(&dir);
    store.append(vec![gauge(1, 1)]).unwrap();
    let first = wal_length(&dir);
    store.append(vec![gauge(2, 1)]).unwrap();
    store.append(vec![gauge(3, 1)]).unwrap();
    drop(store);
    let path = dir.0.join("metrics/1970-01-01.0.wal");
    let mut bytes = fs::read(&path).unwrap();
    bytes[usize::try_from(first).unwrap() + 14] ^= 0xff;
    fs::write(&path, bytes).unwrap();
    assert_eq!(scanned(&open(&dir), 0, 10), gauges(1..2));
    assert_eq!(wal_length(&dir), first);
}

#[test]
fn a_corrupt_day_does_not_keep_the_next_one_from_its_merge() {
    let dir = temp_dir("corrupt_merge");
    let store = open(&dir);
    segments(&store, 1..3);
    segments(&store, NANOS_PER_DAY + 1..NANOS_PER_DAY + 3);
    fs::write(dir.0.join("metrics/1970-01-01.0.seg.parquet"), b"x").unwrap();
    assert!(store.merge_segments(2).is_err());
    assert!(files(&dir).contains(&"1970-01-02.parquet".to_string()));
    assert!(!store.failed());
}

#[test]
fn foreign_files_survive_an_open() {
    let dir = temp_dir("foreign");
    let metrics = dir.0.join("metrics");
    fs::create_dir_all(&metrics).unwrap();
    let foreign = [
        "1970-01-01.sqlite-wal",
        "1970-13-01.0.wal",
        "notes.parquet",
        "notes.parquet.tmp",
        "notes.tmp",
        "x.1.wal",
    ];
    for name in foreign {
        fs::write(metrics.join(name), b"not ours").unwrap();
    }
    let unreadable = OsStr::from_bytes(b"\xff.wal");
    fs::write(metrics.join(unreadable), b"not ours").unwrap();
    let store = open(&dir);
    store.compact().unwrap();
    assert!(metrics.join(unreadable).exists());
    fs::remove_file(metrics.join(unreadable)).unwrap();
    assert_eq!(files(&dir), foreign);
    for name in foreign {
        assert_eq!(fs::read(metrics.join(name)).unwrap(), b"not ours", "{name}");
    }
}

#[test]
fn a_batch_whose_second_day_failed_is_stored_once_per_day_by_its_retry() {
    let dir = temp_dir("two_days");
    let batch = vec![gauge(1, 1), gauge(NANOS_PER_DAY + 1, 1)];
    let store = open(&dir);
    let obstacle = dir.0.join("metrics/1970-01-02.0.wal");
    fs::create_dir(&obstacle).unwrap();
    assert!(store.append(batch.clone()).is_err());
    drop(store);
    fs::remove_dir(&obstacle).unwrap();
    let store = open(&dir);
    store.append(batch.clone()).unwrap();
    assert_eq!(scanned(&store, 0, 2 * NANOS_PER_DAY), debug(&batch));
}

#[test]
fn two_live_wals_of_a_day_are_refused() {
    let dir = temp_dir("two_wals");
    open(&dir).append(vec![gauge(1, 1)]).unwrap();
    let metrics = dir.0.join("metrics");
    fs::copy(
        metrics.join("1970-01-01.0.wal"),
        metrics.join("1970-01-01.1.wal"),
    )
    .unwrap();

    assert!(matches!(
        ParquetMetricStore::open(&dir.0),
        Err(Error::Corrupt(_, "two live WALs for one day"))
    ));
}

#[test]
fn a_missing_directory_holds_nothing_and_an_unreadable_one_is_an_error() {
    let dir = temp_dir("listing");
    assert_eq!(stored_days(&dir.0, Signal::Metrics).unwrap(), []);
    assert_eq!(stored_bytes(&dir.0, Signal::Metrics).unwrap(), 0);
    let metrics = dir.0.join("metrics");

    fs::create_dir_all(&dir.0).unwrap();
    fs::write(&metrics, b"a file").unwrap();
    assert!(matches!(
        stored_days(&dir.0, Signal::Metrics),
        Err(Error::Io(_))
    ));
    assert!(matches!(
        stored_bytes(&dir.0, Signal::Metrics),
        Err(Error::Io(_))
    ));

    // Listable, but its entries cannot be measured.
    fs::remove_file(&metrics).unwrap();
    fs::create_dir(&metrics).unwrap();
    fs::write(metrics.join("1970-01-01.parquet"), b"day").unwrap();
    fs::set_permissions(&metrics, Permissions::from_mode(0o600)).unwrap();
    let measured = stored_bytes(&dir.0, Signal::Metrics);
    fs::set_permissions(&metrics, Permissions::from_mode(0o700)).unwrap();
    assert!(matches!(measured, Err(Error::Io(_))), "{measured:?}");
}

#[test]
fn a_started_handle_takes_the_system_clock() {
    let dir = temp_dir("started");
    let handle = ParquetMetricHandle::start(&dir.0).unwrap();
    wait(async {
        handle.append(vec![gauge(1, 1)]).await.unwrap();
        assert_eq!(handle.names(0, 10, 10).await.unwrap().len(), 1);
    });
}

#[test]
fn a_read_whose_caller_is_gone_is_not_run() {
    let dir = temp_dir("abandoned");
    let (store, handle) = handle(&dir);
    let held = store.inner.lock().unwrap();
    // Occupies the reader until the lock is released.
    let mut first = pin!(handle.names(0, 10, 10));
    assert!(poll(first.as_mut()).is_pending());
    let ran = Arc::new(AtomicBool::new(false));
    {
        let ran = Arc::clone(&ran);
        let mut abandoned = pin!(handle.read(move |_, _| {
            ran.store(true, Ordering::SeqCst);
            Ok(())
        }));
        assert!(poll(abandoned.as_mut()).is_pending());
    }
    drop(held);
    wait(async {
        first.await.unwrap();
        handle.names(0, 10, 10).await.unwrap();
    });
    assert!(!ran.load(Ordering::SeqCst));
}

/// Writes `bytes` over the start of the Series catalogue of the only segment.
fn damage_catalogue(dir: &TempDir, bytes: &[u8]) {
    let path = dir.0.join("metrics/1970-01-01.0.seg.parquet");
    let reader = SerializedFileReader::new(File::open(&path).unwrap()).unwrap();
    let footer = reader.metadata().file_metadata().key_value_metadata();
    let location = footer
        .unwrap()
        .iter()
        .find(|entry| entry.key.ends_with("series"))
        .unwrap();
    let offset = location.value.as_ref().unwrap().split_once(':').unwrap().0;
    let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
    file.write_all_at(bytes, offset.parse().unwrap()).unwrap();
}

#[test]
fn a_damaged_series_catalogue_fails_the_read() {
    // A wrong entry tag, then an entry longer than the catalogue.
    for (name, bytes) in [("tag", &[0xff][..]), ("length", &[0x0a, 0xff, 0x7f])] {
        let dir = temp_dir(name);
        let (store, handle) = handle(&dir);
        store.append(vec![gauge(1, 1)]).unwrap();
        store.flush().unwrap();
        damage_catalogue(&dir, bytes);

        let failed = wait(handle.names(0, 10, 10));
        assert!(
            matches!(failed, Err(QueryError::ReadFailed(_))),
            "{name}: {failed:?}"
        );
    }
}

#[test]
fn a_store_whose_lock_is_poisoned_answers_unavailable() {
    let dir = temp_dir("poisoned");
    let (store, handle) = handle(&dir);
    let poisoner = Arc::clone(&store);
    let panicked = std::thread::spawn(move || {
        let _held = poisoner.inner.lock().unwrap();
        panic!("poison the lock");
    });
    assert!(panicked.join().is_err());

    let failed = wait(handle.names(0, 10, 10));
    assert!(
        matches!(failed, Err(QueryError::StorageUnavailable)),
        "{failed:?}"
    );
}

#[test]
fn an_empty_range_or_limit_names_nothing() {
    let dir = temp_dir("empty_range");
    let store = open(&dir);
    store.append(vec![gauge(1, 1)]).unwrap();

    assert_eq!(store.names(0, 10, 0).unwrap(), []);
    assert_eq!(store.names(10, 10, 10).unwrap(), []);
    assert_eq!(store.tags("g", 10, 10).unwrap(), MetricTags::default());
    assert_eq!(store.scan_metrics(10, 10).unwrap(), []);
}

#[test]
fn tags_past_the_size_limit_are_refused() {
    let dir = temp_dir("tag_bytes");
    let store = open(&dir);
    let big = "x".repeat(DEFAULT_METRIC_LIMITS.bytes);
    store.append(vec![labelled(gauge(1, 1), &big)]).unwrap();

    let refused = store.tags("g", 0, 10);
    assert!(
        matches!(refused, Err(QueryError::InvalidQuery(message)) if message.contains("shorter range")),
    );
}

#[test]
fn a_file_that_cannot_be_opened_fails_every_read() {
    let dir = temp_dir("unopenable");
    let store = open(&dir);
    store.append(vec![gauge(1, 1)]).unwrap();
    store.flush().unwrap();
    let path = dir.0.join("metrics/1970-01-01.0.seg.parquet");
    fs::set_permissions(path, Permissions::from_mode(0o000)).unwrap();

    assert!(matches!(
        store.aggregate(&query("g", Aggregation::Sum, 0, 10)),
        Err(QueryError::ReadFailed(_))
    ));
    assert!(matches!(
        store.names(0, 10, 10),
        Err(QueryError::ReadFailed(_))
    ));
    assert!(matches!(
        store.tags("g", 0, 10),
        Err(QueryError::ReadFailed(_))
    ));
    assert!(matches!(store.scan_metrics(0, 10), Err(Error::Io(_))));
}

/// `batches` split by UTC day, keeping their order.
fn by_day(batches: &[Vec<Point>]) -> BTreeMap<u64, Vec<Vec<Point>>> {
    let mut days: BTreeMap<u64, Vec<Vec<Point>>> = BTreeMap::new();
    for batch in batches {
        let mut parts: BTreeMap<u64, Vec<Point>> = BTreeMap::new();
        for point in batch {
            let day = point.time_unix_nano / NANOS_PER_DAY;
            parts.entry(day).or_default().push(point.clone());
        }
        for (day, part) in parts {
            days.entry(day).or_default().push(part);
        }
    }
    days
}

type Converted = Result<Conversion, ConvertError<Infallible>>;

/// A day of `rows` rows. Its Batch keys take every bit of the record.
pub(crate) fn day_of(rows: u64) -> DayIdentity {
    DayIdentity {
        rows,
        oldest_unix_nano: 1,
        newest_unix_nano: 2,
        batch_keys: u64::MAX,
    }
}

fn convert(store: &ParquetMetricStore, day: u64, batches: &[Vec<Point>]) -> Converted {
    let rows = batches.iter().map(Vec::len).sum::<usize>() as u64;
    store.convert_day(day, day_of(rows), batches.iter().cloned().map(Ok))
}

/// Converts from a source that must not be read.
fn convert_unread(store: &ParquetMetricStore, day: u64, source: DayIdentity) -> Converted {
    let unread = std::iter::from_fn(|| -> Option<Result<Vec<Point>, Infallible>> {
        panic!("the day was read")
    });
    store.convert_day(day, source, unread)
}

/// The name and bytes of every file of the store.
fn contents(dir: &TempDir) -> Vec<(String, Vec<u8>)> {
    let read = |name: String| {
        let bytes = fs::read(dir.0.join("metrics").join(&name)).unwrap();
        (name, bytes)
    };
    files(dir).into_iter().map(read).collect()
}

/// What a scan answers once `converted` and then `live` are stored.
fn in_order(converted: &[Point], live: &[Point]) -> Vec<String> {
    let mut points = [converted, live].concat();
    points.sort_by_key(|point| point.time_unix_nano);
    debug(&points)
}

#[test]
fn a_converted_day_answers_like_the_same_points_appended() {
    let batches = batches();
    let appended_dir = temp_dir("convert_appended");
    let appended = stored(&appended_dir, &batches, &[]);
    let dir = temp_dir("convert_answers");
    let store = open(&dir);
    shrink(&store);
    store.inner.lock().unwrap().flush_bytes = 4000;
    *store.paused.lock().unwrap() = Some(|store| {
        let dir = store.inner.lock().unwrap().dir.clone();
        let temporary = fs::read_dir(dir).unwrap().filter(|entry| {
            let name = entry.as_ref().unwrap().file_name();
            name.to_str().unwrap().ends_with(".seg.parquet.tmp")
        });
        assert!(temporary.count() >= 5, "too few temporary segments");
    });
    for (day, batches) in by_day(&batches) {
        assert_eq!(
            convert(&store, day, &batches).unwrap(),
            Conversion::Converted
        );
    }
    let sorted = |store| {
        let mut points = scanned(store, 0, 3 * NANOS_PER_DAY);
        points.sort();
        points
    };
    assert_eq!(sorted(&store), sorted(&appended));
    assert_eq!(answers(&store), answers(&appended));
    assert_eq!(
        files(&dir),
        [
            "1970-01-01.parquet",
            "1970-01-02.parquet",
            "1970-01-03.parquet"
        ]
    );
    drop(store);
    assert_eq!(answers(&open(&dir)), answers(&appended));
}

#[test]
fn a_day_in_both_stores_keeps_each_point_once_and_the_converted_ones_first() {
    let converted = [gauge(1, 10), gauge(2, 20), gauge(3, 30)];
    let live = [gauge(1, 1), gauge(2, 1), gauge(3, 1)];
    let expected_dir = temp_dir("convert_mixed_expected");
    let expected = stored(&expected_dir, &[converted.to_vec(), live.to_vec()], &[]);
    let sum = query("g", Aggregation::Sum, 0, 10);
    let dir = temp_dir("convert_mixed");
    let store = three_sources(&dir);
    convert(&store, 0, &[converted.to_vec()]).unwrap();
    assert_eq!(files(&dir), [DAY_FILE]);
    assert_eq!(scanned(&store, 0, 10), in_order(&converted, &live));
    assert_eq!(aggregate(&store, &sum), aggregate(&expected, &sum));
    drop(store);
    assert_eq!(scanned(&open(&dir), 0, 10), in_order(&converted, &live));
}

#[test]
fn a_day_with_a_merged_segment_and_leftovers_is_converted_once() {
    let converted = [gauge(1, -1), gauge(20_001, -1)];
    let mut live = large_points(0..20_000);
    live.extend([gauge(20_000, 1), gauge(20_001, 1)]);
    for reopen in [false, true] {
        let dir = temp_dir(&format!("convert_leftovers_{reopen}"));
        let mut store = large_day(&dir);
        let metrics = dir.0.join("metrics");
        let old = metrics.join("1970-01-01.1.seg.parquet");
        let bytes = fs::read(&old).unwrap();
        assert_eq!(store.merge_segments(2).unwrap(), 1);
        // A removal that may not be durable.
        fs::write(&old, bytes).unwrap();
        if reopen {
            drop(store);
            fs::write(metrics.join("1970-01-01.1.wal"), b"").unwrap();
            store = open(&dir);
        }
        convert(&store, 0, &[converted.to_vec()]).unwrap();
        assert_eq!(
            scanned(&store, 0, 30_000),
            in_order(&converted, &live),
            "reopen: {reopen}"
        );
        drop(store);
        let store = open(&dir);
        assert_eq!(files(&dir), [DAY_FILE]);
        assert_eq!(scanned(&store, 0, 30_000), in_order(&converted, &live));
    }
}

#[test]
fn equal_batches_of_a_converted_day_are_both_kept() {
    let dir = temp_dir("convert_equal");
    let store = open(&dir);
    let batch = vec![gauge(1, 1)];
    convert(&store, 0, &[batch.clone(), batch]).unwrap();
    assert_eq!(scanned(&store, 0, 10).len(), 2);
    drop(store);
    assert_eq!(scanned(&open(&dir), 0, 10).len(), 2);
}

#[test]
fn a_converted_day_is_not_converted_again() {
    let dir = temp_dir("convert_again");
    let points = large_points(0..20_000);
    let again = |store: &ParquetMetricStore, stage: &str| {
        let result = convert_unread(store, 0, day_of(20_000)).unwrap();
        assert_eq!(result, Conversion::AlreadyConverted, "{stage}");
    };
    let store = open(&dir);
    assert_eq!(
        convert(&store, 0, &[points]).unwrap(),
        Conversion::Converted
    );
    again(&store, "at once");
    drop(store);
    let store = open(&dir);
    again(&store, "reopened");

    segments(&store, 20_000..20_002);
    let day_file = fs::read(dir.0.join("metrics").join(DAY_FILE)).unwrap();
    assert_eq!(store.merge_segments(2).unwrap(), 1);
    let left = fs::read(dir.0.join("metrics").join(DAY_FILE)).unwrap();
    assert!(left == day_file, "the day file was written again");
    again(&store, "partly merged");
    drop(store);
    let store = open(&dir);
    again(&store, "partly merged and reopened");
    store.compact().unwrap();
    assert_eq!(files(&dir), [DAY_FILE]);
    again(&store, "compacted");
    drop(store);
    let store = open(&dir);
    again(&store, "compacted and reopened");
    assert_eq!(scanned(&store, 0, 30_000), large_day_points());
}

#[test]
fn a_day_that_changed_after_its_conversion_is_left_alone() {
    let dir = temp_dir("convert_changed");
    let store = open(&dir);
    convert(&store, 0, &[vec![gauge(1, 1), gauge(2, 1), gauge(3, 1)]]).unwrap();
    store.append(vec![gauge(4, 1)]).unwrap();
    let before = contents(&dir);
    for rows in [4, 2] {
        let result = convert_unread(&store, 0, day_of(rows));
        assert!(
            matches!(
                result,
                Err(ConvertError::Changed { found, recorded: 3 }) if found == rows
            ),
            "{result:?}"
        );
        assert!(contents(&dir) == before, "a file changed");
    }
    let same_rows = [
        DayIdentity {
            oldest_unix_nano: 0,
            ..day_of(3)
        },
        DayIdentity {
            newest_unix_nano: 3,
            ..day_of(3)
        },
        DayIdentity {
            batch_keys: 0,
            ..day_of(3)
        },
    ];
    for source in same_rows {
        let result = convert_unread(&store, 0, source);
        assert!(
            matches!(result, Err(ConvertError::Replaced)),
            "{source:?}: {result:?}"
        );
        assert!(contents(&dir) == before, "a file changed");
    }
}

#[derive(Debug, thiserror::Error)]
#[error("unreadable")]
struct Unreadable;

#[test]
fn a_day_with_a_missing_point_is_not_marked_as_converted() {
    let dir = temp_dir("convert_missing");
    let store = three_sources(&dir);
    store.inner.lock().unwrap().flush_bytes = 1;
    let before = contents(&dir);
    let batches = [vec![gauge(1, 10)], vec![gauge(2, 20)]];
    let result = store.convert_day(
        0,
        day_of(3),
        batches.iter().cloned().map(Ok::<_, Infallible>),
    );
    assert!(
        matches!(
            result,
            Err(ConvertError::Mismatch {
                rows: 3,
                written: 2
            })
        ),
        "{result:?}"
    );
    assert!(contents(&dir) == before, "a file changed or stayed");

    let source = [Ok(batches[0].clone()), Err(Unreadable)];
    let result = store.convert_day(0, day_of(2), source);
    assert!(
        matches!(result, Err(ConvertError::Source(Unreadable))),
        "{result:?}"
    );
    assert!(contents(&dir) == before, "a file changed or stayed");

    assert_eq!(convert(&store, 0, &batches).unwrap(), Conversion::Converted);
}

#[test]
fn a_merge_that_loses_a_row_is_not_committed() {
    let other = temp_dir("convert_smaller");
    let smaller = stored(&other, &[vec![gauge(9, 9)]], &[]);
    smaller.compact().unwrap();
    let dir = temp_dir("convert_lost_row");
    let store = open(&dir);
    segments(&store, 1..3);
    store.compact().unwrap();
    fs::copy(
        other.0.join("metrics").join(DAY_FILE),
        dir.0.join("smaller"),
    )
    .unwrap();
    let before = contents(&dir);
    *store.paused.lock().unwrap() = Some(|store| {
        let dir = store.inner.lock().unwrap().dir.clone();
        let tmp = dir.join("1970-01-01.parquet.tmp");
        fs::copy(dir.join("../smaller"), tmp).unwrap();
    });
    let result = convert(&store, 0, &[vec![gauge(3, 1), gauge(4, 1)]]);
    assert_eq!(
        result.unwrap_err().to_string(),
        "expected 4 rows and 1 were written"
    );
    assert!(contents(&dir) == before, "a file changed or stayed");
}

#[test]
fn a_conversion_that_fails_at_any_step_can_be_run_again() {
    let batches = [vec![gauge(1, 10)], vec![gauge(2, 20)], vec![gauge(3, 30)]];
    let converted = batches.concat();
    // Three temporary segments, the merged file and its directory. A day with a live WAL also
    // syncs the segment of its flush and the directory.
    for (mixed, steps) in [(false, 5), (true, 7)] {
        let live = if mixed {
            vec![gauge(1, 1), gauge(2, 1), gauge(3, 1)]
        } else {
            Vec::new()
        };
        for after in 0.. {
            let dir = temp_dir(&format!("convert_fault_{mixed}_{after}"));
            let store = if mixed {
                three_sources(&dir)
            } else {
                open(&dir)
            };
            store.inner.lock().unwrap().flush_bytes = 1;
            fail_syncs(&store, after, 1);
            let result = convert(&store, 0, &batches);
            if result.is_ok() {
                assert_eq!(after, steps, "mixed: {mixed}");
                break;
            }
            assert!(
                matches!(result, Err(ConvertError::Store(Error::Io(_)))),
                "{result:?}"
            );
            let names = files(&dir);
            assert!(
                !names.iter().any(|name| name.contains(".tmp")),
                "step {after} left {names:?}"
            );
            drop(store);
            let store = open(&dir);
            // Only the last step, the directory sync, comes after the rename.
            let committed = after == steps - 1;
            let record = store
                .inner
                .lock()
                .unwrap()
                .days
                .get("1970-01-01")
                .and_then(|d| d.converted);
            assert_eq!(record, committed.then(|| day_of(3)), "step {after}");
            let stored = if committed {
                in_order(&converted, &live)
            } else {
                debug(&live)
            };
            assert_eq!(scanned(&store, 0, 10), stored, "step {after}");
            for point in &live {
                store.append(vec![point.clone()]).unwrap();
            }
            assert_eq!(scanned(&store, 0, 10), stored, "retried at step {after}");
            let again = if committed {
                Conversion::AlreadyConverted
            } else {
                Conversion::Converted
            };
            assert_eq!(convert(&store, 0, &batches).unwrap(), again);
            assert_eq!(
                scanned(&store, 0, 10),
                in_order(&converted, &live),
                "mixed: {mixed}, step {after}"
            );
        }
    }
}

#[test]
fn an_append_after_a_conversion_survives_a_restart() {
    for torn in [false, true] {
        let dir = temp_dir(&format!("convert_append_{torn}"));
        if torn {
            open(&dir).append(vec![gauge(9, 9)]).unwrap();
            let wal = dir.0.join("metrics/1970-01-01.0.wal");
            let file = OpenOptions::new().write(true).open(wal).unwrap();
            file.set_len(5).unwrap();
        }
        let store = open(&dir);
        convert(&store, 0, &[vec![gauge(1, 1)]]).unwrap();
        store.append(vec![gauge(2, 1)]).unwrap();
        drop(store);
        let store = open(&dir);
        assert_eq!(scanned(&store, 0, 10), gauges(1..3), "torn: {torn}");
    }
}

#[test]
fn an_empty_day_is_converted() {
    let dir = temp_dir("convert_empty");
    let store = open(&dir);
    assert_eq!(convert(&store, 0, &[]).unwrap(), Conversion::Converted);
    assert_eq!(files(&dir), [DAY_FILE]);
    assert!(store.names(0, NANOS_PER_DAY, 10).unwrap().is_empty());
    drop(store);
    let store = open(&dir);
    assert_eq!(
        convert_unread(&store, 0, day_of(0)).unwrap(),
        Conversion::AlreadyConverted
    );
}

#[test]
fn a_damaged_conversion_record_is_corrupt() {
    let dir = temp_dir("convert_damaged");
    let batch = vec![gauge(1, 1), gauge(2, 1), gauge(3, 1)];
    convert(&open(&dir), 0, &[batch]).unwrap();
    let path = dir.0.join("metrics").join(DAY_FILE);
    let bytes = fs::read(&path).unwrap();
    let key = b"tinyobserve.converted";
    let at = bytes.windows(key.len()).rposition(|window| window == key);
    // The field header and the length of the value come between the key and the value.
    let value = at.unwrap() + key.len() + 2;
    assert_eq!(bytes[value..value + 2], *b"3:");
    // The header of the value's field. Under another field number, the entry has no value.
    assert_eq!(bytes[value - 2], 0x18);
    // Not a number, three numbers instead of four, then no value.
    for (at, byte) in [(value, b'x'), (value + 1, b'0'), (value - 2, 0x28)] {
        let mut damaged = bytes.clone();
        damaged[at] = byte;
        fs::write(&path, damaged).unwrap();
        assert!(matches!(
            ParquetMetricStore::open(&dir.0),
            Err(Error::Corrupt(_, "footer metadata"))
        ));
    }
}

#[test]
fn a_dropped_day_can_be_converted_again() {
    let dir = temp_dir("convert_dropped");
    let store = open(&dir);
    let batches = [vec![gauge(1, 1)]];
    convert(&store, 0, &batches).unwrap();
    store.drop_day(0).unwrap();
    assert_eq!(convert(&store, 0, &batches).unwrap(), Conversion::Converted);
    assert_eq!(scanned(&store, 0, 10), gauges(1..2));
}

#[test]
fn a_batch_equal_to_a_converted_one_is_a_retry() {
    let dir = temp_dir("convert_retry");
    let batch = vec![gauge(1, 1), gauge(2, 1)];
    let store = open(&dir);
    convert(&store, 0, std::slice::from_ref(&batch)).unwrap();
    store.append(batch.clone()).unwrap();
    assert_eq!(scanned(&store, 0, 10), gauges(1..3));
    drop(store);
    let store = open(&dir);
    store.append(batch).unwrap();
    assert_eq!(scanned(&store, 0, 10), gauges(1..3), "reopened");
}

#[test]
fn an_append_after_a_failed_merge_of_a_conversion_survives_a_restart() {
    let other = temp_dir("convert_failed_smaller");
    let smaller = stored(&other, &[vec![gauge(9, 9)]], &[]);
    smaller.compact().unwrap();
    let dir = temp_dir("convert_failed_append");
    open(&dir).append(vec![gauge(9, 9)]).unwrap();
    let wal = dir.0.join("metrics/1970-01-01.0.wal");
    let file = OpenOptions::new().write(true).open(wal).unwrap();
    file.set_len(5).unwrap();
    let store = open(&dir);
    fs::copy(
        other.0.join("metrics").join(DAY_FILE),
        dir.0.join("smaller"),
    )
    .unwrap();
    *store.paused.lock().unwrap() = Some(|store| {
        let dir = store.inner.lock().unwrap().dir.clone();
        let tmp = dir.join("1970-01-01.parquet.tmp");
        fs::copy(dir.join("../smaller"), tmp).unwrap();
    });
    let batches = [vec![gauge(1, 1), gauge(3, 1)]];
    let result = convert(&store, 0, &batches);
    assert!(
        matches!(result, Err(ConvertError::Mismatch { .. })),
        "{result:?}"
    );
    store.append(vec![gauge(2, 1)]).unwrap();
    drop(store);
    let store = open(&dir);
    assert_eq!(scanned(&store, 0, 10), gauges(2..3));
    assert_eq!(convert(&store, 0, &batches).unwrap(), Conversion::Converted);
    assert_eq!(scanned(&store, 0, 10), gauges(1..4));
}
