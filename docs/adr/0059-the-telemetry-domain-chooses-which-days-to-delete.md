# The telemetry domain chooses which days to delete

Amended by ADR 0060: the `parquet` engine lists days on its reader thread and deletes them on its merger thread.

Amends ADR 0001, ADR 0011 and ADR 0031. A second storage engine for metrics is planned. The rules of ADR 0011 must see the days of every engine: the clock guard of Retention and the newest stored day of the disk cap are wrong when they see only some of the files. Those rules were in the SQLite adapter.

## Decision

1. **The port lists and drops.** `PartitionStore` has `stored_days(signal)`, which returns every stored day with whether its main file is present, and `drop_day(signal, day)`. A store applies no rule, and it returns future-dated days too.
2. **The domain decides.** `Retention` and `DiskCap` apply the rules of ADR 0011 unchanged. They log refusals and failures to stderr, and the disk cap also logs each day it deletes.
3. **One job per call.** Each listing and each deletion is one job of the storage writer, under the files lock. A deletion closes the cached connections and lists the day's files again, so it removes what is there when it runs.
4. **Startup backfill.** The index backfill of ADR 0031 is a writer job of its own. The binary runs it after the first Retention pass and before the first disk cap reading.

## Consequences

- The writer runs other jobs, and readers take the lock, between two deletions of one pass. A search can see a pass partly done: a day gone from one Signal and not yet from another, or an older day gone and the next expired one not yet. It never sees half of one day file.
- A write can reach a day after it was listed and before it is dropped, and is then deleted with the day. The day was already chosen as expired or oldest.
- A day file of a Signal that had none when the day was listed stays until a later pass of Retention or the disk cap takes it.
- Retention can delete a day that the disk cap has just listed. The disk cap then logs that day as deleted too, and measures again before it goes on.
- A failed deletion stops the pass for that Signal in Retention, and the whole pass in the disk cap, as before.

## Considered Options

- **One job that runs the domain rules on the writer thread**: rejected. It would hold one engine's lock and thread while it lists and deletes the files of the other.
- **The rules in each adapter**: rejected. Each engine would guard only its own days.
