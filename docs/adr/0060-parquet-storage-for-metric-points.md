# Parquet storage for metric points

A second engine for metric points, next to the SQLite day files, to gain ingest and query performance. It is built from the `parquet` crate alone and sits behind the `MetricStore` and `PartitionStore` ports, in the adapter crate `telemetry-parquet`.

## Decision

1. **Files of a day.** In the `metrics` directory, a UTC day has write-ahead logs `D.N.wal`, segments `D.N.seg.parquet` and a day file `D.parquet`. The process holds an exclusive lock on the file `lock` there, so a second process cannot open the store, or delete a day of it. The tinyobserve binary also locks the data directory (ADR 0011).
2. **A Batch is durable in the log before its 200.** The writer appends one checksummed record per day of the Batch to the log and syncs it. The record holds the rows, their new Series and a hash of the rows as the Batch key, so an exact retry is not stored again. It also keeps the points in a buffer.
3. **Flush.** When the buffers of all days reach 16 MiB, the writer writes the largest day to a segment, ordered by Series and time, and removes its log.
4. **Merge.** A merger thread merges the newest files of a day once they hold 4 segments. It starts from the newest file and goes back as long as the next one is at most 1.25 times as large as those after it together. When that reaches every file of the day, the result is `D.parquet`. Otherwise it is a larger segment, which takes the number of the newest one it holds and records the lowest one. A row is so rewritten a logarithmic number of times in a day, not once per merge. For logs and spans, a merge opens a file only when its rows are next, so its memory follows the files that overlap in time, not their number.
5. **Compaction.** Once per UTC day, from 01:00 UTC, the merger writes what is buffered for the days before today and merges them. A start after 01:00 does it at the first flush or minute. It does not run before the merger takes commands, or right after a deletion, so that the deletions of a start on a full disk go first.
6. **A replaced file is removed last.** A new file is written under a `.tmp` name, synced, renamed and named durably before the files it replaces are removed. `D.parquet` records the last segment number it holds, and a merged segment the first. Opening the store removes `.tmp` files, segments and logs that a day file or another segment already holds, and changes no other file.
   A day converted from SQLite (ADR 0061) is written the same way: temporary segments of the SQLite rows are merged with the files the day already has into `D.parquet`, which also records the number of SQLite rows, their oldest and newest time, and a digest of their Batch keys and, for logs, of the receipts of records with no time (ADR 0016). The rename commits the rows and the record together, and every later merge keeps the record.
7. **The first failed write ends the process.** The thread that wrote answers its caller with an error and stops, and the process exits (ADR 0010). That holds for the writer, and for a flush, a merge commit or a deletion of the merger. A merge that fails before its commit changes nothing: it is logged and tried again, and the other days are still merged. After a restart, the store is read again from the disk. The SQLite writer's allowance of 6 failures does not apply.
8. **A record that may not be durable is cut off.** When writing or syncing a record fails, the writer cuts the log back to its previous length. If cutting fails too, the record can stay: a restart then reads it, answers the retry of its Batch as a duplicate, and a power loss could still lose it. Reading a log stops at the first record that is torn or damaged and cuts the file there, with a line that gives the file and the number of bytes. A damaged record in the middle of a log therefore loses the records after it too.
9. **Reads.** A reader thread serves queries, with the queue bounds of the SQLite adapter. A query, a names listing and a tags listing each have a 10 s deadline for the whole call. They copy the buffered points under the store lock and read the files without it. The `parquet` crate panics on some damaged files. Such a panic fails the query, or the merge as in point 7, and the thread goes on: a restart would meet the same file again.
10. **Deletion.** The merger deletes a day, so that no merge writes it back. Logs and segments go first and `D.parquet` last. A failed deletion on the running store refuses later writes, so no Batch goes to a removed log.

## Consequences

- A write waits while a segment is written, and a query waits for it too. A query holds up writes while it copies the buffer.
- The number of files of a day grows with the logarithm of its data, and a read opens each of them in its range.
- Segments and day files are not changed in place. A late point of an old day goes to a new segment, which the next merge or compaction takes in.
- A crash loses no acknowledged Batch.
- 0.14.1 and older read a merged segment, but not which ones it replaces. If a merge was cut by a crash, start this version once before going back to an older one, or the older one reads the rows of the leftover segments twice.
- A version without `convert` ignores the record of a converted day, and drops it if it merges that day again.
- Opening the store reads the footer and Batch keys of every Parquet file, and every log. A file that cannot be read so stops tinyobserve from starting, with the `parquet` engine selected, until an operator moves it away. A log is cut instead. Corruption elsewhere in a Parquet file is found later: it fails the queries and merges of that day.
- Sending the same rows with a receipt time again stores them twice, as with SQLite (ADR 0016).

## Considered Options

- **Merge every segment into `D.parquet` each time**: rejected. The bytes written in a day grow with the square of its data. For a synthetic day of metrics, merges took almost twice as long, and the process a third more CPU time.
- **Merge segments with each other, and into `D.parquet` only at the daily compaction**: rejected. A read of today would open more files as the day goes on.
- **DataFusion or Arrow on top of Parquet**: rejected. It adds dependencies and memory that a 1 GB host does not have (ADR 0001).
- **Build Parquet files from the SQLite day files each night**: rejected. Ingest would stay that of SQLite.
- **Keep running after a failed write**: rejected. After a failed sync, the process cannot know what is on the disk.
