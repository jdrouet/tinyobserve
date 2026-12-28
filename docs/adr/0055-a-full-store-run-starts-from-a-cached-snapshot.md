# A full-store run starts from a cached snapshot

The scenarios of ADR 0054 run on an empty store, with at most one day loaded in setup. A deployment holds a week of Batches, so query latency on a day of data understates it (issue #670), and ingest and mixed also need a full store to be measured against (issue #672). Loading a week for every run takes too long, so the week is built once and reused.

## Decision

1. **On request.** `FULL_STORE=1 scripts/load-stack.sh ingest|query|mixed OUT` runs the scenario on a copy of the snapshot. A `SIZE` other than `small` or `day` exits 2. Without `FULL_STORE=1` the store starts empty.
2. **A 6-day snapshot.** The `snapshot` service of `load/compose.yaml` runs from the `dataset-gen` stage, which also carries `tinyobserve-storage-bench` (ADR 0047). It generates 6 days of the dataset of ADR 0046, day `k` with `--start S0 + k * 86400` and `--seed k + 2`, so the days are distinct Batches (ADR 0016). One uncapped bench per Signal ingests them through the storage adapter, in parallel, and the stores move into the external volume `tinyobserve-load-snapshot`. With the Parquet engine each store is compacted first, because tinyobserve compacts past days on its first tick, which would fall inside the measured run. The scenario's own day, `START` = now - 1 day, is not in the snapshot by design: k6 loads it on top of the copy.
3. **8 days of Retention in the load stack.** `load/config.sqlite.toml` and `load/config.parquet.toml`, one per storage engine, set `logs_retention_days` and `traces_retention_days` to 8 in `[telemetry]`. Metrics keep the default, and the production defaults do not change. With the default 7 days a full-store run could not start at any time of day. `scripts/load-stack.sh check` fails when a file and `RETENTION_DAYS` in the script differ, or when a file sets a metrics Retention.
4. **Placement.** `S0` is `BUILT - 7 days` floored to a whole minute, so the first metrics Point, 1 s after `S0`, stays on `S0`'s UTC day. The 6 days end at or before `BUILT - 1 day`, so at or before `START` for a fresh build and for any reuse within `REUSE`, 6 h, how long a snapshot stays reusable.
5. **The run length.** `RUN` is 3 h plus the length of the run: 2 h for k6's setup timeout and 1 h for the image build, copy, startup and teardown. The length is `MAX_STEPS * STEP_SECONDS` for ingest (defaults 10 and 30, so 300 s) and `DURATION_SECONDS` for query and mixed (defaults 60 and 300). Each value is 1 to 9 digits, and an ingest value is at least 1. `REUSE + RUN` must fit in one day, so the length is at most 54000 s. A longer one exits 2. Retention can delete the partition of `S0`'s day at the UTC midnight that ends day `S0 + 8 days`, later than `BUILT + 1 day`, so a run that starts within `REUSE` of the build ends before that, and no run is refused because of the time of day.
6. **A marker.** The snapshot service writes `meta` last, after the stores are complete: `COMMIT`, `BUILT`, `START`, `SIZE`, `ENGINE`, `DAYS=6`, one `FILES` line per Signal with the number of dataset files, and one `PART` line per stored day, as `signal/date`. It lists days and not files, because the Parquet engine merges and renames its files while tinyobserve runs. A volume without a valid marker is rebuilt.
7. **The reuse rule.** The runner reuses the snapshot only when all of these hold:
   - `COMMIT` is `git rev-parse HEAD`, and `SIZE` and `ENGINE` are the requested ones,
   - `DAYS` and every `FILES` count match,
   - `BUILT` is at most now and less than 6 h ago,
   - `START` is the one point 4 gives for `BUILT`,
   - the partition of `START`'s day survives until now + `RUN`,
   - the `PART` lines equal the days on disk exactly, and include the 6 dates from `START` for each Signal.

   Otherwise it removes the volume and builds again. After a build it checks the same rule, so a build that took 6 h or more, or whose oldest day expires too soon, fails with exit 1.
8. **A copy per run.** The runner copies the snapshot into the store volume of the run, which must be empty, and sets the owner to tinyobserve's user (10001). The snapshot itself is never changed. Just before k6 starts, the oldest partition must still survive 2 h + the run length + 15 min, or the run exits 1 and the next one rebuilds.
9. **A backstop.** After k6 ends, every `PART` day must still be in the store. A missing one fails the run with exit 1, whatever k6 returned.
10. **The scenario's day.** For ingest and mixed, setup refuses any log from `START` to the last nanosecond of `START` + 1 day, because a Batch already stored would answer 200 and be deduplicated (ADR 0016), and hide what is measured. Logs on earlier days are accepted. Query skips the check.
11. **The summary says so.** The JSON summary has `full_store` and `snapshot_days` (6, or null on an empty store).
12. **Portable date.** The runner computes partition dates with GNU `date -u -d @SECONDS` or BSD `date -u -r SECONDS`, and exits 1 before changing anything when that fails.

## Consequences

- Full-store ingest, mixed and query runs start at any time of day.
- A snapshot never overlaps the scenario's day. The query scenario's four week-long variants read the snapshot.
- A run longer than the one a snapshot was built for does not force a rebuild, up to 54000 s.
- A load stack with 8 days of Retention does not model a deployment with the default Retention. This ADR makes no claim that measurements equal those of runs with 7 days.
- The `RETENTION_DAYS` constant and the config files can drift apart; `check` catches it.
- The setup check covers logs only. A run interrupted before its first log Batch is not detected.
- Logs on earlier days pass the setup check, so `scripts/load.sh` can run ingest or mixed on a store that holds older days.
- A day that lost some of its Parquet files, but not all, is not detected.
- The snapshot skips Ingest, as ADR 0047 does. Retention and the Ingest window never touch the build, but its Batches do not pass through OTLP decoding either.
- An uncommitted tree reuses the snapshot of `HEAD`. A storage change that is not committed is not measured on a rebuilt snapshot.
- Disk use is large. A build peaks at the store plus the dataset scratch in the container. Each run holds a copy of the store, its own day dataset and the stored day, next to the snapshot.
- tinyobserve deletes old day files when the disk is above 80% full, so a missing day file can come from the disk cap as well as from Retention. The backstop reports both the same way.
- The `dataset-gen` stage builds one more binary, so its build is slower.

## Considered Options

- **Loading the snapshot over HTTP**: rejected. By estimate it is about 5 times slower than the storage adapter on oracle2, and the Ingest window of 7 days drops the oldest records during a long build.
- **A host directory instead of a volume**: rejected. The files are owned by root and the run needs tinyobserve's user.
- **Docker volume labels for the marker**: rejected. A label cannot change after the volume is created.
- **Keeping 7 days of Retention and refusing the late window, or only shortening the window**: rejected by the maintainer, because a run must start at any time of day.
- **Changing the production Retention default**: out of scope. Only the load stack differs.
- **Days aligned to UTC midnight**: rejected. Each build would leave a gap of up to 16 h before the scenario's day.
- **One seed for every day**: rejected. The days would repeat the same Trace IDs.
- **Accepting an overlap of the snapshot with the scenario's day**: rejected for ingest and mixed. Duplicates answer 200, so logs on that day would hide what the run measures.
- **Moving `START` earlier than now - 1 day**: rejected. The dataset must start between now - 7 days and now - 23 hours, and moving `START` also changes Retention for the scenario's own day.
