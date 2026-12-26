# Identical log records with no time that arrive within 60 seconds are stored once

Amended by ADR 0062: the `parquet` engine keeps receipts in its write-ahead logs and footers, and forgets those more than 10 minutes older than the newest one of their day.

Issue #154. OTLP carries no request identity. Ingest gave a log record with neither `time` nor `observed_time` the receipt time, so its content key (ADR 0016) differed on every retry and a retry stored it twice.

Identical log records with no time that arrive within 60 seconds of each other are the same delivery and are stored once.

1. **Ingest keeps the time at 0.** It checks a record with no time against the retention window at its receipt time, and passes the receipt time to the log store.
2. **The store writes it at its receipt time.** The record goes in the day file of its receipt time, with the receipt time as its time.
3. **A key without the time.** Its key is the ADR 0016 content key of its row with the time left out.
4. **A `receipts` table in every logs day file.** It is `receipts(key INTEGER NOT NULL, received INTEGER NOT NULL, PRIMARY KEY(key, received)) STRICT` and keeps every accepted receipt. It is written in the same transaction as the rows.
5. **A match skips the record.** A record whose key has a receipt within 60 seconds either side of its receipt time, in its receipt day file or the neighbouring one, is not stored again and adds no receipt.
6. **The Batch key still covers it.** The record joins its day's Batch key in its position and without its time, so timed rows are deduplicated exactly as before.
7. **A day part of only such records writes no Batch key.**

Consequences:

- The unit of collapse is the record, also within one Batch.
- Out-of-order and cross-midnight deliveries are covered.
- A retry later than 60 seconds stores those records again.
- An exact retry whose records with no time move to the next UTC day changes the key of the timed part, so its timed rows are stored again. This is rare, and better than before, when every such retry duplicated them.
- Metric points and Spans with no time keep the ceiling described in ADR 0016.
- The table is additive. An older day file gains it on its next write, a neighbour file without it counts as no match, and readers and older binaries ignore it. Retention removes it with its day file.
- Batch keys of Batches with only timed records are byte-identical to before.

## Considered Options

- **A 300 s window**: rejected. The fixed 60 s was chosen.
- **One key per day with no window**: rejected. Identical records sent hours apart are separate events.
- **A configurable window**: rejected. The fixed 60 s was chosen.
- **An in-memory map**: rejected. It is lost on the restart of ADR 0010.
- **Spotting a missing time by `time == receipt time`**: rejected. It can drop a real event.
- **One receipt per key, overwritten**: rejected. It loses history when requests reach the writer out of order.
- **Leaving these records out of the timed Batch key**: rejected. It changes the identity of timed rows.
