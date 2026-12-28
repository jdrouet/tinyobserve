# Spans are partitioned by the UTC day of their start time

A Span goes into the traces day file of the UTC day its start time falls in. Each file has a `spans` table with one row per Span and two indexes, on `trace_id` and on `start_time`. Attributes are stored but not indexed, because they have high cardinality (`client.address` is one example) and an index would grow with every distinct value and slow every write. Resource attributes are repeated in each row, as they are for logs, so a day file stands alone. Events and links are blobs in the OTLP layout, empty when the Span has none. The `parquet` engine partitions spans the same way, and finds a trace through an index in each of its files (ADR 0064).

## The start time index

A trace search filters Spans on `start_time` and orders them by `start_time DESC, rowid DESC`. With only the `trace_id` index, each page scanned and sorted a whole day, and on a busy host the search timed out (issue #619).

1. **The index.** A traces day file has `spans_start_time ON spans(start_time)`. Each index entry already holds the rowid, so equal start times need no extra column.
2. **Writer.** The writer adds the index when it opens a file: a new file, today's file, and an older file that receives a late Span. A file that is never written again is not modified.
3. **The index is an optimisation.** A failure to build it is logged as `Start time index failed for traces day file {day}: {err}`. It never fails a write and does not count towards the write failures of ADR 0010. The next open of that file tries again.
4. **One upper bound.** The search bounds `start_time` from above once, by the cursor or else by the end of the range. With two upper bounds, SQLite can seek from the wrong one and walk the rest of the day.

Consequences:

- A Trace whose spans start on different UTC days is split across day files. A single span that crosses midnight stays in one file. Reading it is one indexed lookup per day file.
- The days of a Trace are not known in advance, so a read must look in every day file that exists.
- Retention and the disk cap need no extra step, and no state is shared between files.
- Once an older day is deleted, part of a Trace can be left. Reads of a Trace, and any later feature built on them, must tolerate a missing parent Span.
- A trace search filtered by Span attribute decodes the attributes of each Span it examines. The search budget bounds that work, not an index.
- The first trace write to a file without the start time index waits while the index is built, which reads every Span in it.
- `ensure_open` holds the `files` lock during the build. Reads of every Signal take that lock too, so all reads wait while today's file is indexed. A read that waits past the API search timeout answers 503. A log Monitor evaluation can fail once, and runs again at its next tick.
- Writes of every Signal wait on the single writer thread. When its queue is full, further Batches get 503 with `Retry-After: 1`. Waiting is not a write failure.
- A queued Batch still commits when its collector has given up on it, and a retried Batch is stored once (ADR 0016). A Span with neither a start nor an end time gets the receipt time, which changes the key of its whole day part of the Batch. A retry of that part, including its other Spans, is therefore stored twice.
- A process killed during the build leaves the file without the index, and the next open tries again. If the build keeps failing, each open of the file repeats the attempt.
- Every Span insert also updates the index. On oracle2, with a day of 532,800 Spans, ingest throughput was 2.0% lower in the one pair of runs without disk noise, and CPU time was about 4% higher. The day file grew from 293.4 MB to 303.3 MB (3.4%).
- In the same store, the median search of the last 15 minutes went from 4.8 s to 25 ms cold, and from 6.9 s to 12 ms warm.
- A search that reaches a day file without the start time index still scans and sorts it, and can time out until Retention deletes that file.
- Lookups by trace ID use `spans_trace_id`.
- Not breaking: operators do nothing. Older binaries can read and write an upgraded file, and SQLite maintains the index for them. Their search may use it, with the slower seek from two upper bounds.

## Considered Options

- **Partition by the first Span seen for each Trace**: rejected. It needs state kept across Batches.
- **A global trace index database**: rejected. A commit that spans it and the day files is not atomic, and it needs garbage collection.
- **Indexing Span attributes**: rejected. The index grows with each distinct value and costs writes.
- **Indexing every retained day at startup**: rejected. The first start would read every trace file, about 250 to 550 MB each on the host of #619, before accepting requests.
- **Indexing new days only**: rejected. Searches would keep timing out until the next UTC midnight.
- **The index statement inside the traces schema**: rejected. A failure would fail the write.
- **`INDEXED BY`**: rejected. The query would fail on a file without the index.
- **Building the index on read**: rejected. Readers open files read-only.
