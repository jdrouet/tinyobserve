# Parquet storage for traces

The `parquet` engine of ADR 0060 and ADR 0062 also stores spans. It sits behind the `TraceStore` and `PartitionStore` ports, in the adapter crate `telemetry-parquet`, and matches traces as the SQLite adapter does.

## Decision

1. **Same files.** The `traces` directory holds the write-ahead logs, segments and day file of each UTC day, partitioned as in ADR 0006, with the file lifecycle of ADR 0060.
2. **One row per span.** Rows are sorted by start time, then by a sequence number that the store gives each span of a day at append. The sequence number is the cursor, and flush and merge keep it.
3. **A trace index in each file.** A lookup has no time, so it probes every kept day. Each file holds 8 bytes per span, a hash of the trace ID and the row number, sorted by hash. A read verifies the trace ID of each row the index names, because hashes collide.
4. **Summaries over every day.** The summary of a trace found by a search reads its spans in every file and in the buffer.
5. **Duplicates as in ADR 0016.** A day part of a Batch has a key over its rows. Every span has a start time, so there are no receipts.
6. **Budgets.** A search examines at most 256 MiB of column data and trace indexes. A lookup returns at most 10000 spans and 2 MiB, as the SQLite adapter does. Every read has a 10 s deadline, which starts after its first wait for the writes in progress.
7. **A config key.** `storage.traces` is `"sqlite"`, the default, or `"parquet"`, with the rules of ADR 0061 and independent of the other keys.
8. **Spans converted from SQLite (ADR 0061)** get the sequence numbers after those the day holds, in SQLite's order of start time and arrival. They carry no Batch key, since a page read from SQLite is not a Batch, so the key of a record is optional. A day file without the start time index (ADR 0006) is read through an order built in memory, about 20 bytes per span.

## Consequences

- The cost of a lookup grows with the number of kept files, and so does that of each trace a search considers. A file with a damaged index can fail any lookup, and any search that finds a candidate.
- A search that reaches its budget answers a partial page with a cursor.
- The Batch keys of every stored day stay in memory.
- Each merge rebuilds the index of its file, and holds 8 bytes per span in memory to do it.
- As for metrics, a write waits while a segment is written, and a file with a damaged footer stops the start.
- In a day with spans from both engines, at the same nanosecond the converted spans are listed as the newer ones.

## Considered Options

- **Rows grouped by trace**: rejected. It saves 0.5% of the size on the synthetic day, and makes the newest-first read harder.
- **Bloom filters**: rejected. They say which file holds a trace, not which row.
- **A stored summary per trace**: rejected. A late span, or a second file with spans of the trace, makes it wrong.
- **Read a day file without the start time index in arrival order**: the temporary segments then overlap in time, and the merge holds a part of each. A shuffled day of 40,000 spans of 16 KB took about 700 MB of memory, against less than 50 MB.
- **Sort such a file for each page**: the time grows with the square of the day.
