# The runner waits for the oracle2 load to settle instead of refusing at once

Amended by ADR 0054: the settle wait also waits for the CPU steal share to be at most 10%, each probe samples steal over 5 seconds, and results record the steal.

Note: preflight.settle_wait_s is the time from the start of the first probe to the start of the probe that read the accepted load.

Issue #632. The 1-minute load average on a 2 vCPU host decays slowly, so a run started a minute or two after the previous one was refused by the preflight (ADR 0049). A round of baselines then needed a manual retry after each run.

## Decision

1. **The preflight records the load and no longer refuses on it.** It still refuses when the `tinyobserve` service is neither `inactive` nor `failed`, when any `tinyobserve` process runs, when a probe fails, or when a cold run cannot drop the page cache. The load it saw stays in the result as `loadavg`.
2. **One wait, with the lock held.** The runner copies the files and runs the setup first, with the lock held. Then, right before the first measured run, it probes oracle2, then sleeps 10 seconds or the time left, whichever is shorter, and probes again, until the load is at most 0.5 or the wait reaches the limit, 300 seconds by default. The load check runs once, before the first measured run. Apart from the first probe, the runner starts no probe after the limit. The supervisor holds the lock throughout, so another run cannot start in between. A probe that starts within the wait counts, so a low reading from a probe that starts at the end of the wait is accepted. A high reading that arrives after the limit refuses the run. Each probe also checks the service and the processes again. A load that cannot be read fails the run. The result records the time waited as `preflight.settle_wait_s`. `ORACLE2_SETTLE_TIMEOUT` sets the limit in whole seconds, at most 9 digits. With `0`, the runner probes once and does not wait.
3. **A refusal at the wait exits 3.** The message gives the load, the limit and the time waited. The supervisor cleans oracle2 and resumes `boinc`, as for any run that does not finish. The runner exits 3 only when the supervisor ended successfully with the verdict `aborted`. Otherwise the exit is 1. Signals keep their statuses.

## Consequences

- The default limit, 300 seconds, is the settle budget, not the total time the lock can be held before measuring: the copy and the setup run first. With the default, a run can hold the lock for the copy, the setup and up to 5 minutes of waiting before it measures. A second invocation during that time exits 3 as busy.
- The page cache of a cold run is dropped at the preflight, before the wait, and again before each sample or run, so the wait does not change a cold result.
- The 300-second limit is the previous fixed wait. The load criterion of 0.5 is unchanged and gates the start of the measured runs, because the runner settles once.

## Leftovers of a killed run

Issue #633. A run killed with SIGKILL leaves its work directory and its SSH tunnel master on the workstation. The work directory is named `tinyobserve-run.*` and holds a `pid` file with the pid of the runner. At start, before the busy probe, the runner removes each such directory whose pid is not running, closes its tunnel and logs it. It keeps a directory whose tunnel master still answers but cannot be closed, or whose tunnel it cannot check, so the next run retries. It never touches a directory without a `pid` file or with a running pid. Three races are accepted: a reused pid keeps the leftovers of a dead run until that process ends, a run killed before it wrote its pid leaves a directory the sweep skips, and a directory under another `TMPDIR` is not seen.

## Considered Options

- **Rejecting a low reading that arrives after the deadline**: rejected. The timeout bounds the wait, and the load criterion guards the measurement.
- **An operational cap on how long one may set the wait**: rejected. A longer wait cannot admit a loaded run. The only limit is the input check that `ORACLE2_SETTLE_TIMEOUT` has at most 9 digits.
- **A wait in the preflight**: rejected. The build is already done when the preflight runs, and the copy and a benchmark query's setup ingest raise the load after it, so the check before the first measured run is needed anyway.
- **A fixed pause between runs, in the round script**: rejected. It cannot tell a settled host from a busy one.
- **A lock on the work directory or a namespace lock**: rejected by the maintainer for size. The races are rare and only leave leftovers or keep them a while.
