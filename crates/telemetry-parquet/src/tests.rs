use std::io::Write;

use tinyobserve_telemetry::{
    AnyValue, Buckets, Histogram, KeyValue, Number, PointValue, Summary, Temporality,
};

use super::*;
use crate::segment::test_reader;

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn temp_dir(name: &str) -> TempDir {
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
                points.push(format!("{:?}", codec::decode_point(entry, row)));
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
        day.rows
            .iter()
            .map(|row| format!("{:?}", codec::decode_point(&day.series[&row.series], row)))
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
    store.flush().unwrap();
    drop(store);
    let metrics = dir.0.join("metrics");
    fs::rename(
        metrics.join("1970-01-01.0.seg.parquet"),
        metrics.join("1970-01-01.parquet"),
    )
    .unwrap();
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
        Err(Error::Refused)
    ));
    assert!(matches!(store.flush(), Err(Error::Refused)));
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
