# Parquet storage for logs

The `parquet` engine of ADR 0060 also stores log records, to gain ingest performance and disk space. It sits behind the `LogStore` and `PartitionStore` ports, in the adapter crate `telemetry-parquet`, and matches records as the SQLite adapter does.

## Decision

1. **Same files as metrics.** The `logs` directory holds the write-ahead logs, segments and day file of each UTC day, with the lock, flush, merge, compaction, recovery, failed writes and deletion of ADR 0060.
2. **One column per field.** Rows are sorted by time, then by a sequence number that the store gives each record of a day at append. The sequence number is the cursor, and flush and merge keep it, so a cursor stays valid across them.
3. **Duplicates as in ADR 0016.** A day part of a Batch has a key over its rows, and a record with no time has a receipt. Both are in the record of the write-ahead log, then in the footers. Receipts more than 10 minutes older than the newest one of their day are forgotten.
4. **Newest first.** The files and the buffer of a day overlap in time, so a read takes the newest row among them. It reads only the columns that its filters use, and the others for the records it returns.
5. **Budgets.** A search page keeps at most 2 MiB of records. A search and a filter count examine at most 256 MiB of column data. Every read has a 10 s deadline, which starts after its first wait for the writes in progress.
6. **A config key.** `storage.logs` is `"sqlite"`, the default, or `"parquet"`, with the rules of ADR 0061 and independent of `storage.metrics`.
7. **Records converted from SQLite (ADR 0061)** get the sequence numbers after those the day holds, in SQLite's order of time and arrival. They carry no Batch key, since a page read from SQLite is not a Batch, and no receipts: SQLite's keys are another hash, and the window is 60 s.

## Consequences

- A clock that steps back by more than 10 minutes can find the receipt of a retried record gone, and store it twice.
- A search or a filter count that reaches its budget answers a partial result: a page with a cursor, or counts marked `partial`.
- The groups of a `count` are listed newest first.
- In a day with records from both engines, at the same nanosecond the converted records are listed as the newer ones.
- Each selected engine has its own buffers and threads. A read copies the buffered rows in its range. The Batch keys of every stored day stay in memory, and so do the receipts of its last 10 minutes, which only records with no time need: about 1 MB a day at 100 such records a second, before the overhead of the set.
- As for metrics, a write waits while a segment is written, and a file with a damaged footer stops the start.

## Considered Options

- **An inverted text index**: rejected. It costs disk space and ingest time, and it does not serve a substring search.
- **Bloom filters per block**: rejected. They prune whole words, and the search is a case-insensitive substring.
- **Rows of one file sorted by service**: rejected. It compresses better, but a newest-first read would have to read the whole file.
