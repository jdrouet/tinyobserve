# Measurements on oracle2 go through one runner script

Amended by ADR 0050: the preflight records the load and no longer refuses on it; the runner waits for the load to settle once, with the lock held, and refuses only if it stays above the limit; a run removes the local leftovers of a killed run.

Amended by ADR 0052: results also record resource use, bench store file sizes, the workstation CPU and k6's dropped iterations; the constant-rate confirmation run is committed as `docs/experiments/results/<sha12>/load-ingest-constant-day-warm.json`; `bench --profile` runs perf under the lock and publishes a profile instead of a result.
Amended by ADR 0061: `load` takes `--engine sqlite|parquet`; with `parquet` the runner builds with the feature and sets `storage.metrics`.
Amended by ADR 0062: with `parquet`, `load` also sets `storage.logs` if the measured commit has that key, and `bench` takes the Parquet engines for logs.
Amended by ADR 0064: with `parquet`, `load` also sets `storage.traces` if the measured commit has that key, and `bench` takes the Parquet engines for traces.

Issue #614. The storage benchmarks (ADR 0047) and the load scenarios (ADR 0048) give numbers only when they run the same way each time: the same build, the same dataset, a known cache state and an idle host. Run by hand, the steps drift, two runs can overlap, and oracle2 can be left with a stray process. One script owns the procedure and writes a result file with what a later reader needs to compare two runs.

## Decision

1. **One script, one host.** `scripts/oracle2.sh` runs `bench` or `load` against oracle2. The host is a constant, so the script cannot reach oracle1. `scripts/oracle2.sh check` tests the aggregation on inline fixtures.
2. **A clean export, built with the commit's own pins.** The runner exports the commit with `git archive`, so uncommitted changes do not count. The release Dockerfile builds tinyobserve for a load run. The dev tools are built by an inline Dockerfile that takes the Rust image from the commit's Dockerfile, so the pin stays in one place. The prerequisites are Linux x86_64 with Docker, ssh, git, jq and curl.
3. **Where the dataset lives.** The bench dataset is generated on the workstation with the default seed and start of ADR 0046, and copied to oracle2 with the binary. The load dataset is generated on the workstation, with a start 24 hours before the run, and stays there, because k6 reads it there (ADR 0048). It is the one dataset that is not copied.
4. **A remote supervisor owns the lock and the cleanup.** The runner opens one ssh session to oracle2 that runs a supervisor. The supervisor holds a `flock` on `/run/lock/tinyobserve-oracle2.lock`, runs the preflight, creates the run directory and, when the session ends for any reason, stops the run's processes, deletes the directory and checks that oracle2 is clean, before it releases the lock. The runner never cleans oracle2 itself, apart from the per-sample and between-run resets below, and those go through the same admission guard.
5. **An admission guard.** Every remote work command runs through one wrapper. It takes a lock inside the run directory, refuses to start once the supervisor removed the `open` marker, and registers its pid. The supervisor closes admission first, then stops the registered processes, so no command can start during teardown. The supervisor identifies its processes by registered pid and by working directory, never by name alone.
6. **A guard against overlap.** Before it builds, the runner tests the lock without waiting, so a busy oracle2 is refused in seconds with exit 3. The supervisor takes the lock again. Only the contention status of `flock` means busy.
7. **Preflight.** The run is refused with exit 3 when the 1-minute load average is above 0.5, when the `tinyobserve` service is neither `inactive` nor `failed`, when any `tinyobserve` process runs, or when a cold run cannot drop the page cache. A probe that fails counts as a refusal. Right before the first measured run, the runner waits up to 5 minutes for the load to settle and checks the service and processes again. The values go in the result. The runner pauses the `boinc` container during a run and resumes it in cleanup (maintainer decision 2026-12-17, #610). `otelcol-contrib` and `crowdsec` keep running, as on oracle1, and the result records their state.
8. **Cold and warm per kind.** Cold drops the page cache before each sample or run, with `sudo -n` and `sync && echo 3 > /proc/sys/vm/drop_caches`, and a failed drop fails the run. Warm never drops it. Bench `ingest` runs N fresh processes in both modes. A cold bench query runs N processes with one sample and no warm-up. A warm bench query is one invocation of N samples after one warm-up (ADR 0047). Each load run starts a fresh tinyobserve on an empty store. `docs/experiments/results/README.md` lists the consequences.
9. **tinyobserve listens on other ports.** oracle2 already runs other services on 4318 and 127.0.0.1:8080, so the runner's tinyobserve listens on loopback ports 34318 and 38080. An SSH tunnel maps them to 127.0.0.1:24318 and 127.0.0.1:28080 on the workstation. Readiness and the `http_probe_ms` probe are authenticated `POST /api/dashboards` requests. No port is opened on oracle2.
10. **A failed run gives no result.** A failed command, a bench line that is not exactly one result with the expected commit and sample count, a k6 run that exits non-zero or whose summary has `passed` false, a lost lock connection, or a verdict other than `clean` all exit 1 and publish nothing. A bench query that reaches its deadline (#619) is such a failure. storage-bench is unchanged, and a result file holds only measurements.
11. **Results layout.** Results are `docs/experiments/results/<sha12>/<name>-<size>-<mode>.json`. The runner refuses to start when the file exists, and publishes with a hard link that cannot replace a file. `--out` writes elsewhere, for smoke and validation runs, which are never committed. The host is recorded by alias, with its CPU, cores, memory and kernel, and no host name. `docs/experiments/results/README.md` has the fields and the rules.
12. **The k6 instrument comes from the runner checkout.** The scripts under `load/` and `scripts/load.sh` are not taken from the measured commit, so one instrument compares commits. The runner refuses uncommitted changes in them and records `runner_commit`.

## Consequences

- A `day` bench invocation copies about 1.6 GB from the workstation, and the copy holds the lock.
- A lost lock connection ends the run with exit 1, and the supervisor still cleans oracle2. After a workstation SIGKILL, oracle2 is cleaned, but the local work directory and a tunnel master may remain.
- If the cleanup check fails, the verdict is `NOT clean`, no result is published, and the next run is refused until someone removes the leftover process or directory.
- A refused run exits 3. The preflight limit means back-to-back runs may need a short wait.
- Load latency includes the SSH tunnel, and the result says so.
- The runner needs jq and curl besides Docker, unlike `scripts/load.sh` and `scripts/ui-bundle.sh`, which need only Docker.
- A commit that predates #611 or #612 cannot build the tools the runner needs.

## Considered Options

- **Generating the bench dataset on oracle2**: rejected. It departs from the issue, which has the runner copy the build and the dataset, and it would load oracle2 before the measurement.
- **Keeping data on oracle2 between runs**: rejected. Nothing may stay there after a run.
- **Copying the load dataset**: rejected. k6 reads it on the workstation, so a copy would be unused.
- **A lock session separate from the cleanup**: rejected. The lock could be released while a process of the run still runs.
- **A `mkdir` lock or a `timeout` lock**: rejected. A `mkdir` lock stays after a crash, and a timeout can expire during a run. A `flock` ends with its holder.
- **A transient systemd unit**: rejected. A plain process is enough, and a unit is system state on a shared host.
- **An open port on oracle2**: rejected. An SSH tunnel needs no infrastructure change.
- **An `error` result for a query that timed out**: rejected. A result file holds measurements, and a round report states a timeout from the run log.
- **Copy oracle1 data**: rejected, as in ADR 0046.
