# A full-store query run starts from a cached snapshot

Amended by ADR 0056: with `FULL_STORE=1` an ingest or mixed run also starts from the snapshot, only when it ends before the scenario's day.
Amended by ADR 0057: the load stack keeps logs and traces for 8 days, and the snapshot starts 7 days before the build, so it never overlaps the scenario's day.

Issue #670. The query scenario of ADR 0054 runs on an empty store, with one day loaded in setup. A deployment holds a week of Batches, so query latency on a day of data understates it. Loading a week for every run takes too long, so the week is built once and reused.

## Decision

1. **Query only, on request.** `FULL_STORE=1 scripts/load-stack.sh query OUT` runs the query scenario on a full store. `ingest` and `mixed` refuse it with exit 2, and so does a `SIZE` other than `small` or `day`. Without `FULL_STORE=1` nothing changes.
2. **A 6-day snapshot.** The `snapshot` service of `load/compose.yaml` runs from the `dataset-gen` stage, which also carries `tinyobserve-storage-bench` (ADR 0047). It generates 6 days of the dataset of ADR 0046, day `k` with `--start S0 + k * 86400` and `--seed k + 2`, so the days are distinct Batches (ADR 0016). One uncapped bench per Signal ingests them through the storage adapter, in parallel, and the stores move into the external volume `tinyobserve-load-snapshot`. With the Parquet engine each store is compacted first, because tinyobserve compacts past days on its first tick, which would fall inside the measured run. The scenario's own day, `START` = now - 1 day, is loaded by k6 setup on top of the copy.
3. **Placement.** `S0` is 7 days before the last UTC midnight at or before `BUILT + REUSE + RUN`, but not before `BUILT - 7 days`. `REUSE` is 6 h, how long a snapshot stays reusable. `RUN` is 3 h plus `DURATION_SECONDS`: 2 h for k6's setup timeout and 1 h for the image build, copy, startup and teardown. Retention (7 days, ADR 0011) deletes the partition of `S0`'s day at the first UTC midnight after that sum, so it is still there when a run that starts within `REUSE` of the build ends.
4. **A marker.** The snapshot service writes `meta` last, after the stores are complete: `COMMIT`, `BUILT`, `START`, `SIZE`, `ENGINE`, `DAYS=6`, one `FILES` line per Signal with the number of dataset files, and one `PART` line per stored day, as `signal/date`. It lists days and not files, because the Parquet engine merges and renames its files while tinyobserve runs. A volume without a valid marker is rebuilt.
5. **The reuse rule.** The runner reuses the snapshot only when all of these hold:
   - `COMMIT` is `git rev-parse HEAD`, and `SIZE` and `ENGINE` are the requested ones,
   - `DAYS` and every `FILES` count match,
   - `BUILT` is at most now and less than 6 h ago,
   - the partition of `START`'s day survives until now + `RUN`,
   - the `PART` lines equal the days on disk exactly, and include the 6 dates from `START` for each Signal.

   Otherwise it removes the volume and builds again. After a build it checks the same rule, so a build that took 6 h or more, or whose oldest day expires too soon, fails with exit 1.
6. **A copy per run.** The runner copies the snapshot into the store volume of the run, which must be empty, and sets the owner to tinyobserve's user (10001). The snapshot itself is never changed. Just before k6 starts, the oldest partition must still survive 2 h + `DURATION_SECONDS` + 15 min, or the run exits 1 and the next one rebuilds.
7. **A backstop.** After k6 ends, every `PART` day must still be in the store. A missing one fails the run with exit 1, whatever k6 returned.
8. **The duration is bounded.** `REUSE + RUN` must fit in one day, so `DURATION_SECONDS` is at most 54000. A longer one exits 2, because the snapshot would end after the run does.
9. **The summary says so.** The JSON summary has `full_store` and `snapshot_days` (6, or null on an empty store).
10. **Portable date.** The runner computes partition dates with GNU `date -u -d @SECONDS` or BSD `date -u -r SECONDS`, and exits 1 before changing anything when that fails.

## Consequences

- A day that lost some of its Parquet files, but not all, is not detected.
- The snapshot's days and the scenario's day overlap by at most `REUSE + RUN` when a UTC midnight falls inside that window, 9 h 1 min with the default duration. Otherwise the snapshot ends where the scenario's day starts.
- A snapshot built for a short run can fail the reuse rule for a run with a longer `DURATION_SECONDS`, because its oldest day file would be deleted before that run ends. The runner then rebuilds.
- The snapshot skips Ingest, as ADR 0047 does. Retention and the Ingest window never touch the build, but its Batches do not pass through OTLP decoding either.
- An uncommitted tree reuses the snapshot of `HEAD`. A storage change that is not committed is not measured on a rebuilt snapshot.
- Disk use is large. A build peaks at the store plus the dataset scratch in the container. Each run holds a copy of the store, its own day dataset and the stored day, next to the snapshot.
- tinyobserve deletes old day files when the disk is above 80% full, so a missing day file can come from the disk cap as well as from Retention. The backstop reports both the same way.
- The `dataset-gen` stage builds one more binary, so its build is slower.

## Considered Options

- **Loading the snapshot over HTTP**: rejected. By estimate it is about 5 times slower than the storage adapter on oracle2, and the Ingest window of 7 days drops the oldest records during a long build.
- **A host directory instead of a volume**: rejected. The files are owned by root and the run needs tinyobserve's user.
- **Docker volume labels for the marker**: rejected. A label cannot change after the volume is created.
- **Retention of 8 days in the load stack's config**: rejected. The default Retention must be the one measured.
- **Days aligned to UTC midnight**: rejected. Each build would leave a gap of up to 16 h before the scenario's day.
- **One seed for every day**: rejected. The days would repeat the same Trace IDs.
