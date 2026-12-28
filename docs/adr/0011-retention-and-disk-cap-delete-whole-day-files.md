# Retention and the disk cap delete whole UTC day files

Old data is deleted by age (Retention) and, when the disk is nearly full, by a disk cap. Both delete whole day files and never rows, which follows from ADR 0001. They apply to the telemetry day files only: `alerting.sqlite` is outside both (ADR 0007). The rules live in the telemetry domain (point 7), so they see the days of every storage engine.

1. **Retention.** `[telemetry]` sets `logs_retention_days` (7), `metrics_retention_days` (30) and `traces_retention_days` (7). Zero is refused at startup. One pass runs at startup before listening, then every hour. A day is deleted when its whole day is older than the cutoff. The day comes from the file name in UTC, never from the file time.
2. **Clock guard.** If a pass would delete every day file of a Signal, it deletes nothing and logs `retention refused`. Day files dated after today are ignored.
3. **Disk cap.** `disk_cap_percent` (80, from 1 to 99) is the share of the filesystem holding `storage.data_dir` that may be used, measured with `statvfs` like `df`. It is checked at startup before listening, then every 10 seconds. Above the cap, tinyobserve deletes the oldest UTC day across all signals, from every signal that has it, and measures again until usage is at or under the cap. It never deletes today or later days. It also keeps the newest stored day across all signals when that day is more than 1 day behind today, which points at a forward clock jump. It then deletes nothing and logs `disk cap refused`, once until something is deleted again. Right after UTC midnight the newest day is yesterday, so the cap can still delete it.
4. **The gate.** Ingest reads a cached gate and never calls `statvfs`. The gate starts closed. It closes before the first deletion and opens only after a measurement at or under the cap. A failed measurement keeps the previous state: an open gate stays open and a closed one stays closed. Counters that cannot describe a real filesystem, such as zero blocks, are a failed measurement. So a persistent `statvfs` failure keeps ingest refused after a start.
5. **When only today, or a newest stored day that is more than 1 day behind today, is left** and the disk is still above the cap, the gate stays closed. Ingest answers 503 with OTLP code 14 and `Retry-After: 10` before it reads or decodes the Batch body, and nothing is written. The check comes after the 401, 415 and 413 checks and before the in-flight limit, which would answer `Retry-After: 1`. The gate is checked again before the commit because it can close mid-request. Ingest resumes by itself on the first tick that measures under the cap.
6. **Deletion order.** The main file goes first, then its sidecar files, so a crash leaves at most orphan sidecars. Opening a day clears stale sidecars. One lock covers a search against the deletion of one day of one Signal. The `parquet` engine deletes on its merger thread, logs and segments first and the day file last (ADR 0060).
7. **The domain chooses the days.** `PartitionStore` has `stored_days(signal)`, which returns every stored day with whether its main file is present, and `drop_day(signal, day)`. A store applies no rule, and it returns future-dated days too. `Retention` and `DiskCap` apply the rules above. They log refusals and failures to stderr, and the disk cap also logs each day it deletes. A day of a Signal is the union of the days of both engines, and deleting it deletes it from both (ADR 0061). When one engine cannot list its days, the pass fails and the next one tries again, because the rules are wrong on a part of the days.
8. **One job per call.** In the SQLite adapter, each listing and each deletion is one job of the storage writer, under the files lock. A deletion closes the cached connections and lists the day's files again, so it removes what is there when it runs. The `parquet` engine lists days on its reader thread.

Consequences:

- Ingest can pass the cap by up to one 10 second tick.
- The writer runs other jobs, and readers take the lock, between two deletions of one pass. A search can see a pass partly done: a day gone from one Signal and not yet from another, or an older day gone and the next expired one not yet. It never sees half of one day file.
- A write can reach a day after it was listed and before it is dropped, and is then deleted with the day. The day was already chosen as expired or oldest.
- A day file of a Signal that had none when the day was listed stays until a later pass of Retention or the disk cap takes it.
- Retention can delete a day that the disk cap has just listed. The disk cap then logs that day as deleted too, and measures again before it goes on.
- A failed deletion stops the pass for that Signal in Retention, and the whole pass in the disk cap.
- A forward clock jump can make real days eligible for deletion. For the disk cap this only happens while the disk is truly above the cap, and the newest stored day is kept when it is more than 1 day behind today.
- The disk cap can delete the last days of a Signal when another Signal has a newer day, because it is the safety net for stale data that Retention refuses to delete. It never deletes the newest stored day of all Signals when that day is more than 1 day behind today, so in that case, with the disk above the cap, the gate stays closed until the operator frees space.
- Run only one tinyobserve process per data directory. The lock lives in the process and nothing enforces this.

## Considered Options

- **Keeping the last days of a Signal when the cap is hit**: rejected. Retention refuses to delete every day of an idle Signal, so stale data could stay on a nearly full disk.
- **Deleting every day before today when the cap is hit**: rejected. A forward clock jump makes every real day older than today, so the cap would delete them all.
- **Always keeping the newest stored day**: rejected. Right after UTC midnight it would keep yesterday, leave the gate closed and need an operator.
- **One job that runs the domain rules on the writer thread**: rejected. It would hold one engine's lock and thread while it lists and deletes the files of the other.
- **The rules in each adapter**: rejected. Each engine would guard only its own days.
