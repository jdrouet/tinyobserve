# Measurement results

Each file here is the output of one `scripts/oracle2.sh` invocation: a storage benchmark (ADR 0047) or a load scenario (ADR 0048) measured on oracle2. ADR 0049 records the design.

## Layout and citing

```
docs/experiments/results/<sha12>/<name>-<size>-<mode>.json
```

- `<sha12>` is the first 12 characters of the measured commit.
- `<name>` is `bench-<store>-<scenario>` (for example `bench-metrics-rate`) or `load-<scenario>` (for example `load-query`).
- `<size>` is `small`, `6h` (bench only) or `day`. `<mode>` is `cold` or `warm`.
- A bench or a load on another engine than SQLite adds it to the name: `<name>-<engine>-<size>-<mode>.json`, for example `bench-metrics-rate-parquet-6h-cold.json` and `load-ingest-parquet-day-warm.json`.
- Alternated ingest pairs may be committed with an explicit `--out` name that ends in `-pair1`, `-pair2` and so on.
- A constant-rate confirmation run of the ingest load is committed as `<sha12>/load-ingest-constant-day-warm.json`, with that path passed to `--out`.
- A rerun of the ingest ramp that records `refused_by_reason` (#653) at a commit whose ramp was published before #653 is committed as `<sha12>/load-ingest-reasons-day-warm.json`, with that path passed to `--out`.
- A rerun of a bench or a load at the same commit, made because CPU steal was high in the first run, is committed as `<name>-<size>-<mode>-rerun.json`, with that path passed to `--out`. The first result stays.
- A profile is `<name>-<size>-<mode>-profile.folded` and `.txt` (see Profiles).

`tunnel-oracle2-upload.json` sits in `docs/experiments/results/`, outside `<sha12>/`.

A round report cites a result by its path and by its `commit` field, the full 40-character SHA of the measured commit. `runner_commit` is the commit of the runner checkout, which supplies the k6 scripts and the runner itself.

## Rules

- Commit only files that `scripts/oracle2.sh` wrote from a run on oracle2. The one exception is `tunnel-oracle2-upload.json` (#652), the output of a single run of the script stored in its own `command` field.
- Never commit smoke or validation numbers. Pass `--out` with a path outside this directory for such runs.
- Never edit a result by hand. Run the measurement again instead. The runner refuses to overwrite an existing result.
- The host is recorded by its alias, `oracle2`, with its CPU model, core count, memory and kernel version. No host name is recorded.
- The runner pauses the `boinc` container during a run and resumes it in cleanup (maintainer decision 2026-12-17, #610). `otelcol-contrib` and `crowdsec` keep running, as on oracle1, and the result records their state.

## Running the runner

Prerequisites on the workstation: Linux x86_64 with Docker, ssh access to `oracle2` without a password prompt, `git`, `jq`, `curl` and `awk`. oracle2 needs GNU time at `/usr/bin/time`, `perf` and `setpriv`. The measured commit must exist in the local checkout.

```
scripts/oracle2.sh bench STORE SCENARIO --mode cold|warm [--commit REV] [--size small|6h|day] [--engine sqlite|parquet|parquet-merged|parquet-compacted] [--runs N] [--out FILE] [--profile]
scripts/oracle2.sh load SCENARIO --mode cold|warm [--commit REV] [--size small|day] [--engine sqlite|parquet] [--runs N] [--out FILE]
scripts/oracle2.sh check
```

`convert` does not time the bench tool: it times `tinyobserve convert`, built from the measured commit, on one SQLite day. It does not take `--profile`.

`--mode` is required. The defaults are `--commit HEAD`, `--size day` and `--runs 5`. `--size 6h` needs a measured commit whose dataset generator has that size. The store and scenario pairs are those of `crates/storage-bench/README.md`, plus `logs compact`, `metrics compact`, `traces compact`, `logs convert`, `metrics convert` and `traces convert`, and the load scenarios are `ingest`, `query` and `mixed`. A relative `--out` is resolved against the directory the command runs from. `--engine` selects the storage engine of a bench and defaults to `sqlite`. The measured commit must have the engine.

| `--engine` | Allowed | What runs |
|---|---|---|
| `sqlite` | Every pair but `logs compact`, `metrics compact` and `traces compact` | The bench without `--engine`. For `convert`, the engine of the day it converts. |
| `parquet` | Every store, but not `convert` | The bench and its setup ingest with `--engine parquet` |
| `parquet-merged` | Every store, but not `compact` or `convert` | As `parquet`, with `--merge-every 4` on every ingest |
| `parquet-compacted` | Queries of every store | As `parquet`, with a `compact` step after the setup ingest |

For `load`, `--engine` takes `sqlite` or `parquet`. With `parquet`, the runner builds tinyobserve with the `parquet` feature and sets `storage.metrics = "parquet"` in its config, and `storage.logs = "parquet"` and `storage.traces = "parquet"` if the measured commit has these keys. The measured commit must have the feature. A load result names its engine only in its path and its `invocation`.

`check` tests the runner's aggregation, exit statuses and wait on inline fixtures and needs neither ssh nor Docker.

On success, stdout ends with the path of the result (a `--profile` run prints the `.folded` and `.txt` paths) and the line `oracle2 clean`. Progress goes to stderr.

| Exit | Meaning |
|---|---|
| 0 | The result was published and oracle2 was reported clean. |
| 1 | A build, a run, the lock connection or the publish failed, or oracle2 was not reported clean. No result is published. |
| 2 | Usage error, a commit that is not in the local checkout, a `load/` or `scripts/load.sh` with uncommitted changes, or an output file that already exists. |
| 3 | oracle2 is busy, the preflight refused the run, or the load stayed above 0.5 for the whole wait. No result is published. A busy run changes nothing on oracle2; after a refusal the supervisor cleaned oracle2 and resumed boinc if the run paused it. A refusal at the wait exits 3 only when the supervisor session ended successfully with the verdict `aborted`; otherwise the exit is 1. |

The preflight refuses a run while the `tinyobserve` service is neither `inactive` nor `failed`, or while any `tinyobserve` process runs. It records the 1-minute load average but does not refuse on it. Right before the first measured run, with the lock held, the runner waits for the load to drop to 0.5 or below, so back-to-back runs need no manual retry. It probes about every 10 seconds and gives up after 300 seconds, or after the number of whole seconds in `ORACLE2_SETTLE_TIMEOUT`; `0` probes once and does not wait. If the load is still above 0.5, the run is refused with the load and the time waited in the message; the exit status follows the table above. Measurements on oracle2 never overlap: a second invocation exits 3 while one is running.

The runner builds the commit in Docker on the workstation from a clean export, so uncommitted changes in the working tree do not affect a result. For `load`, the k6 scripts come from the runner checkout, so one instrument compares commits.

## Profiles

`bench --profile` runs the bench under `perf record` (`cpu-clock`, 99 Hz, dwarf call graphs) with the same lock, settle wait and cleanup, and publishes two files instead of a result: `<stem>.folded` and `<stem>.txt`. `--out` sets the stem, and the runner exits 2 if either file exists. The default stem is `<sha12>/<name>-<size>-<mode>-profile`.

- `.folded` has one line per distinct stack, `comm;root;...;leaf count`, the input of any flame graph tool. A `;` in a frame name is written `:`.
- `.txt` starts with `#` lines (invocation, commits, the perf command, the sample count) and lists `self% total% function` for each function at or above 0.5%, largest total first. Self is the share of samples whose leaf is the function. Total is the share of samples that have it anywhere in the stack, counted once per sample.
- A profiled run is not a measurement: perf slows the bench, so cite a profile for where the time goes, never for how long it takes (ADR 0052).

## Cold and warm

A cold sample starts after the page cache of oracle2 was dropped. A warm run never drops it. The first warm run sees whatever the cache holds after the copy to oracle2.

| Kind | Cold | Warm |
|---|---|---|
| bench `ingest` | N fresh processes, each with one sample, with a cache drop before each | The same without the drop |
| bench query | N fresh processes after a cache drop, each with one sample and no warm-up | One invocation with N samples after one warm-up call |
| bench `convert` | N conversions of the same day, with a cache drop before each, and another before the second run on the converted day | The same without the drops |
| load | A cache drop before each run, and a fresh tinyobserve with an empty store for each run | The same without the drop |

`logs compact` and `metrics compact` time one compaction per run. Each run first ingests into a fresh directory without timing it, drops the cache when cold, then removes the store after listing its files. `started_at`, `finished_at` and `steal_percent` therefore cover these ingests too.

Each `convert` run starts from the same SQLite day and no Parquet file: the runner removes the Parquet file after each run. Runs after the first also find the two empty `lock` files that `tinyobserve convert` leaves.

A warm bench query therefore has one entry in `runs`, and that entry holds all N samples. Every other result has one entry per run.

For a load `query`, setup loads the dataset into the store again for each run, so cold and warm differ little.

## Where the data lives

The bench dataset is generated on the workstation and copied to oracle2 with the binary. It uses the default seed and start of ADR 0046.

For `convert`, the dataset stays on the workstation. The setup ingest runs there, before the lock is taken, and the SQLite day it wrote is copied to oracle2 with `tinyobserve` and a config that selects Parquet for the store. That copied SQLite file may be less fragmented than one that grew over a day.

The load dataset is generated on the workstation with a start of 24 hours before the run, and stays there, because k6 reads it there. It is not copied. The start is recorded as `dataset_start`.

## Load latency includes the network

k6 runs on the workstation and reaches tinyobserve through an SSH tunnel. The tunnel ends are `127.0.0.1:24318` (ingest) and `127.0.0.1:28080` (API) on the workstation. On oracle2, tinyobserve listens on `127.0.0.1:34318` and `127.0.0.1:38080`, because other services use the usual ports.

Every latency in a load result includes the tunnel. `http_probe_ms` measures it for scale: five authenticated `POST /api/dashboards` requests through the tunnel against an idle tinyobserve, with connection setup and server handling included, in milliseconds. The runner uses the same request to decide that tinyobserve is ready.

## Fields common to all results

| Field | Meaning |
|---|---|
| `kind` | `bench` or `load` |
| `size`, `mode` | The options of the invocation |
| `commit` | The measured commit, 40 characters |
| `runner_commit` | HEAD of the runner checkout |
| `invocation` | The command line of the runner |
| `host` | `name` (`oracle2`), `cpu`, `nproc`, `mem_total_kib`, `kernel` |
| `preflight` | `loadavg` (1, 5 and 15 minutes), `max_load`, `service`, `processes`, then `loadavg_at_start`, `service_at_start`, `processes_at_start` and `settle_wait_s` (seconds waited for the load) from the check right before the first measured run |
| `started_at`, `finished_at` | UTC, around the measured runs |
| `steal_percent` | Share of oracle2's CPU time that the hypervisor took over the measured runs, from the aggregate `cpu` line of `/proc/stat` before and after them: `steal` over `user + nice + system + idle + iowait + irq + softirq + steal`, in percent, rounded to 2 decimals. `guest` and `guest_nice` are already in `user` and `nice`. Null if no CPU time passed. It is recorded only and never refuses a run. Older results do not have it. |
| `runs` | One entry per invocation of the tool |

## Bench fields

| Field | Meaning |
|---|---|
| `store`, `scenario` | As in `crates/storage-bench/README.md`, plus `compact` and `convert` |
| `engine` | The `--engine` of the runner. Older results have no `engine` and measured SQLite. |
| `seed`, `dataset_start` | Always 1, and the default start of the generator |
| `setup_command` | The untimed ingest that built the store a query reads, followed by `&&` and the compaction for `parquet-compacted`. For `compact`, the ingest of the first run. For `convert`, the ingest that ran on the workstation. Null for `ingest`. |
| `runs` | `{command, samples, items, rusage, store_files}` for each invocation. `command` is the bench command without the timing wrapper. For `convert`, one entry per conversion, with the further fields below, and `command` is the `tinyobserve convert` command. |
| `runs[].append_max_ns` | As the bench reports it: only for an `ingest` on a commit whose bench has the field |
| `runs[].merge_every`, `merges`, `merge_total_ns`, `merge_max_ns` | As the bench reports them, only for an `ingest` with `parquet-merged` |
| `runs[].rusage` | `{wall_s, user_s, sys_s, max_rss_kib}` of the whole bench process on oracle2, from GNU time, so process start and the untimed per-file decode are included. For `convert`, of the whole `tinyobserve convert` process instead. |
| `runs[].store_files` | `[{path, bytes}]`, the files under the run's store directory after the process exited, with `-wal` and `-shm` sidecars, sorted by path. `ingest`, `compact`, `convert` and the queries of `parquet-merged` only; null for other queries. For `convert`, the files of the data directory after the second run. |
| `runs[].steal_percent` | `convert` only, as `steal_percent` above, over this conversion alone |
| `runs[].sqlite_bytes` | `convert` only: the size of all files of the data directory before the conversion. The `lock` files in it are empty. A run can add the `-shm` file of the day, so later runs count it. |
| `runs[].parquet_bytes` | `convert` only: the size of the Parquet day file after the conversion |
| `runs[].disk_growth_bytes` | `convert` only: the largest sampled size of the data directory during the conversion, minus its size before. It is sampled each second, so it is a lower bound. |
| `runs[].second_rusage` | `convert` only: as `rusage`, for a second `tinyobserve convert` on the day already converted |
| `unit` | `ns` |
| `median`, `min`, `max` | Over all samples. An even count takes the lower middle value plus half the gap, floored to an integer. Null if any sample is null. |
| `samples` | All samples, in run order. For `convert`, one per run: the GNU time wall seconds in ns, so their resolution is 10 ms. |
| `items` | Items per call, from the first invocation. For `convert`, the rows converted. |
| `items_per_second` | `items` divided by the median, for `ingest`. Null otherwise. |
| `max_rss_kib`, `cpu_percent` | `median`, `min` and `max` over the runs of the peak RSS in KiB and of the CPU use, `(user_s + sys_s) * 100 / wall_s`, where 100 is one vCPU. These cover the whole process, so they are secondary to the load `server_*` figures for the ingest RSS and CPU. |

A bench run fails when the tool prints anything other than one result line with the expected commit and sample count. A query that reaches its deadline makes the run fail and no result is written.

A `convert` run also fails when the setup ingest on the workstation does not print its one result line, when the conversion does not report the number of rows that ingest wrote, when the second run does not report the day as already converted, or when the data directory does not hold exactly the same SQLite files at the same sizes, the new Parquet day file and `lock` files; a new `-shm` file of the day is accepted.

## Load fields

| Field | Meaning |
|---|---|
| `scenario` | `ingest`, `query` or `mixed` |
| `dataset_start` | The start passed to the generator |
| `env` | The scenario settings that were set, plus `START`, `INGEST_URL` and `API_URL`. Tokens are never written. |
| `runs` | `{command, summary, server, k6, k6_host}` for each run, with the full k6 summary of `load/README.md`. Results published before #653 have no `refused_by_reason` in it. |
| `runs[].server` | `{cpu_s, max_rss_kib}` of tinyobserve on oracle2: the CPU seconds (user plus system) over the k6 window, and its peak RSS since it started. The window runs from just before k6 starts to just after it exits, so it includes the k6 container start and its setup. |
| `runs[].k6` | `{cpu_s, cpu_percent}` of the k6 container alone, from its own cgroup: the CPU seconds, and `cpu_s * 100 / (wall seconds * nproc)` over the same window, the share of all workstation CPUs, 0 to 100. Read this one to tell whether k6 was the limit (#628). |
| `runs[].k6_host` | `{nproc, cpu_percent}` of the whole workstation over the same window: the busy share of all its CPUs, 0 to 100, with iowait counted as idle. It is context only, because other work on the workstation inflates it. |
| `endpoints` | For each endpoint of the summary except `load`: `p50`, `p95` and `p99` latency in milliseconds, and `throughput_per_second`. Each holds the `median`, `min` and `max` over the runs, not floored. Null when the summary has no value. |
| `highest_sustained_rate` | The same statistics over the runs for `ingest`. Null for other scenarios. |
| `dropped_iterations` | The statistics over the runs of the arrivals k6 could not start, a run total. 0 for `query`. |
| `server_cpu_percent` | `ingest` only, null otherwise: the statistics over the runs of `server.cpu_s * 100 / duration_seconds`, where 100 is one vCPU. It slightly overstates the rate, because the window also holds k6 start and setup. |
| `server_max_rss_kib`, `k6_cpu_percent`, `k6_host_cpu_percent` | The statistics over the runs of `server.max_rss_kib`, `k6.cpu_percent` and `k6_host.cpu_percent`. For `ingest` the RSS and CPU cover all three signals, because the dataset posts logs, metrics and traces. |
| `http_probe_ms` | See above, as `median`, `min` and `max` |
| `network` | A note that every latency includes the tunnel |

A load run fails when k6 exits non-zero, leaves no summary, or leaves a summary with `passed` false.

## When oracle2 is not clean

After every run, a supervisor on oracle2 stops the run's processes, deletes its run directory and checks that no `tinyobserve` process or run directory remains. It reports `clean`, `aborted` (the run did not finish) or `NOT clean`. The runner publishes a result only on `clean`. On `NOT clean` it exits 1 and publishes nothing. The next run is refused until the leftover process or directory is gone, so inspect oracle2 over ssh and stop it.

If the workstation is killed with SIGKILL, oracle2 is still cleaned, but the local work directory (under `TMPDIR`, or `/var/tmp`) and an SSH tunnel master remain on the workstation. The next run removes them and logs it, or keeps them for the next run if the tunnel cannot be closed or checked. A reused pid keeps them until that process ends, a run killed before it wrote its pid leaves a directory the sweep skips, and a directory under another `TMPDIR` is not seen.
