# An ingest writer-queue-full 503 counts as refused

Issues #628 and #615. At 16 Batches per second on oracle2, the day-size ingest ramp got 503 "writer is not available" from tinyobserve. ADR 0048 point 4 classes it `unexpected`, so the abort threshold ended the run and no result was written.

## Decision

1. **An ingest 503 "writer is not available" is `refused`.** A live process sends it when the writer queue is full, because the storage adapter's `try_send` fails on a full queue. After the writer stops, it sends it only until the process exits (ADR 0010). It is the same kind of signal as "too many requests in flight": the server is at its limit.
2. **Only an ingest counts.** A query 503 with that body stays `unexpected`, because queries never get it.
3. **The other storage 503s stay `unexpected`.** These are the disk-cap 503, the "write failed" 503 and the query 503 "storage is not available".

The table row of ADR 0048 point 4 for `refused` becomes: 503 "too many requests in flight", or an ingest 503 "writer is not available".

## Consequences

- A ramp step with writer-queue 503s counts them as refused. The step is not sustained, and `limit_reached` can be true.
- A stopped writer still ends the process (ADR 0010), so this 503 cannot hide a dead writer.
- A writer that hangs without dying (ADR 0010) fills the queue, so it shows as refusals in every step from the hang on. Check such a limit against the server log.
- The disk-cap and "write failed" 503s still abort the run.

## Considered Options

- **Keep it `unexpected`**: rejected. The abort leaves no result at the rate where the limit shows.
- **Cap the ramp at 14 Batches per second**: rejected. It would likely find no limit.
- **Record the limit from the log of the aborted run**: rejected. A number without a result file is not a result.
