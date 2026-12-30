use std::cell::Cell;
use std::collections::BTreeSet;
use std::convert::Infallible;
use std::fs;
use std::sync::Arc;
use std::time::Duration;

use tinyobserve_telemetry::{AnyValue, KeyValue, Severity};

use super::*;
use crate::rows::{CHUNK_ROWS, LARGEST_READ, MOST_OPEN, Rows};
use crate::tests::{TempDir, day_of, fail_syncs, temp_dir, wait};

const DAY: u64 = NANOS_PER_DAY;

fn open(dir: &TempDir) -> ParquetLogStore {
    ParquetLogStore::open(&dir.0).unwrap()
}

fn kv(key: &str, value: &str) -> KeyValue {
    KeyValue {
        key: key.into(),
        value: Some(AnyValue::String(value.into())),
    }
}

fn log(time: u64, body: &str) -> LogRecord {
    LogRecord {
        time_unix_nano: time,
        observed_time_unix_nano: 0,
        severity_number: 9,
        severity_text: "info".into(),
        body: Some(AnyValue::String(body.into())),
        attributes: vec![],
        resource_attributes: vec![kv("service.name", "api")].into(),
        scope_name: "scope".into(),
        scope_version: "1".into(),
        trace_id: vec![1; 16],
        span_id: vec![2; 8],
        flags: 1,
    }
}

fn everything() -> Query {
    Query {
        start_unix_nano: 0,
        end_unix_nano: 10 * DAY,
        service: None,
        min_severity_number: None,
        attributes: vec![],
        text: None,
    }
}

fn body(record: &LogRecord) -> String {
    match &record.body {
        Some(AnyValue::String(body)) => body.clone(),
        other => format!("{other:?}"),
    }
}

/// Every page of a search, as `(time, sequence, body)`.
fn paged(
    store: &ParquetLogStore,
    query: &Query,
    limit: usize,
    mut between: impl FnMut(usize),
) -> Vec<(u64, u64, String)> {
    let mut found = Vec::new();
    let mut after = None;
    for page in 0..20_000 {
        let got = store.scan(query, limit, after).unwrap();
        for (record, cursor) in got.records.iter().zip(&got.cursors) {
            found.push((cursor.time_unix_nano, cursor.sequence, body(record)));
        }
        let Some(next) = got.next else {
            return found;
        };
        if let Some(after) = after {
            let position = |c: Cursor| (c.time_unix_nano, c.sequence);
            assert!(position(next) < position(after), "no progress at {next:?}");
        }
        after = Some(next);
        between(page);
    }
    panic!("the search does not end");
}

fn all(store: &ParquetLogStore) -> Vec<(u64, u64, String)> {
    paged(store, &everything(), 1000, |_| {})
}

fn bodies(store: &ParquetLogStore) -> Vec<String> {
    all(store).into_iter().map(|(.., body)| body).collect()
}

#[test]
fn a_known_batch_keeps_only_unseen_untimed_records() {
    let dir = temp_dir("logs_duplicates");
    let store = open(&dir);
    let batch = vec![log(5, "a"), log(0, "u"), log(0, "u"), log(6, "b")];
    let received = 100 * SECOND;
    store.append(batch.clone(), received).unwrap();
    let first = [
        (received, 2, "u".to_string()),
        (6, 3, "b".into()),
        (5, 1, "a".into()),
    ];
    assert_eq!(all(&store), first);
    store.append(batch.clone(), received + 60 * SECOND).unwrap();
    assert_eq!(all(&store), first, "within the window");

    drop(store);
    let store = open(&dir);
    store.append(batch.clone(), received + 30 * SECOND).unwrap();
    assert_eq!(all(&store), first, "after a replay");
    store.flush().unwrap();
    drop(store);
    let store = open(&dir);
    let later = received + 61 * SECOND;
    store.append(batch, later).unwrap();
    assert_eq!(all(&store)[0], (later, 4, "u".into()));
    assert_eq!(all(&store)[1..], first);

    // A Batch with no timed record has no Batch key, so only its receipts tell it apart.
    store.append(vec![log(0, "v")], later).unwrap();
    store
        .append(vec![log(0, "v")], later + 61 * SECOND)
        .unwrap();
    assert_eq!(bodies(&store).iter().filter(|b| *b == "v").count(), 2);
}

#[test]
fn a_batch_over_midnight_is_completed_by_its_retry() {
    let dir = temp_dir("logs_two_days");
    let batch = vec![log(DAY - 1, "old"), log(DAY + 1, "new"), log(0, "u")];
    let store = open(&dir);
    let obstacle = dir.0.join("logs/1970-01-02.0.wal");
    fs::create_dir(&obstacle).unwrap();
    assert!(store.append(batch.clone(), DAY + 2).is_err());
    drop(store);
    fs::remove_dir(&obstacle).unwrap();
    let store = open(&dir);
    store.append(batch, DAY + 3).unwrap();
    assert_eq!(bodies(&store), ["u", "new", "old"]);

    // The receipt of the day before counts, until the window is over.
    store.append(vec![log(0, "m")], 3 * DAY - SECOND).unwrap();
    store.append(vec![log(0, "m")], 3 * DAY + SECOND).unwrap();
    assert_eq!(bodies(&store).iter().filter(|b| *b == "m").count(), 1);
    store
        .append(vec![log(0, "m")], 3 * DAY + 100 * SECOND)
        .unwrap();
    assert_eq!(bodies(&store).iter().filter(|b| *b == "m").count(), 2);
}

#[test]
fn sequences_survive_replay_flush_merge_and_reopen() {
    let dir = temp_dir("logs_sequences");
    let logs = dir.0.join("logs");
    let mut store = open(&dir);
    store
        .append(vec![log(7, "1"), log(7, "2"), log(7, "3")], 1)
        .unwrap();
    let numbered = |store: &ParquetLogStore, to: u64| {
        let found: Vec<(u64, String)> = all(store).into_iter().map(|r| (r.1, r.2)).collect();
        let expected: Vec<(u64, String)> = (1..=to).rev().map(|n| (n, n.to_string())).collect();
        assert_eq!(found, expected);
    };
    numbered(&store, 3);
    let steps: [fn(&ParquetLogStore); 4] = [
        |_| {},
        |store| store.flush().unwrap(),
        |store| store.compact().unwrap(),
        |_| {},
    ];
    for (n, step) in (4..).zip(steps) {
        step(&store);
        drop(store);
        store = open(&dir);
        numbered(&store, n - 1);
        store.append(vec![log(7, &n.to_string())], 1).unwrap();
        numbered(&store, n);
    }
    // A segment that the day file already holds does not take the numbering back.
    store.flush().unwrap();
    let stale: Vec<_> = fs::read_dir(&logs)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.to_str().unwrap().ends_with(".seg.parquet"))
        .map(|path| (fs::read(&path).unwrap(), path))
        .collect();
    assert!(!stale.is_empty());
    store.append(vec![log(7, "8")], 1).unwrap();
    store.compact().unwrap();
    drop(store);
    for (bytes, path) in stale {
        fs::write(path, bytes).unwrap();
    }
    let store = open(&dir);
    store.append(vec![log(7, "9")], 1).unwrap();
    numbered(&store, 9);
}

/// Two days, each with a day file, a segment and buffered rows, all sharing times.
fn layered(store: &ParquetLogStore) {
    for layer in 0..3 {
        let batch: Vec<LogRecord> = (0..if layer == 2 { 40 } else { 2500 })
            .map(|n| {
                let day = n % 2 * DAY;
                let rare = if n % 600 == 0 { "rare" } else { "usual" };
                log(1 + day + n % 37, &format!("{rare} {layer} {n}"))
            })
            .collect();
        store.append(batch, 1).unwrap();
        match layer {
            0 => store.compact().unwrap(),
            1 => store.flush().unwrap(),
            _ => {}
        }
    }
}

#[test]
fn pages_cut_by_budgets_and_the_limit_lose_nothing() {
    let dir = temp_dir("logs_paging");
    let store = open(&dir);
    layered(&store);
    let whole = all(&store);
    assert_eq!(whole.len(), 5040);
    assert!(
        whole
            .windows(2)
            .all(|w| (w[0].0, w[0].1) > (w[1].0, w[1].1))
    );
    let rare = Query {
        text: Some("RARE".into()),
        ..everything()
    };
    let matching: Vec<_> = whole
        .iter()
        .filter(|row| row.2.starts_with("rare"))
        .cloned()
        .collect();
    assert_eq!(matching.len(), 11);

    for (kept, examined) in [(1, usize::MAX), (usize::MAX, 1), (usize::MAX, 40_000)] {
        {
            let mut inner = store.inner.lock().unwrap();
            inner.limits.kept_bytes = kept;
            inner.limits.examined_bytes = examined;
        }
        assert_eq!(
            paged(&store, &rare, 1000, |_| {}),
            matching,
            "{kept} {examined}"
        );
        assert_eq!(
            paged(&store, &rare, 3, |_| {}),
            matching,
            "{kept} {examined}"
        );
    }
    let mut inner = store.inner.lock().unwrap();
    inner.limits.kept_bytes = usize::MAX;
    inner.limits.examined_bytes = 1;
    drop(inner);
    // A page stopped by the examined budget says where to go on.
    let first = store.scan(&rare, 1000, None).unwrap();
    assert!(first.records.len() < matching.len());
    assert!(first.next.is_some());
    // The files change between pages, and the cursors stay good.
    let between = |page| match page {
        1 => store.flush().unwrap(),
        3 => store.compact().unwrap(),
        _ => {}
    };
    assert_eq!(paged(&store, &everything(), 97, between), whole);
}

#[test]
fn filter_counts_take_rows_newest_first_across_files() {
    let dir = temp_dir("logs_filter_order");
    let store = open(&dir);
    for layer in 0..3 {
        // Times interleave across the sources.
        let batch = (0..20)
            .map(|n| log((n * 3 + layer) * SECOND, "x"))
            .collect();
        store.append(batch, 1).unwrap();
        if layer < 2 {
            store.flush().unwrap();
        }
    }
    let query = Query {
        end_unix_nano: 60 * SECOND,
        ..everything()
    };
    let newest_first = store.scan(&query, 1000, None).unwrap().records;
    assert_eq!(newest_first.len(), 60);
    let buffered: usize = {
        let inner = store.inner.lock().unwrap();
        let rows = inner.days.values().flat_map(|day| &day.buffer.rows);
        rows.map(codec::Buffered::size).sum()
    };
    let one_more = buffered + 1;
    for budget in [1, 200, buffered, one_more, 1500, usize::MAX] {
        store.inner.lock().unwrap().limits.examined_bytes = budget;
        let counts = store.count_filters(&query).unwrap();
        let read = usize::try_from(counts.services.total).unwrap();
        assert_eq!(counts.partial, read < 60, "{budget}");
        // The buffer has the newest row, then each segment the next one. A source is read whole.
        if budget <= buffered {
            assert_eq!(read, 1, "{budget}");
        } else if budget == one_more {
            assert_eq!(read, 2);
        } else if budget == usize::MAX {
            assert_eq!(read, 60);
        }
        let mut expected = telemetry::FilterCounter::new(query.clone());
        newest_first[..read].iter().for_each(|r| expected.record(r));
        assert_eq!(counts, expected.finish(read < 60), "{budget}");
    }
}

#[test]
fn filters_answer_as_query_matches() {
    let dir = temp_dir("logs_filters");
    let store = open(&dir);
    let mut records: Vec<LogRecord> = [
        "5 \u{212A}m",
        "OK",
        "\u{130}STANBUL",
        "istanbul",
        "\u{394}ELTA",
        "",
    ]
    .iter()
    .zip(1..)
    .map(|(body, time)| log(time, body))
    .collect();
    let mut other = log(7, "");
    other.body = Some(AnyValue::Int(5));
    other.severity_number = 0;
    other.resource_attributes = vec![kv("host", "a")].into();
    records.push(other.clone());
    other.time_unix_nano = 8;
    other.body = None;
    other.severity_number = Severity::Error.number();
    other.attributes = vec![kv("host", "b")];
    records.push(other);
    let mut empty = log(9, "");
    empty.body = Some(AnyValue::Empty);
    empty.attributes = vec![kv("host", "a")];
    records.push(empty);
    store.append(records.clone(), 1).unwrap();
    records.reverse();

    let text = |text: &str| Query {
        text: Some(text.into()),
        ..everything()
    };
    let host = |value: &str| Query {
        attributes: vec![("host".into(), AnyValue::String(value.into()))],
        ..everything()
    };
    let mut queries: Vec<Query> = ["k", "K", "\u{212A}", "i", "\u{130}", "\u{3b4}elta", "", "5"]
        .map(text)
        .into();
    queries.extend([host("a"), host("b")]);
    queries.push(Query {
        service: Some("api".into()),
        min_severity_number: Some(0),
        ..everything()
    });
    queries.push(Query {
        min_severity_number: Some(Severity::Error.number()),
        ..host("b")
    });
    for flushed in [false, true] {
        for query in &queries {
            let expected: Vec<&LogRecord> = records.iter().filter(|r| query.matches(r)).collect();
            let found = store.scan(query, 100, None).unwrap().records;
            assert_eq!(
                found.iter().collect::<Vec<_>>(),
                expected,
                "{query:?} {flushed}"
            );
            let count = LogCountQuery {
                query: query.clone(),
                by: vec!["host".into()],
            };
            let counted: u64 = store.count(&count).unwrap().iter().map(|g| g.count).sum();
            assert_eq!(counted, expected.len() as u64, "{query:?} {flushed}");
        }
        store.flush().unwrap();
    }
    assert_eq!(store.scan(&text("k"), 100, None).unwrap().records.len(), 2);
}

#[test]
fn a_range_that_ends_at_midnight_does_not_open_the_next_day() {
    let dir = temp_dir("logs_midnight");
    let store = open(&dir);
    store
        .append(vec![log(DAY - 1, "a"), log(DAY, "b")], 1)
        .unwrap();
    store.flush().unwrap();
    fs::write(dir.0.join("logs/1970-01-02.0.seg.parquet"), b"damaged").unwrap();
    let query = Query {
        end_unix_nano: DAY,
        ..everything()
    };
    assert_eq!(store.scan(&query, 10, None).unwrap().records.len(), 1);
    assert_eq!(store.count_filters(&query).unwrap().services.total, 1);
    let both = everything();
    let failed = store.scan(&both, 10, None);
    assert!(matches!(failed, Err(QueryError::ReadFailed(_))));
    assert!(matches!(
        store.count_filters(&both),
        Err(QueryError::ReadFailed(_))
    ));
    // The damaged day is only read once the search gets to it.
    store
        .append(vec![log(2 * DAY, "c"), log(2 * DAY, "d")], 1)
        .unwrap();
    assert_eq!(store.scan(&both, 1, None).unwrap().records.len(), 1);
}

#[test]
fn a_read_keeps_its_files_over_a_merge_and_a_drop() {
    let dir = temp_dir("logs_snapshot");
    let store = open(&dir);
    layered(&store);
    let columns = segment::ALL_COLUMNS;
    let top = (10 * DAY, u64::MAX);
    let mut walk = read::Walk::new(&store, &everything(), columns, 0, top).unwrap();
    store.compact().unwrap();
    store.drop_day(0).unwrap();
    store.drop_day(1).unwrap();
    let mut rows = 0;
    while let Some(next) = walk.peek(&|| Ok(())).unwrap() {
        match next {
            read::Next::Unread(_) => walk.read(usize::MAX).unwrap(),
            read::Next::Row => rows += usize::from(walk.pop().is_some()),
        }
    }
    assert_eq!(rows, 5040);
}

#[test]
fn buffered_rows_are_filtered_only_as_far_as_the_read_gets() {
    let dir = temp_dir("logs_lazy_buffer");
    let store = open(&dir);
    let batch = (1..=3000).map(|n| log(n, "x")).collect();
    store.append(batch, 1).unwrap();
    let examined = |need| {
        let top = (10 * DAY, u64::MAX);
        let columns = segment::ALL_COLUMNS;
        let mut walk = read::Walk::new(&store, &everything(), columns, 0, top).unwrap();
        while let Some(read::Next::Unread(_)) = walk.peek(&|| Ok(())).unwrap() {
            walk.read(need).unwrap();
        }
        walk.examined
    };
    let one = examined(1);
    assert!(one > 0, "the newest row was not counted");
    assert_eq!(examined(10), 10 * one);
    assert_eq!(examined(usize::MAX), CHUNK_ROWS * one);
    assert_eq!(all(&store).len(), 3000);
}

#[test]
fn a_merge_reads_its_inputs_a_chunk_at_a_time() {
    let dir = temp_dir("logs_chunks");
    let store = open(&dir);
    for _ in 0..2 {
        let batch = (0..3000).map(|n| log(n + 1, "x")).collect();
        store.append(batch, 1).unwrap();
        store.flush().unwrap();
        // Another Batch for the second segment.
        store.append(vec![log(1, "y")], 1).unwrap();
    }
    LARGEST_READ.set(0);
    store.compact().unwrap();
    assert_eq!(LARGEST_READ.get(), CHUNK_ROWS);
    assert_eq!(all(&store).len(), 3001);
}

#[test]
fn a_merge_opens_only_the_files_whose_rows_are_next() {
    let large = |time| log(time, &format!("{time} {}", "x".repeat(16 << 10)));
    // The times of five segments that follow each other, then of three that overlap.
    let disjoint: Vec<Vec<u64>> = (0..5).map(|n| (3 * n + 1..=3 * n + 3).collect()).collect();
    let overlapping: Vec<Vec<u64>> = (1..=3).map(|n| vec![n, n + 3, n + 6]).collect();
    for (name, segments, open_at_once) in
        [("disjoint", disjoint, 1), ("overlapping", overlapping, 3)]
    {
        let dir = temp_dir(&format!("logs_merge_{name}"));
        let store = open(&dir);
        for times in &segments {
            store
                .append(times.iter().copied().map(large).collect(), 1)
                .unwrap();
            store.flush().unwrap();
        }
        MOST_OPEN.set(0);
        store.compact().unwrap();
        assert_eq!(MOST_OPEN.get(), open_at_once, "{name}");
        let times: Vec<u64> = all(&store).iter().map(|row| row.0).collect();
        let expected: Vec<u64> = (1..=segments.concat().len() as u64).rev().collect();
        assert_eq!(times, expected, "{name}");
    }
}

#[test]
fn a_merge_keeps_the_order_of_files_with_several_row_groups() {
    let dir = temp_dir("logs_merge_row_groups");
    let store = open(&dir);
    store.inner.lock().unwrap().group_rows = 2;
    for times in [&[1, 2, 10, 11][..], &[5, 6]] {
        let batch = times.iter().map(|&time| log(time, "x")).collect();
        store.append(batch, 1).unwrap();
        store.flush().unwrap();
    }
    store.compact().unwrap();
    let times: Vec<u64> = all(&store).iter().map(|row| row.0).collect();
    assert_eq!(times, [11, 10, 6, 5, 2, 1]);
}

#[test]
fn a_merge_keeps_the_order_of_times_on_both_sides_of_the_signed_limit() {
    let dir = temp_dir("logs_merge_signed_limit");
    let store = open(&dir);
    let limit = i64::MAX.cast_unsigned();
    let crossing = vec![log(limit - 1, "a"), log(limit + 1, "c")];
    for batch in [crossing, vec![log(limit, "b")]] {
        store.append(batch, 1).unwrap();
        store.flush().unwrap();
    }
    let name = day_name(limit / DAY);
    let paths = [0, 1].map(|n| dir.0.join(format!("logs/{name}.{n}.seg.parquet")));
    let mut merged = Vec::new();
    rows::merge::<read::Filter>(paths.iter().map(std::path::PathBuf::as_path), |row| {
        merged.push(read::Filter::position(&row));
        Ok(())
    })
    .unwrap();
    assert_eq!(merged, [(limit - 1, 1), (limit, 3), (limit + 1, 2)]);
}

#[test]
fn a_failed_sync_in_a_flush_or_a_merge_loses_no_record() {
    let mut cuts = 0;
    loop {
        let dir = temp_dir(&format!("logs_cut_{cuts}"));
        let store = open(&dir);
        store.append(vec![log(1, "a"), log(0, "u")], 1).unwrap();
        store.flush().unwrap();
        store.append(vec![log(2, "b")], 1).unwrap();
        fail_syncs(&store, cuts, 1);
        let done = store.compact().is_ok();
        drop(store);
        let store = open(&dir);
        let mut expected = bodies(&store);
        expected.sort();
        assert_eq!(expected, ["a", "b", "u"], "cut {cuts}");
        store.append(vec![log(3, "c")], 1).unwrap();
        let numbers: Vec<u64> = all(&store).iter().map(|row| row.1).collect();
        assert_eq!(numbers, [4, 3, 2, 1], "cut {cuts}");
        if done {
            break;
        }
        cuts += 1;
    }
    assert!(cuts > 2);
}

#[test]
fn old_receipts_are_forgotten() {
    let dir = temp_dir("logs_receipts");
    let store = open(&dir);
    let kept = |store: &ParquetLogStore| {
        let inner = store.inner.lock().unwrap();
        inner.days["1970-01-01"].state.receipts.len()
    };
    store.append(vec![log(0, "a")], SECOND).unwrap();
    store.flush().unwrap();
    store.append(vec![log(0, "b")], 602 * SECOND).unwrap();
    assert_eq!(kept(&store), 1);
    store.compact().unwrap();
    drop(store);
    let store = open(&dir);
    assert_eq!(kept(&store), 1);
}

#[test]
fn a_read_past_its_deadline_times_out_and_a_cancelled_one_stops() {
    let dir = temp_dir("logs_deadline");
    let store = open(&dir);
    layered(&store);
    let query = everything();
    let count = LogCountQuery {
        query: query.clone(),
        by: vec![],
    };
    let checks = Cell::new(0);
    let cancelled = || {
        checks.set(checks.get() + 1);
        checks.get() > 3
    };
    let page = read::scan(&store, &query, 10_000, None, &cancelled).unwrap();
    assert!(page.records.is_empty() && page.next.is_none());
    assert_eq!(checks.replace(0), 4);
    assert!(read::count(&store, &count, &cancelled).unwrap().is_empty());
    assert_eq!(checks.replace(0), 4);
    let filters = read::count_filters(&store, &query, &cancelled).unwrap();
    assert_eq!(filters, FilterCounts::default());
    assert_eq!(checks.replace(0), 4);

    store.inner.lock().unwrap().deadline = Duration::ZERO;
    let scanned = store.scan(&query, 1, None);
    assert!(matches!(scanned, Err(QueryError::TimedOut)));
    assert!(matches!(store.count(&count), Err(QueryError::TimedOut)));
    let filters = store.count_filters(&query);
    assert!(matches!(filters, Err(QueryError::TimedOut)));
}

#[test]
fn the_handle_is_a_log_store() {
    let dir = temp_dir("logs_handle");
    let store = Arc::new(open(&dir));
    let handle = ParquetLogHandle::spawn(Arc::clone(&store), dir.0.clone(), || 0).unwrap();
    wait(async {
        LogStore::append(&handle, vec![log(1, "a")], 1)
            .await
            .unwrap();
        let page = handle.scan(everything(), 10, None).await.unwrap();
        assert_eq!(page.records, [log(1, "a")]);
        let count = LogCountQuery {
            query: everything(),
            by: vec![],
        };
        assert_eq!(handle.count(count).await.unwrap()[0].count, 1);
        let filters = handle.count_filters(everything()).await.unwrap();
        assert_eq!(filters.services.total, 1);
        assert_eq!(handle.stored_days().await.unwrap()[0].day, 0);
    });
}

#[test]
fn a_day_file_that_does_not_say_what_it_holds_is_refused() {
    let dir = temp_dir("logs_no_through");
    let store = open(&dir);
    store.append(vec![log(DAY, "a")], 1).unwrap();
    store.flush().unwrap();
    drop(store);
    let logs = dir.0.join("logs");
    let segment = logs.join("1970-01-02.0.seg.parquet");
    fs::copy(segment, logs.join("1970-01-02.parquet")).unwrap();
    assert!(matches!(
        ParquetLogStore::open(&dir.0),
        Err(crate::Error::Corrupt(Signal::Logs, "footer metadata"))
    ));
}

#[test]
fn a_segment_that_claims_to_hold_others_is_refused() {
    let dir = temp_dir("logs_through");
    let store = open(&dir);
    store.append(vec![log(DAY, "a")], 1).unwrap();
    store.compact().unwrap();
    drop(store);
    let logs = dir.0.join("logs");
    let segment = logs.join("1970-01-02.4.seg.parquet");
    fs::rename(logs.join("1970-01-02.parquet"), &segment).unwrap();
    assert!(matches!(
        ParquetLogStore::open(&dir.0),
        Err(crate::Error::Corrupt(Signal::Logs, "footer metadata"))
    ));
    assert!(segment.exists());
}

#[test]
fn a_file_with_other_columns_fails_the_query() {
    let dir = temp_dir("logs_schema");
    let store = open(&dir);
    store.append(vec![log(DAY, "a")], 1).unwrap();
    store.flush().unwrap();
    let schema = "message logs { REQUIRED INT32 time; REQUIRED INT32 seq; }";
    let schema = parquet::schema::parser::parse_message_type(schema).unwrap();
    let path = dir.0.join("logs/1970-01-02.0.seg.parquet");
    assert!(path.exists());
    let file = fs::File::create(&path).unwrap();
    parquet::file::writer::SerializedFileWriter::new(file, schema.into(), Arc::default())
        .unwrap()
        .close()
        .unwrap();
    assert!(store.scan(&everything(), 10, None).is_err());
}

#[test]
fn a_page_inside_many_equal_times_skips_the_groups_before_it() {
    let dir = temp_dir("logs_equal_times");
    let store = open(&dir);
    store.inner.lock().unwrap().group_rows = 100;
    let batch = (0..1000).map(|_| log(DAY, "x")).collect();
    store.append(batch, 1).unwrap();
    store.flush().unwrap();
    let examined = |sequence| {
        let columns = segment::ALL_COLUMNS;
        let top = (DAY, sequence);
        let mut walk = read::Walk::new(&store, &everything(), columns, 0, top).unwrap();
        while let Some(read::Next::Unread(_)) = walk.peek(&|| Ok(())).unwrap() {
            walk.read(1).unwrap();
        }
        assert_eq!(walk.pop().unwrap().sequence, sequence);
        walk.examined
    };
    assert_eq!(examined(100), examined(1000));
}

#[test]
fn a_text_filter_does_not_read_other_bodies() {
    let dir = temp_dir("logs_other_bodies");
    let store = open(&dir);
    let mut record = log(DAY, "");
    record.body = Some(AnyValue::Bytes(vec![7; 100_000]));
    store.append(vec![record], 1).unwrap();
    store.flush().unwrap();
    let columns = segment::Columns {
        body: true,
        attributes: false,
        rest: false,
    };
    let top = (DAY, u64::MAX);
    let mut walk = read::Walk::new(&store, &everything(), columns, 0, top).unwrap();
    while let Some(read::Next::Unread(_)) = walk.peek(&|| Ok(())).unwrap() {
        walk.read(1).unwrap();
    }
    assert!(walk.pop().is_some());
    assert!(walk.examined < 10_000);
}

#[test]
fn receipts_expire_in_any_order_of_the_files() {
    let dir = temp_dir("logs_receipt_order");
    let store = open(&dir);
    for received in [DAY, DAY + 1800 * SECOND] {
        store.append(vec![log(0, "x")], received).unwrap();
        store.flush().unwrap();
    }
    let old = dir.0.join("logs/1970-01-02.0.seg.parquet");
    let new = dir.0.join("logs/1970-01-02.1.seg.parquet");
    for files in [[&old, &new], [&new, &old]] {
        let mut state = State::default();
        for file in files {
            Logs::load(&mut state, file).unwrap();
        }
        assert_eq!(state.receipts.len(), 1);
    }
}

fn convert(
    store: &ParquetLogStore,
    batches: &[Vec<LogRecord>],
) -> Result<Conversion, ConvertError<Infallible>> {
    let rows = batches.concat().len() as u64;
    store.convert_day(0, day_of(rows), batches.iter().cloned().map(Ok))
}

/// Records of the other store, at the times of some of `mixed` and of one another.
fn exported() -> Vec<Vec<LogRecord>> {
    vec![
        vec![log(1, "s1"), log(5, "s2"), log(5, "s3")],
        vec![log(5, "s4"), log(7, "s5")],
    ]
}

/// A day file, a segment and a live WAL with a record without a time.
fn mixed(dir: &TempDir) -> ParquetLogStore {
    let store = open(dir);
    store.append(vec![log(1, "p1"), log(5, "p2")], 1).unwrap();
    store.compact().unwrap();
    store.append(vec![log(5, "p3"), log(5, "p4")], 1).unwrap();
    store.flush().unwrap();
    store.append(vec![log(0, "u")], 9).unwrap();
    store
}

/// `mixed` with `exported` converted into it.
fn expected_mix() -> Vec<(u64, u64, String)> {
    [
        (9, 5, "u"),
        (7, 10, "s5"),
        (5, 9, "s4"),
        (5, 8, "s3"),
        (5, 7, "s2"),
        (5, 4, "p4"),
        (5, 3, "p3"),
        (5, 2, "p2"),
        (1, 6, "s1"),
        (1, 1, "p1"),
    ]
    .map(|(time, sequence, body)| (time, sequence, body.to_string()))
    .into()
}

/// The files of the logs, by name, with their bytes.
fn contents(dir: &TempDir) -> Vec<(String, Vec<u8>)> {
    let mut files: Vec<_> = fs::read_dir(dir.0.join("logs"))
        .unwrap()
        .map(|entry| entry.unwrap())
        .map(|entry| {
            let name = entry.file_name().into_string().unwrap();
            (name, fs::read(entry.path()).unwrap())
        })
        .collect();
    files.sort();
    files
}

fn names(dir: &TempDir) -> Vec<String> {
    contents(dir).into_iter().map(|(name, _)| name).collect()
}

#[test]
fn a_converted_day_is_numbered_after_the_records_it_holds() {
    let dir = temp_dir("logs_convert_numbers");
    let store = mixed(&dir);
    store.inner.lock().unwrap().flush_bytes = 1;
    MOST_OPEN.set(0);
    assert_eq!(convert(&store, &exported()).unwrap(), Conversion::Converted);
    // One temporary segment, and the day file, segment or flush that overlaps it.
    let open_at_once = MOST_OPEN.get();
    for limit in [1, 2, 3, 1000] {
        let found = paged(&store, &everything(), limit, |_| {});
        assert_eq!(found, expected_mix(), "{limit}");
    }
    assert_eq!(open_at_once, 2);
    drop(store);
    assert_eq!(all(&open(&dir)), expected_mix());
}

#[test]
fn records_appended_after_a_conversion_come_after_it() {
    let dir = temp_dir("logs_convert_append");
    let store = mixed(&dir);
    convert(&store, &exported()).unwrap();
    let sequence = |store: &ParquetLogStore, wanted: &str| {
        let found = all(store).into_iter().find(|row| row.2 == wanted);
        found.unwrap().1
    };
    store.append(vec![log(5, "later")], 10).unwrap();
    assert_eq!(sequence(&store, "later"), 11);
    drop(store);
    let store = open(&dir);
    store.append(vec![log(5, "latest")], 11).unwrap();
    assert_eq!(sequence(&store, "latest"), 12);
}

#[test]
fn the_receipts_of_the_live_part_survive_a_conversion() {
    let dir = temp_dir("logs_convert_receipts");
    let store = mixed(&dir);
    convert(&store, &exported()).unwrap();
    let retry = |store: &ParquetLogStore, after: u64| {
        let received = 9 + after * SECOND;
        store.append(vec![log(0, "u")], received).unwrap();
        bodies(store).iter().filter(|body| *body == "u").count()
    };
    assert_eq!(retry(&store, 30), 1);
    drop(store);
    assert_eq!(retry(&open(&dir), 40), 1, "reopened");
}

#[test]
fn converted_records_have_no_batch_key() {
    let dir = temp_dir("logs_convert_no_key");
    let store = open(&dir);
    let batch = vec![log(1, "a"), log(2, "b")];
    convert(&store, std::slice::from_ref(&batch)).unwrap();
    store.append(batch, 1).unwrap();
    assert_eq!(bodies(&store), ["b", "b", "a", "a"]);
    drop(store);
    assert_eq!(bodies(&open(&dir)), ["b", "b", "a", "a"], "reopened");
}

#[test]
fn a_log_conversion_that_fails_at_any_step_can_be_run_again() {
    let batches = [vec![log(1, "s1")], vec![log(5, "s2")], vec![log(7, "s3")]];
    let sorted = |store: &ParquetLogStore| {
        let mut bodies = bodies(store);
        bodies.sort();
        bodies
    };
    // Three temporary segments, the merged file and its directory. A day with a live WAL also
    // syncs the segment of its flush and the directory.
    for (is_mixed, steps) in [(false, 5), (true, 7)] {
        let live: &[&str] = if is_mixed {
            &["p1", "p2", "p3", "p4", "u"]
        } else {
            &[]
        };
        let mut every = [live, &["s1", "s2", "s3"]].concat();
        every.sort_unstable();
        for after in 0.. {
            let dir = temp_dir(&format!("logs_convert_fault_{is_mixed}_{after}"));
            let store = if is_mixed { mixed(&dir) } else { open(&dir) };
            store.inner.lock().unwrap().flush_bytes = 1;
            fail_syncs(&store, after, 1);
            let result = convert(&store, &batches);
            if result.is_ok() {
                assert_eq!(after, steps, "mixed: {is_mixed}");
                break;
            }
            assert!(
                matches!(result, Err(ConvertError::Store(Error::Io(_)))),
                "{result:?}"
            );
            let left = names(&dir);
            assert!(
                !left.iter().any(|name| name.contains(".tmp")),
                "step {after} left {left:?}"
            );
            drop(store);
            let store = open(&dir);
            // Only the last step, the directory sync, comes after the rename.
            let committed = after == steps - 1;
            let stored = if committed { &every[..] } else { live };
            assert_eq!(sorted(&store), stored, "mixed: {is_mixed}, step {after}");
            let again = if committed {
                Conversion::AlreadyConverted
            } else {
                Conversion::Converted
            };
            assert_eq!(convert(&store, &batches).unwrap(), again);
            assert_eq!(sorted(&store), every, "mixed: {is_mixed}, step {after}");
            let numbers: BTreeSet<u64> = all(&store).iter().map(|row| row.1).collect();
            assert_eq!(numbers.len(), every.len(), "step {after}");
        }
    }
}

#[test]
fn a_missing_record_leaves_the_day_as_it_was() {
    let dir = temp_dir("logs_convert_missing");
    let store = mixed(&dir);
    let before = contents(&dir);
    let batches = [vec![log(1, "s1")], vec![log(5, "s2")]];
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
    store.append(vec![log(9, "later")], 10).unwrap();
    assert_eq!(all(&store)[0], (9, 6, "later".into()));
    assert_eq!(convert(&store, &batches).unwrap(), Conversion::Converted);
}

#[test]
fn a_converted_log_day_is_not_converted_again() {
    let dir = temp_dir("logs_convert_again");
    let records: Vec<LogRecord> = (0..20_000).map(|n| log(n + 1, &n.to_string())).collect();
    let again = |store: &ParquetLogStore, stage: &str| {
        let unread = std::iter::from_fn(|| -> Option<Result<Vec<LogRecord>, Infallible>> {
            panic!("the source was read")
        });
        let result = store.convert_day(0, day_of(20_000), unread).unwrap();
        assert_eq!(result, Conversion::AlreadyConverted, "{stage}");
    };
    let store = open(&dir);
    assert_eq!(convert(&store, &[records]).unwrap(), Conversion::Converted);
    again(&store, "at once");
    drop(store);
    let store = open(&dir);
    again(&store, "reopened");

    for time in [1, 2] {
        store.append(vec![log(time + 20_000, "live")], 1).unwrap();
        store.flush().unwrap();
    }
    let rows = all(&store);
    assert_eq!(rows.len(), 20_002);
    let day_file = fs::read(dir.0.join("logs/1970-01-01.parquet")).unwrap();
    assert_eq!(store.merge_segments(2).unwrap(), 1);
    let left = fs::read(dir.0.join("logs/1970-01-01.parquet")).unwrap();
    assert!(left == day_file, "the day file was written again");
    again(&store, "partly merged");
    drop(store);
    let store = open(&dir);
    again(&store, "partly merged and reopened");
    store.compact().unwrap();
    assert_eq!(names(&dir), ["1970-01-01.parquet", "lock"]);
    again(&store, "compacted");
    drop(store);
    let store = open(&dir);
    again(&store, "compacted and reopened");
    assert_eq!(all(&store), rows);

    let result = store.convert_day(
        0,
        day_of(20_001),
        std::iter::empty::<Result<_, Infallible>>(),
    );
    assert!(
        matches!(
            result,
            Err(ConvertError::Changed {
                found: 20_001,
                recorded: 20_000
            })
        ),
        "{result:?}"
    );
}

#[test]
fn every_field_of_a_converted_record_survives() {
    let bodies = [
        Some(AnyValue::String("text".into())),
        Some(AnyValue::String(String::new())),
        Some(AnyValue::Bool(true)),
        Some(AnyValue::Int(-5)),
        Some(AnyValue::Double(1.5)),
        Some(AnyValue::Bytes(vec![0, 255])),
        Some(AnyValue::Array(vec![AnyValue::Int(1), AnyValue::Empty])),
        Some(AnyValue::KeyValueList(vec![kv("k", "v")])),
        Some(AnyValue::Empty),
        None,
    ];
    let mut records: Vec<LogRecord> = bodies
        .into_iter()
        .zip(1..)
        .map(|(body, time)| LogRecord {
            observed_time_unix_nano: time + 100,
            attributes: vec![kv("path", "/")],
            body,
            ..log(time, "")
        })
        .collect();
    records.push(LogRecord {
        time_unix_nano: 11,
        observed_time_unix_nano: 0,
        severity_number: 0,
        severity_text: String::new(),
        body: None,
        attributes: vec![],
        resource_attributes: vec![].into(),
        scope_name: "".into(),
        scope_version: "".into(),
        trace_id: vec![],
        span_id: vec![],
        flags: 0,
    });
    let dir = temp_dir("logs_convert_fields");
    let store = open(&dir);
    convert(&store, std::slice::from_ref(&records)).unwrap();
    records.reverse();
    assert_eq!(
        store.scan(&everything(), 100, None).unwrap().records,
        records
    );
}
