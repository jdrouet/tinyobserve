# Parquet storage for metric points

A second engine for metric points, next to the SQLite day files, to gain ingest and query performance. It is built from the `parquet` crate alone and sits behind the `MetricStore` and `PartitionStore` ports, in the adapter crate `telemetry-parquet`.

## Decision

1. **Files of a day.** In the `metrics` directory, a UTC day has write-ahead logs `D.N.wal`, segments `D.N.seg.parquet` and a day file `D.parquet`.
2. **A Batch is durable in the log before its 200.** The writer appends one checksummed record per day of the Batch to the log and syncs it. The record holds the rows, their new Series and a hash of the rows as the Batch key, so an exact retry is not stored again. It also keeps the points in a buffer.
3. **Flush.** When the buffers of all days reach 16 MiB, the writer writes the largest day to a segment, ordered by Series and time, and removes its log.
4. **Merge.** A merger thread merges the segments of a day into `D.parquet` when the day has 4 of them.
5. **Compaction.** Once per UTC day, from 01:00 UTC, the merger writes what is buffered for the days before today and merges them. A start after 01:00 does it at once.
6. **A replaced file is removed last.** A new file is written under a `.tmp` name, synced, renamed and named durably before the files it replaces are removed. `D.parquet` records the last segment number it holds. Opening the store removes `.tmp` files, segments and logs that a day file or segment already holds, and cuts a torn record at the end of a log.
7. **The first failed write ends the process.** The writer answers the request with an error, logs it and stops, and the process exits (ADR 0010). After a restart, the store is read again from the disk. The SQLite writer's allowance of 6 failures does not apply.
8. **A record that may not be durable is cut off.** When writing or syncing a record fails, the writer cuts the log back to its previous length. If cutting fails too, the record can stay: a restart then reads it, answers the retry of its Batch as a duplicate, and a power loss could still lose it.
9. **Reads.** A reader thread serves queries, with the queue bounds of the SQLite adapter. A query, a names listing and a tags listing each have a 10 s deadline for the whole call. They copy the buffered points under the store lock and read the files without it.
10. **Deletion.** The merger deletes a day, so that no merge writes it back. Logs and segments go first and `D.parquet` last. A failed deletion on the running store refuses later writes, so no Batch goes to a removed log.

## Consequences

- A write waits while a segment is written, and a query waits for it too. A query holds up writes while it copies the buffer.
- Segments and day files are not changed in place. A late point of an old day goes to a new segment, which the next merge or compaction takes in.
- A crash loses no acknowledged Batch. Opening the store reads every file footer and log, so with the `parquet` engine selected, one corrupt file of any day stops tinyobserve from starting until an operator moves it away.
- Sending the same rows with a receipt time again stores them twice, as with SQLite (ADR 0016).

## Considered Options

- **DataFusion or Arrow on top of Parquet**: rejected. It adds dependencies and memory that a 1 GB host does not have (ADR 0001).
- **Build Parquet files from the SQLite day files each night**: rejected. Ingest would stay that of SQLite.
- **Keep running after a failed write**: rejected. After a failed sync, the process cannot know what is on the disk.
