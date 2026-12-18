# The runner profiles a bench run

Issue #615. A baseline says how long a logs call takes, not where the time goes. Profiling by hand on oracle2 would skip the lock, the settle wait and the cleanup that make a run reproducible (ADR 0049, ADR 0050). The same round also needs the resource use of each run in its results.

## Decision

1. **`bench --profile` runs the bench under `perf record`.** The command is `sudo -n perf record -e cpu-clock -F 99 --call-graph dwarf --no-buildid-cache -q`. The run holds the lock and has the same preflight, settle wait, supervision and cleanup. `setpriv` drops the bench to the runner user, so the supervisor can stop it and remove its files. `perf script` runs as `sudo -n timeout 900 perf script` inside the same admission wrapper, so an abort cannot leave it outside the supervisor.
2. **The supervisor waits for perf.** At cleanup it waits up to 930 seconds for processes whose command line starts with `perf record`, `perf script` or either behind `sudo -n` or `timeout N`, and reports `NOT clean` if any remain. It never kills by name (ADR 0049 point 5). Any such process on oracle2 counts, because nothing else profiles there.
3. **Stacks are folded on oracle2, shares are computed on the workstation.** awk turns the `perf script` text into `comm;root;...;leaf count` lines, with `;` in a frame replaced by `:`. The runner publishes `<stem>.folded` and `<stem>.txt` under `docs/experiments/results/<sha12>/`, where `--out` sets the stem. The text file lists self and total share for each function at or above 0.5%.
4. **No result JSON is written.** perf overhead means the run is not a measurement.
5. **Results record resource use.** Bench results hold GNU time resource use and the store file sizes, and load results hold the server CPU and RSS, the k6 container's CPU and the workstation CPU as context, and k6's dropped iterations.
6. **The constant-rate confirmation run is committed.** It is run with `--out docs/experiments/results/<sha12>/load-ingest-constant-day-warm.json`. The runner needs no change for it.

## Consequences

- perf writes about 1.6 MB per second of run to the disk of oracle2.
- A profiled run can hold the lock for up to 900 seconds of `perf script` per bench run, and the runner waits up to 1000 seconds for the supervisor at the end.
- oracle2 needs perf, `setpriv` and GNU time. The workstation needs awk.
- The numbers of a profiled run are not comparable with a result.

## Considered Options

- **Frame pointers or plain `-g`**: rejected. The release build and the precompiled std have no frame pointers, so stacks are truncated, and building with them would profile another binary.
- **An SVG flame graph**: rejected. Every flame graph tool reads the folded file.
- **Profiling a load run**: rejected for now. A bench isolates one store and one call. It would attach to the server with `perf record -p`.
- **A separate script**: rejected. It would skip the lock and the cleanup.
