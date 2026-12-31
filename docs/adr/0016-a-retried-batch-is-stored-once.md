# A retried Batch is stored once, by a content key kept in each day file

A Batch that spans several UTC days commits one day file at a time, and a collector retries a Batch after a failure or a lost 200. Each day file therefore records which parts of a Batch it already holds, in the same transaction as the rows, so a retry stores each row once. This covers logs, metrics and traces, which share one write path in the SQLite adapter. Reads are untouched.

1. **A `batches` table in every day file.** It is `batches(key INTEGER PRIMARY KEY) STRICT`, created when a day file is opened for writing. An older day file gets the table on its next write.
2. **A content key per day file.** For the rows a Batch puts in one day file, the writer folds every bound parameter into an FNV-1a 64 hash: the statement index, the parameter count, then for each parameter a type tag and its value, with text and blobs prefixed by their length. The statement index and tag make a NULL, an empty blob and an empty text hash differently, and the length prefix keeps two splits of the same bytes apart.
3. **Rows and key commit together.** After the rows, the writer runs `INSERT OR IGNORE INTO batches(key)` in the same transaction. If the key was already there, the transaction is rolled back and the day file is left as it was. Otherwise it commits.
4. **A retry skips what is committed.** After a failure part way through a multi-day Batch, the retry finds its key in the days that committed and rolls those back, then stores the days that did not.
5. **Parquet.** The `parquet` engine keeps the same rule with its own storage: metric points keep the Batch keys of a day in its write-ahead logs and file footers (ADR 0060), and so do log records (ADR 0062) and spans (ADR 0064).

## Log records with no time

OTLP carries no request identity. Ingest gave a log record with neither `time` nor `observed_time` the receipt time, so its content key differed on every retry and a retry stored it twice (issue #154). Identical log records with no time that arrive within 60 seconds of each other are now the same delivery and are stored once.

1. **Ingest keeps the time at 0.** It checks a record with no time against the retention window at its receipt time, and passes the receipt time to the log store.
2. **The store writes it at its receipt time.** The record goes in the day file of its receipt time, with the receipt time as its time.
3. **A key without the time.** Its key is the content key of its row with the time left out.
4. **A `receipts` table in every logs day file.** It is `receipts(key INTEGER NOT NULL, received INTEGER NOT NULL, PRIMARY KEY(key, received)) STRICT` and keeps every accepted receipt. It is written in the same transaction as the rows. The `parquet` engine keeps receipts in its write-ahead logs and footers, and forgets those more than 10 minutes older than the newest one of their day (ADR 0062).
5. **A match skips the record.** A record whose key has a receipt within 60 seconds either side of its receipt time, in its receipt day file or the neighbouring one, is not stored again and adds no receipt.
6. **The Batch key still covers it.** The record joins its day's Batch key in its position and without its time, so timed rows are deduplicated as if it had no such rule.
7. **A day part of only such records writes no Batch key.**

Consequences:

- The key depends on content only. Byte-identical rows sent again to the same day file are dropped, in a single-day Batch too and from a different client. Rows that differ in time, observed time, body, attributes or resource are kept.
- A metric point or a span with no time gets the receipt time in Ingest. That time differs on every request, so a retry of such a point or span is stored twice. This is a known ceiling.
- For log records with no time, the unit of collapse is the record, also within one Batch. Out-of-order and cross-midnight deliveries are covered. A retry later than 60 seconds stores those records again.
- An exact retry whose records with no time move to the next UTC day changes the key of the timed part, so its timed rows are stored again. This is rare.
- Batch keys of Batches with only timed records do not depend on the rule for records with no time.
- Two different Batch parts with the same 64-bit key lose the second one without an error. We accept that at 64 bits, as ADR 0005 does for a Series id.
- The `batches` table stays small. Retention deletes whole files (ADR 0011), and a file holds one 8-byte key per Batch part. It also removes the receipts with their day file.
- Both tables are additive. An older day file gains them on its next write, a neighbour file without receipts counts as no match, and queries and older binaries ignore them. `convert` reads the Batch keys and the receipts to recognise a converted day (ADR 0061).
- A retry redoes the insert work and then rolls it back. The cost is bounded by the size cap of a Batch.
- WAL with `synchronous=FULL` makes the rows and the key atomic in one file. It cannot tell that two requests are the same Batch. Only the content key does.

## Considered Options

- **`ATTACH` all day files and commit them in one transaction**: rejected. In WAL mode, a transaction over attached files is atomic per file, not across files. `SQLITE_MAX_ATTACHED` is 10 by default, so a Batch over more than 10 days could not be written.
- **A key taken from the request body**: rejected. It changes the storage port, and it merges two senders that send the same body without timestamps.
- **One key for the whole Batch**: rejected. It needs a pass over the Batch before any write, and rows with a receipt time defeat it for every day.
- **A 300 s window, or a configurable window, for records with no time**: rejected. The fixed 60 s was chosen.
- **One key per day with no window**: rejected. Identical records sent hours apart are separate events.
- **An in-memory map of receipts**: rejected. It is lost on the restart of ADR 0010.
- **Spotting a missing time by `time == receipt time`**: rejected. It can drop a real event.
- **One receipt per key, overwritten**: rejected. It loses history when requests reach the writer out of order.
- **Leaving records with no time out of the timed Batch key**: rejected. It changes the identity of timed rows.
