use std::cell::Cell;
use std::convert::Infallible;
use std::fs;
use std::sync::Arc;
use std::time::Duration;

use prost::Message;
use tinyobserve_telemetry::{AnyValue, KeyValue, SpanEvent, SpanLink, TraceRoot};

use super::*;
use crate::rows::{CHUNK_ROWS, LARGEST_READ, MOST_OPEN};
use crate::tests::{TempDir, day_of, temp_dir, wait};

const DAY: u64 = NANOS_PER_DAY;

fn open(dir: &TempDir) -> ParquetTraceStore {
    ParquetTraceStore::open(&dir.0).unwrap()
}

fn kv(key: &str, value: &str) -> KeyValue {
    KeyValue {
        key: key.into(),
        value: Some(AnyValue::String(value.into())),
    }
}

fn id(n: u64) -> Vec<u8> {
    [n.to_be_bytes(), [1; 8]].concat()
}

/// A root span of trace `trace`, named by its start.
fn span(trace: u64, start: u64) -> Span {
    Span {
        trace_id: id(trace),
        span_id: (start + 1).to_be_bytes().into(),
        parent_span_id: vec![],
        trace_state: String::new(),
        flags: 0,
        name: start.to_string(),
        kind: 1,
        start_time_unix_nano: start,
        end_time_unix_nano: start + 1,
        attributes: vec![],
        events: vec![],
        links: vec![],
        status_code: 0,
        status_message: String::new(),
        resource_attributes: vec![kv("service.name", "api")].into(),
        scope_name: "scope".into(),
        scope_version: "1".into(),
    }
}

fn child(trace: u64, start: u64, parent: u64) -> Span {
    Span {
        parent_span_id: (parent + 1).to_be_bytes().into(),
        ..span(trace, start)
    }
}

fn everything() -> TraceQuery {
    TraceQuery {
        start_unix_nano: 0,
        end_unix_nano: 10 * DAY,
        service: None,
        operation: None,
        min_duration_nanos: None,
        attributes: vec![],
        errors_only: false,
    }
}

fn names(trace: Option<Trace>) -> Vec<String> {
    let spans = trace.map(|trace| trace.spans).unwrap_or_default();
    spans.into_iter().map(|span| span.name).collect()
}

/// Every trace of a search, as `(trace id, cursor)`.
fn paged(
    store: &ParquetTraceStore,
    query: &TraceQuery,
    limit: usize,
    mut between: impl FnMut(usize),
) -> Vec<(Vec<u8>, Cursor)> {
    let mut found = Vec::new();
    let mut after: Option<Cursor> = None;
    for page in 0..20_000 {
        let got = store.search_traces(query, limit, after).unwrap();
        let ids = got.traces.into_iter().map(|trace| trace.trace_id);
        found.extend(ids.zip(got.cursors));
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

fn ids(store: &ParquetTraceStore, query: &TraceQuery) -> Vec<Vec<u8>> {
    let found = paged(store, query, 100, |_| {});
    found.into_iter().map(|(id, _)| id).collect()
}

/// Runs `check` on the rows in the buffer, a segment, a day file and after a reopen.
fn in_every_state(
    dir: &TempDir,
    store: ParquetTraceStore,
    check: impl Fn(&ParquetTraceStore, &str),
) {
    check(&store, "buffer");
    store.flush().unwrap();
    check(&store, "segment");
    store.compact().unwrap();
    check(&store, "day file");
    drop(store);
    check(&open(dir), "reopened");
}

#[test]
fn spans_come_back_as_stored() {
    let dir = temp_dir("traces_round_trip");
    let store = open(&dir);
    let attributes = vec![
        kv("a", "b"),
        KeyValue {
            key: "nested".into(),
            value: Some(AnyValue::KeyValueList(vec![kv("k", "v")])),
        },
        KeyValue {
            key: "empty".into(),
            value: None,
        },
    ];
    let full = Span {
        trace_state: "state".into(),
        flags: u32::MAX,
        kind: -1,
        status_code: i32::MIN,
        status_message: "message".into(),
        attributes: attributes.clone(),
        events: vec![SpanEvent {
            time_unix_nano: u64::MAX,
            name: "event".into(),
            attributes: attributes.clone(),
        }],
        links: vec![SpanLink {
            trace_id: id(9),
            span_id: vec![3; 8],
            trace_state: "linked".into(),
            attributes,
            flags: u32::MAX,
        }],
        ..span(1, 10)
    };
    let backwards = Span {
        end_time_unix_nano: 3,
        ..span(1, 20)
    };
    let far = Span {
        end_time_unix_nano: u64::MAX,
        ..span(1, 30)
    };
    let zeros = Span {
        parent_span_id: vec![0; 8],
        span_id: vec![],
        ..span(1, 40)
    };
    let nameless = Span {
        trace_id: vec![],
        ..span(1, 50)
    };
    let spans = vec![full, backwards, far, zeros];
    store.append(spans.clone()).unwrap();
    store.append(vec![nameless.clone()]).unwrap();
    in_every_state(&dir, store, |store, state| {
        let trace = store.trace(&id(1)).unwrap().unwrap();
        assert_eq!(trace.spans, spans, "{state}");
        assert!(!trace.summary.incomplete, "{state}");
        let empty = store.trace(&[]).unwrap().unwrap();
        assert_eq!(empty.spans, std::slice::from_ref(&nameless), "{state}");
        assert_eq!(store.trace(&id(2)).unwrap(), None, "{state}");
    });
}

#[test]
fn a_trace_is_summed_over_two_days_the_files_and_the_buffer() {
    let dir = temp_dir("traces_split");
    let store = open(&dir);
    let root = Span {
        status_code: 0,
        ..span(1, DAY + 5)
    };
    store.append(vec![child(1, DAY - 5, DAY + 5)]).unwrap();
    store.compact().unwrap();
    let failed = Span {
        status_code: 2,
        end_time_unix_nano: DAY + 100,
        ..child(1, DAY + 7, DAY + 5)
    };
    store.append(vec![failed]).unwrap();
    store.flush().unwrap();
    store.append(vec![child(1, DAY + 9, DAY + 5)]).unwrap();
    let summary = store.trace(&id(1)).unwrap().unwrap().summary;
    assert_eq!(summary.root, None);
    assert!(summary.incomplete);

    // The root arrives late, filed before spans already stored.
    store.append(vec![root]).unwrap();
    let check = |store: &ParquetTraceStore, state: &str| {
        let page = store.search_traces(&everything(), 10, None).unwrap();
        assert_eq!(page.traces.len(), 1, "{state}");
        let trace = store.trace(&id(1)).unwrap().unwrap();
        assert_eq!(trace.summary, page.traces[0], "{state}");
        let summary = trace.summary;
        assert_eq!(summary.start_unix_nano, DAY - 5, "{state}");
        assert_eq!(summary.duration_nanos, 105, "{state}");
        assert_eq!(summary.span_count, 4, "{state}");
        assert!(summary.error && !summary.incomplete, "{state}");
        let expected = TraceRoot {
            service: Some("api".into()),
            name: (DAY + 5).to_string(),
        };
        assert_eq!(summary.root, Some(expected), "{state}");
        assert_eq!(trace.spans[0].start_time_unix_nano, DAY - 5, "{state}");
        // The newest matching span decides the place.
        assert_eq!(page.cursors[0].time_unix_nano, DAY + 9, "{state}");
    };
    in_every_state(&dir, store, check);
    let store = open(&dir);
    store.append(vec![child(1, DAY + 11, 999)]).unwrap();
    assert!(store.trace(&id(1)).unwrap().unwrap().summary.incomplete);
}

#[test]
fn a_retried_batch_is_stored_once() {
    let dir = temp_dir("traces_retry");
    let batch = vec![span(1, 5), span(1, 5), span(1, DAY + 5)];
    let store = open(&dir);
    store.append(batch.clone()).unwrap();
    store.append(batch.clone()).unwrap();
    drop(store);
    let store = open(&dir);
    store.append(batch.clone()).unwrap();
    assert_eq!(names(store.trace(&id(1)).unwrap()).len(), 3, "replayed");
    store.compact().unwrap();
    drop(store);
    let store = open(&dir);
    store.append(batch.clone()).unwrap();
    assert_eq!(names(store.trace(&id(1)).unwrap()).len(), 3, "compacted");
    // Another content is another Batch.
    store.append(vec![span(1, 6)]).unwrap();
    assert_eq!(names(store.trace(&id(1)).unwrap()).len(), 4);
}

#[test]
fn each_filter_narrows_a_search() {
    let dir = temp_dir("traces_filters");
    let store = open(&dir);
    let web = Span {
        resource_attributes: vec![kv("service.name", "web")].into(),
        ..span(1, 10)
    };
    let slow = Span {
        end_time_unix_nano: 120,
        ..span(2, 20)
    };
    let tagged = Span {
        attributes: vec![kv("k", "v")],
        ..span(3, 30)
    };
    let backwards = Span {
        end_time_unix_nano: 0,
        status_code: 2,
        ..span(4, 40)
    };
    store.append(vec![web, slow, tagged, backwards]).unwrap();
    let query = everything();
    let cases = [
        (
            TraceQuery {
                service: Some("web".into()),
                ..query.clone()
            },
            vec![1],
        ),
        (
            TraceQuery {
                operation: Some("20".into()),
                ..query.clone()
            },
            vec![2],
        ),
        (
            TraceQuery {
                min_duration_nanos: Some(2),
                ..query.clone()
            },
            vec![2],
        ),
        (
            TraceQuery {
                attributes: vec![("k".into(), AnyValue::String("v".into()))],
                ..query.clone()
            },
            vec![3],
        ),
        (
            TraceQuery {
                errors_only: true,
                ..query.clone()
            },
            vec![4],
        ),
        (
            TraceQuery {
                start_unix_nano: 20,
                end_unix_nano: 40,
                ..query.clone()
            },
            vec![3, 2],
        ),
    ];
    in_every_state(&dir, store, |store, state| {
        for (query, expected) in &cases {
            let expected: Vec<Vec<u8>> = expected.iter().map(|&n| id(n)).collect();
            assert_eq!(ids(store, query), expected, "{state} {query:?}");
        }
    });
}

/// Traces over two days, each with spans in a day file, a segment and the buffer.
fn layered(store: &ParquetTraceStore) {
    for layer in 0..3 {
        let batch = (0..if layer == 2 { 40 } else { 2500 })
            .map(|n| {
                let start = 1 + n % 2 * DAY + n % 37;
                Span {
                    name: if n % 600 == 0 { "rare" } else { "usual" }.into(),
                    span_id: (layer * 10_000 + n).to_be_bytes().into(),
                    ..span(n % 700, start)
                }
            })
            .collect();
        store.append(batch).unwrap();
        match layer {
            0 => store.compact().unwrap(),
            1 => store.flush().unwrap(),
            _ => {}
        }
    }
}

#[test]
fn pages_cut_by_the_limit_and_the_budget_lose_and_repeat_nothing() {
    let dir = temp_dir("traces_paging");
    let store = open(&dir);
    layered(&store);
    let rare = TraceQuery {
        operation: Some("rare".into()),
        ..everything()
    };
    let whole = store.search_traces(&rare, 100, None).unwrap();
    assert!(whole.next.is_none());
    let whole: Vec<_> = whole.traces.into_iter().map(|t| t.trace_id).collect();
    assert_eq!(whole.len(), 5);
    let all = paged(&store, &everything(), 1000, |_| {});
    assert_eq!(all.len(), 700);

    // A full page without another trace has no next.
    let full = store.search_traces(&rare, whole.len(), None).unwrap();
    assert!(full.next.is_none());
    let cut = store.search_traces(&rare, 3, None).unwrap();
    assert_eq!(cut.next, cut.cursors.last().copied());

    for budget in [1, 40_000] {
        store.inner.lock().unwrap().limits.examined_bytes = budget;
        let first = store.search_traces(&rare, 100, None).unwrap();
        assert!(first.traces.len() < whole.len(), "{budget}");
        assert!(first.next.is_some(), "{budget}");
        assert_eq!(ids(&store, &rare), whole, "{budget}");
    }
    store.inner.lock().unwrap().limits.examined_bytes = 4 << 20;
    // The files change between pages, and the cursors stay good.
    let between = |page| match page {
        1 => store.flush().unwrap(),
        3 => store.compact().unwrap(),
        _ => {}
    };
    assert_eq!(paged(&store, &everything(), 7, between), all);
}

#[test]
fn a_search_that_drops_every_trace_stops_at_the_budget() {
    let dir = temp_dir("traces_no_errors");
    let store = open(&dir);
    for day in 0..4 {
        let spans = (0..300).map(|n| span(day * 300 + n, day * DAY + n));
        store.append(spans.collect()).unwrap();
        store.compact().unwrap();
    }
    // Far more than the columns read, so the probes of the indexes use it.
    store.inner.lock().unwrap().limits.examined_bytes = 1 << 20;
    let errors = TraceQuery {
        errors_only: true,
        ..everything()
    };
    let (mut after, mut pages) = (None, 0);
    loop {
        let page = store.search_traces(&errors, 20, after).unwrap();
        assert!(page.traces.is_empty());
        pages += 1;
        let Some(next) = page.next else { break };
        let earlier = |last: Cursor| {
            (next.time_unix_nano, next.sequence) < (last.time_unix_nano, last.sequence)
        };
        assert!(after.is_none_or(earlier), "page {pages}");
        after = Some(next);
    }
    assert!((4..100).contains(&pages), "{pages}");
}

#[test]
fn days_of_one_span_use_the_budget_of_a_search() {
    let dir = temp_dir("traces_small_days");
    let store = open(&dir);
    for day in 0..30 {
        store.append(vec![span(day, day * DAY)]).unwrap();
    }
    store.compact().unwrap();
    store.inner.lock().unwrap().limits.examined_bytes = 100 * 1024;
    let errors = TraceQuery {
        end_unix_nano: 30 * DAY,
        errors_only: true,
        ..everything()
    };
    // Each trace probes 30 files, so four of them use the budget.
    let page = store.search_traces(&errors, 20, None).unwrap();
    assert!(
        page.next
            .is_some_and(|next| next.time_unix_nano >= 25 * DAY)
    );
}

#[test]
fn a_lookup_is_cut_at_the_span_and_byte_limits_under_a_whole_summary() {
    let dir = temp_dir("traces_truncated");
    let store = open(&dir);
    store
        .append((1..=600).map(|n| span(1, n)).collect())
        .unwrap();
    store.flush().unwrap();
    store
        .append((601..=900).map(|n| span(1, n)).collect())
        .unwrap();
    let cut = |spans, bytes| {
        let mut inner = store.inner.lock().unwrap();
        inner.limits.max_spans = spans;
        inner.limits.kept_bytes = bytes;
        drop(inner);
        let trace = store.trace(&id(1)).unwrap().unwrap();
        assert_eq!(trace.summary.span_count, 900);
        assert!(trace.spans.len() == 900 || trace.truncated());
        let names = names(Some(trace));
        let expected: Vec<String> = (1..=names.len()).map(|n| n.to_string()).collect();
        assert_eq!(names, expected);
        names.len()
    };
    assert_eq!(cut(700, usize::MAX), 700);
    assert_eq!(cut(10_000, 1), 1, "at least one span");
    let one = {
        let inner = store.inner.lock().unwrap();
        let day = &inner.days["1970-01-01"];
        day.buffer.rows[0].size()
    };
    // The names of the first spans are shorter than the one measured.
    let kept = cut(10_000, 10 * one);
    assert!((10..=11).contains(&kept), "{kept}");
    assert_eq!(cut(10_000, usize::MAX), 900);
}

/// Two trace ids with one hash.
fn colliding() -> (u64, u64) {
    let mut seen = std::collections::HashMap::new();
    (0..)
        .find_map(|n| {
            let other = seen.insert(index::hash32(&id(n)), n)?;
            Some((other, n))
        })
        .unwrap()
}

#[test]
fn ids_with_one_hash_are_told_apart() {
    let dir = temp_dir("traces_collision");
    let store = open(&dir);
    let (a, b) = colliding();
    store
        .append(vec![span(a, 1), span(b, 2), span(a, 3)])
        .unwrap();
    in_every_state(&dir, store, |store, state| {
        assert_eq!(names(store.trace(&id(a)).unwrap()), ["1", "3"], "{state}");
        assert_eq!(names(store.trace(&id(b)).unwrap()), ["2"], "{state}");
        assert_eq!(ids(store, &everything()), [id(a), id(b)], "{state}");
    });
}

#[test]
fn every_trace_is_found_in_an_index_of_many_blocks() {
    let hash = |n: &u64| index::hash32(&id(*n));
    // One trace fills more than two blocks of 512 entries. With the highest hash the others
    // are guessed too high, with the lowest one too low.
    let high = (1..=3000).max_by_key(hash).unwrap();
    let low = (1..=3000).min_by_key(hash).unwrap();
    for heavy in [high, low] {
        let dir = temp_dir(&format!("traces_blocks_{heavy}"));
        let store = open(&dir);
        let mut spans: Vec<Span> = (0..1500).map(|n| span(heavy, n)).collect();
        let others = (1..=3000).filter(|&n| n != heavy);
        spans.extend(others.clone().map(|n| span(n, 1500 + n)));
        store.append(spans).unwrap();
        store.flush().unwrap();
        assert_eq!(store.trace(&id(heavy)).unwrap().unwrap().spans.len(), 1500);
        for n in others.step_by(11) {
            let found = names(store.trace(&id(n)).unwrap());
            assert_eq!(found, [(1500 + n).to_string()], "{heavy} {n}");
        }
        assert_eq!(store.trace(&id(3001)).unwrap(), None);
    }
}

/// The one file of the store, and where its index is.
fn indexed(dir: &TempDir) -> (std::path::PathBuf, usize, usize) {
    let path = dir.0.join("traces/1970-01-01.0.seg.parquet");
    let reader = segment::open(fs::File::open(&path).unwrap(), false).unwrap();
    let (offset, length) = footer::location(reader.metadata(), index::KEY, Signal::Traces).unwrap();
    (path, usize::try_from(offset).unwrap(), length)
}

#[test]
fn a_corrupt_index_fails_the_lookup() {
    let dir = temp_dir("traces_corrupt_index");
    let store = open(&dir);
    store
        .append((1..=100).map(|n| span(n, n)).collect())
        .unwrap();
    store.flush().unwrap();
    let (path, offset, length) = indexed(&dir);
    let good = fs::read(&path).unwrap();
    drop(store);
    // Opened again each time: a store keeps where the index of a file is.
    let refused = |bytes: Vec<u8>, state| {
        fs::write(&path, bytes).unwrap();
        let store = open(&dir);
        for n in [1, 50, 100] {
            let found = store.trace(&id(n));
            assert!(matches!(found, Err(QueryError::ReadFailed(_))), "{state}");
        }
    };
    let mut rows = good.clone();
    for entry in rows[offset..offset + length].chunks_exact_mut(8) {
        entry[..4].copy_from_slice(&100u32.to_le_bytes());
    }
    refused(rows, "row past the end");
    // The footer entry keeps its width.
    for (wrong, state) in [("792", "too short"), ("999", "past the file")] {
        let mut bytes = good.clone();
        let entry = format!("{offset}:{length}");
        let at = bytes
            .windows(entry.len())
            .rposition(|window| window == entry.as_bytes())
            .unwrap();
        let entry = format!("{offset}:{wrong}");
        bytes[at..at + entry.len()].copy_from_slice(entry.as_bytes());
        refused(bytes, state);
    }
    fs::write(&path, good).unwrap();
    assert!(open(&dir).trace(&id(1)).unwrap().is_some());
}

#[test]
fn a_replaced_day_file_is_probed_again() {
    let dir = temp_dir("traces_probe_again");
    let store = open(&dir);
    for n in 1..=3 {
        // More rows each time, which moves the index.
        let spans = (0..n * 100).map(|at| span(n, n * 1000 + at)).collect();
        store.append(spans).unwrap();
        store.compact().unwrap();
        for known in 1..=n {
            let spans = store.trace(&id(known)).unwrap().unwrap().spans.len();
            assert_eq!(spans as u64, known * 100, "{known} of {n}");
        }
    }
    store.drop_day(0).unwrap();
    store.append(vec![span(9, 9)]).unwrap();
    store.compact().unwrap();
    assert!(store.trace(&id(9)).unwrap().is_some());
    assert_eq!(store.trace(&id(1)).unwrap(), None);
}

#[test]
fn damage_that_panics_the_parquet_crate_fails_only_its_day() {
    let dir = temp_dir("traces_panic");
    let store = Arc::new(open(&dir));
    for day in [0, DAY] {
        for n in 1..=2 {
            store.append(vec![span(n, day + n)]).unwrap();
            store.flush().unwrap();
        }
    }
    let handle = ParquetTraceHandle::spawn(Arc::clone(&store), dir.0.clone(), || 0).unwrap();
    let (path, columns, _) = indexed(&dir);
    let good = fs::read(&path).unwrap();
    let panicked = (0..columns).any(|at| {
        let mut bytes = good.clone();
        bytes[at] = 0xff;
        fs::write(&path, bytes).unwrap();
        let found = wait(handle.search_traces(everything(), 10, None));
        found.is_err_and(|err| format!("{err:?}").contains("a read panicked"))
    });
    assert!(panicked, "no byte panics the crate, so nothing is tested");

    let failed = store.merge_segments(2).unwrap_err();
    assert!(failed.to_string().contains("a read panicked"), "{failed}");
    assert!(dir.0.join("traces/1970-01-02.parquet").exists());
    let next_day = TraceQuery {
        start_unix_nano: DAY,
        ..everything()
    };
    wait(async {
        handle.append(vec![span(3, DAY + 3)]).await.unwrap();
        handle.drop_day(0).await.unwrap();
        let page = handle.search_traces(next_day, 10, None).await.unwrap();
        assert_eq!(page.traces.len(), 3);
    });
}

#[test]
fn more_rows_than_the_index_can_number_are_an_error() {
    assert!(index::entry(b"id", u32::MAX as usize).is_ok());
    assert!(matches!(
        index::entry(b"id", u32::MAX as usize + 1),
        Err(Error::Corrupt(Signal::Traces, _))
    ));
}

#[test]
fn a_read_keeps_its_files_over_a_merge_and_a_drop() {
    let dir = temp_dir("traces_snapshot");
    let store = open(&dir);
    layered(&store);
    let expected = store.trace(&id(1)).unwrap();
    let page = store.search_traces(&everything(), 50, None).unwrap();
    for search in [false, true] {
        let dropped = Cell::new(false);
        // Runs after the snapshot, before any file is read.
        let cancelled = || {
            if !dropped.replace(true) {
                store.compact().unwrap();
                store.drop_day(0).unwrap();
                store.drop_day(1).unwrap();
            }
            false
        };
        if search {
            let found = read::search(&store, &everything(), 50, None, &cancelled);
            assert_eq!(found.unwrap(), page);
        } else {
            let found = read::lookup(&store, &id(1), &cancelled);
            assert_eq!(found.unwrap(), expected);
        }
        assert!(dropped.get());
        assert_eq!(store.trace(&id(1)).unwrap(), None);
        layered(&store);
    }
}

#[test]
fn a_read_past_its_deadline_times_out_and_a_cancelled_one_stops() {
    let dir = temp_dir("traces_deadline");
    let store = open(&dir);
    store
        .append((1..=5000).map(|n| span(1, n)).collect())
        .unwrap();
    store.flush().unwrap();
    let checks = Cell::new(0);
    // Late enough to be inside the summary of the trace.
    let after = |limit| {
        checks.set(0);
        let checks = &checks;
        move || {
            checks.set(checks.get() + 1);
            checks.get() > limit
        }
    };
    for limit in [0, 3, 20] {
        let found = read::lookup(&store, &id(1), &after(limit)).unwrap();
        assert!(found.is_none() && checks.get() == limit + 1, "{limit}");
        let page = read::search(&store, &everything(), 10, None, &after(limit)).unwrap();
        assert!(page.traces.is_empty() && page.next.is_none(), "{limit}");
        assert_eq!(checks.get(), limit + 1);
    }
    store.inner.lock().unwrap().deadline = Duration::ZERO;
    let searched = store.search_traces(&everything(), 1, None);
    assert!(matches!(searched, Err(QueryError::TimedOut)));
    assert!(matches!(store.trace(&id(1)), Err(QueryError::TimedOut)));
}

#[test]
fn a_merge_reads_its_inputs_a_chunk_at_a_time() {
    let dir = temp_dir("traces_chunks");
    let store = open(&dir);
    for layer in 0..2 {
        let batch = (0..3000).map(|n| span(n, n * 2 + layer)).collect();
        store.append(batch).unwrap();
        store.flush().unwrap();
    }
    LARGEST_READ.set(0);
    store.compact().unwrap();
    assert_eq!(LARGEST_READ.get(), CHUNK_ROWS);
    for n in [0, 1500, 2999] {
        assert_eq!(names(store.trace(&id(n)).unwrap()).len(), 2);
    }
}

#[test]
fn a_file_with_other_columns_fails_the_reads() {
    let dir = temp_dir("traces_schema");
    let store = open(&dir);
    store.append(vec![span(1, 1)]).unwrap();
    store.flush().unwrap();
    let schema = "message spans { REQUIRED INT32 start; REQUIRED INT32 seq; }";
    let schema = parquet::schema::parser::parse_message_type(schema).unwrap();
    let path = dir.0.join("traces/1970-01-01.0.seg.parquet");
    assert!(path.exists());
    let file = fs::File::create(&path).unwrap();
    parquet::file::writer::SerializedFileWriter::new(file, schema.into(), Arc::default())
        .unwrap()
        .close()
        .unwrap();
    assert!(store.search_traces(&everything(), 10, None).is_err());
    assert!(store.trace(&id(1)).is_err());
}

#[test]
fn the_handle_is_a_trace_store() {
    let dir = temp_dir("traces_handle");
    let store = Arc::new(open(&dir));
    let handle = ParquetTraceHandle::spawn(Arc::clone(&store), dir.0.clone(), || 0).unwrap();
    wait(async {
        TraceStore::append(&handle, vec![span(1, 1)]).await.unwrap();
        let page = handle.search_traces(everything(), 10, None).await.unwrap();
        assert_eq!(page.traces[0].trace_id, id(1));
        let trace = handle.trace(id(1)).await.unwrap().unwrap();
        assert_eq!(trace.spans, [span(1, 1)]);
        assert_eq!(handle.stored_days().await.unwrap()[0].day, 0);
    });
}

fn convert(
    store: &ParquetTraceStore,
    batches: &[Vec<Span>],
) -> Result<Conversion, ConvertError<Infallible>> {
    let rows = batches.concat().len() as u64;
    store.convert_day(0, day_of(rows), batches.iter().cloned().map(Ok))
}

/// A day file, a segment and a live WAL.
fn mixed(dir: &TempDir) -> ParquetTraceStore {
    let store = open(dir);
    store.append(vec![span(1, 1), span(2, 5)]).unwrap();
    store.compact().unwrap();
    store.append(vec![span(3, 5), span(4, 5)]).unwrap();
    store.flush().unwrap();
    store.append(vec![span(5, 9)]).unwrap();
    store
}

/// `(start, sequence, trace)` of every trace.
fn positions(store: &ParquetTraceStore, limit: usize) -> Vec<(u64, u64, Vec<u8>)> {
    let found = paged(store, &everything(), limit, |_| {});
    let found = found.into_iter();
    found
        .map(|(id, at)| (at.time_unix_nano, at.sequence, id))
        .collect()
}

#[test]
fn a_converted_day_is_numbered_after_the_spans_it_holds() {
    let dir = temp_dir("traces_convert_numbers");
    let store = mixed(&dir);
    store.inner.lock().unwrap().flush_bytes = 1;
    let exported = [
        vec![span(11, 1), span(12, 5), span(13, 5)],
        vec![span(14, 5), span(15, 7)],
    ];
    MOST_OPEN.set(0);
    assert_eq!(convert(&store, &exported).unwrap(), Conversion::Converted);
    // One temporary segment, and the day file, segment or flush that overlaps it.
    let open_at_once = MOST_OPEN.get();
    let expected = [
        (9, 5, 5),
        (7, 10, 15),
        (5, 9, 14),
        (5, 8, 13),
        (5, 7, 12),
        (5, 4, 4),
        (5, 3, 3),
        (5, 2, 2),
        (1, 6, 11),
        (1, 1, 1),
    ]
    .map(|(start, sequence, trace)| (start, sequence, id(trace)));
    for limit in [1, 2, 3, 1000] {
        assert_eq!(positions(&store, limit), expected, "{limit}");
    }
    assert_eq!(open_at_once, 2);
    for converted in exported.concat() {
        let trace = store.trace(&converted.trace_id).unwrap().unwrap();
        assert_eq!(trace.spans, [converted]);
    }
    let sequence = |store: &ParquetTraceStore, trace| {
        let found = positions(store, 1000);
        found.into_iter().find(|row| row.2 == id(trace)).unwrap().1
    };
    store.append(vec![span(21, 5)]).unwrap();
    assert_eq!(sequence(&store, 21), 11);
    drop(store);
    let store = open(&dir);
    store.append(vec![span(22, 5)]).unwrap();
    assert_eq!(sequence(&store, 22), 12);
}

#[test]
fn converted_spans_have_no_batch_key() {
    let dir = temp_dir("traces_convert_no_key");
    let store = open(&dir);
    let batch = vec![span(1, 1), span(2, 2)];
    convert(&store, std::slice::from_ref(&batch)).unwrap();
    store.append(batch).unwrap();
    let spans = |store: &ParquetTraceStore| [1, 2].map(|n| names(store.trace(&id(n)).unwrap()));
    let twice = [["1", "1"], ["2", "2"]];
    assert_eq!(spans(&store), twice);
    drop(store);
    assert_eq!(spans(&open(&dir)), twice, "reopened");
}

#[test]
fn the_key_of_a_wal_record_keeps_its_bytes() {
    let keyed = |key| Record {
        key,
        ..Record::default()
    };
    let bytes = [9, 8, 7, 6, 5, 4, 3, 2, 1];
    let record = keyed(Some(0x0102_0304_0506_0708));
    assert_eq!(record.encode_to_vec(), bytes);
    assert_eq!(Record::decode(bytes.as_slice()).unwrap(), record);
    assert_eq!(keyed(Some(0)).encode_to_vec(), [9, 0, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(Record::decode([0u8; 0].as_slice()).unwrap().key, None);
}

#[test]
fn a_converted_trace_day_is_not_converted_again() {
    let dir = temp_dir("traces_convert_again");
    let again = |store: &ParquetTraceStore, stage: &str| {
        let unread = std::iter::from_fn(|| -> Option<Result<Vec<Span>, Infallible>> {
            panic!("the source was read")
        });
        let result = store.convert_day(0, day_of(3), unread).unwrap();
        assert_eq!(result, Conversion::AlreadyConverted, "{stage}");
    };
    let store = open(&dir);
    let batch = vec![span(1, 1), span(1, 2), span(1, 3)];
    assert_eq!(convert(&store, &[batch]).unwrap(), Conversion::Converted);
    again(&store, "at once");
    for start in [4, 5] {
        store.append(vec![span(1, start)]).unwrap();
        store.flush().unwrap();
    }
    assert_eq!(store.merge_segments(2).unwrap(), 1);
    store.compact().unwrap();
    drop(store);
    let store = open(&dir);
    again(&store, "at the end");
    let mut files: Vec<_> = fs::read_dir(dir.0.join("traces"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    files.sort();
    assert_eq!(files, ["1970-01-01.parquet", "lock"]);
    assert_eq!(
        names(store.trace(&id(1)).unwrap()),
        ["1", "2", "3", "4", "5"]
    );
    let result = store.convert_day(0, day_of(4), std::iter::empty::<Result<_, Infallible>>());
    assert!(
        matches!(
            result,
            Err(ConvertError::Changed {
                found: 4,
                recorded: 3
            })
        ),
        "{result:?}"
    );
}
