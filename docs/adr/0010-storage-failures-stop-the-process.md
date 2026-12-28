# A storage thread that stops ends the process, and systemd restarts it

A Batch is acknowledged with 200 only after its transaction is committed. When storage fails, tinyobserve refuses the Batch and, if a storage thread dies, exits so that the service manager brings it back with fresh threads.

1. **Durable before acknowledged.** With the SQLite engine, each day file uses WAL and `synchronous=FULL`. The `storage-writer` thread commits a Batch and only then answers the request. Its queue holds `QUEUE_DEPTH` (4) jobs. A full queue or a stopped writer is `StorageUnavailable`, and a failed write is `WriteFailed`. Both reply 503 with OTLP code 14 and `Retry-After: 1`, so the collector retries from its sending queue.
2. **The writer stops** on a panic, or after `MAX_WRITE_FAILURES` (6) failed ingest writes in a row. One executing job and 4 queued ones can fail from a single transient fault, so the limit sits above that. A successful ingest write resets the count, and so does a successful self-metric write (ADR 0014). Retention and disk cap jobs neither count nor reset it.
3. **The reader stops** only on a panic. The `storage-reader` thread has no failure counter.
4. **Exit.** `run` watches both threads next to the servers, with the retention, disk cap, Alert evaluator, notification, self-metrics and reload tasks. When a thread stops, tinyobserve logs `error: storage writer stopped`, `error: storage reader stopped` or `error: storage merger stopped`. When one of the tasks stops unexpectedly, it logs `error: <task> task stopped`, where the task is `retention`, `disk cap`, `evaluator`, `notification`, `self-metrics` or `reload` (#431). In every case it exits with status 1, so ingest never keeps accepting data with no cap enforced. Once tinyobserve is serving, every exit with status 1 waits at most 5 seconds for blocking work, such as a reload stuck reading its config file.
5. **Restart.** The unit has `Restart=on-failure` and `RestartSec=5s`. It must not become `on-abnormal`, which does not restart on exit status 1.
6. **Parquet.** The `parquet` engine has its own writer, reader and merger threads. Its writer stops at the first failed write, and a stopped merger also ends the process. Its reader answers a panic with an error and goes on (ADR 0060).

Consequences:

- If the process exits after a commit but before the 200 reaches the collector, the retry does not store the committed rows again (ADR 0016). The exception is a metric point or span stored with a receipt time, which a retry stores twice. A log record with no time is stored once when the retry arrives within 60 seconds.
- A Batch that spans several UTC days commits one day file at a time. A failure after the first commit leaves the earlier days committed, and the retry skips them (ADR 0016).
- A writer that hangs without dying is not detected. Neither is a retention or disk cap task that is stuck without dying.
- After startup, errors on `alerting.sqlite` do not stop the process. The evaluator and the Notification outbox log them and retry at the next interval. A failed read for `/api/alerts` is logged and answered with a 500. Failing to open the file at startup stops the process.

## Considered Options

- **Keep running and answer 503**: rejected. The process would keep refusing every Batch until someone restarted it.
- **`sd_notify` with `WatchdogSec`**: rejected. It needs `Type=notify`, a notify client and ping jobs through the writer queue. It would only add detection of a hung but live writer.
