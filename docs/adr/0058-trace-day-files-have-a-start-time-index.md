# Trace day files have a start time index

Issue #619. A trace search filters Spans on `start_time` and orders them by `start_time DESC, rowid DESC`. A traces day file indexed only `trace_id`, so each page scanned and sorted a whole day, and on a busy host the search timed out.

## Decision

1. **A second index.** A traces day file gets `spans_start_time ON spans(start_time)`. Each index entry already holds the rowid, so equal start times need no extra column.
2. **Writer.** The writer adds the index when it opens a file: a new file, today's file, and an older file that receives a late Span. A file that is never written again is not modified.
3. **The index is an optimisation.** A failure to build it is logged as `Start time index failed for traces day file {day}: {err}`. It never fails a write and does not count towards the write failures of ADR 0010. The next open of that file tries again.
4. **One upper bound.** The search bounds `start_time` from above once, by the cursor or else by the end of the range. With two upper bounds, SQLite can seek from the wrong one and walk the rest of the day.

## Consequences

- The first trace write to a file without the index waits while the index is built, which reads every Span in it.
- `ensure_open` holds the `files` lock during the build. Reads of every Signal take that lock too, so all reads wait while today's file is indexed. A read that waits past the API search timeout answers 503. A log Monitor evaluation can fail once, and runs again at its next tick.
- Writes of every Signal wait on the single writer thread. When its queue is full, further Batches get 503 with `Retry-After: 1`. Waiting is not a write failure.
- A queued Batch still commits when its collector has given up on it, and a retried Batch is stored once (ADR 0016). A Span with neither a start nor an end time gets the receipt time, which changes the key of its whole day part of the Batch. A retry of that part, including its other Spans, is therefore stored twice, as before this change.
- A process killed during the build leaves the file without the index, and the next open tries again.
- Every Span insert also updates the index. On oracle2, with a day of 532,800 Spans, ingest throughput was 2.0% lower in the one pair of runs without disk noise, and CPU time was about 4% higher. The day file grew from 293.4 MB to 303.3 MB (3.4%).
- In the same store, the median search of the last 15 minutes went from 4.8 s to 25 ms cold, and from 6.9 s to 12 ms warm.
- A search that reaches a day file without the index still scans and sorts it, and can time out until Retention deletes that file.
- If the build keeps failing, each open of the file repeats the attempt.
- Lookups by trace ID still use `spans_trace_id`.
- Not breaking: operators do nothing. Older binaries can read and write an upgraded file, and SQLite maintains the index for them. Their search may use it, with the slower seek from two upper bounds.

## Considered Options

- **Index every retained day at startup**: rejected. The first start would read every trace file, about 250 to 550 MB each on the host of #619, before accepting requests.
- **Index new days only**: rejected. Searches would keep timing out until the next UTC midnight.
- **The statement inside the traces schema**: rejected. A failure would fail the write.
- **`INDEXED BY`**: rejected. The query would fail on a file without the index.
- **Building the index on read**: rejected. Readers open files read-only.
