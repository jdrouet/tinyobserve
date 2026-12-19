# The runner waits for CPU steal to settle and records it

Issue #657. On 2026-12-18, during #616, oracle2 showed 36-52% steal (`top` `st`), and a day-size metrics ingest run went from 2695 s to 6700-7200 s. The likely cause is that the burstable instance ran out of CPU credit. This has not been checked against the console. The load criterion of ADR 0050 does not see steal.

## Decision

1. **The steal share is steal jiffies over all CPU jiffies.** It comes from the first line of `/proc/stat` on oracle2: the change in `steal` divided by the change in `user + nice + system + idle + iowait + irq + softirq + steal`, in percent, rounded to 2 decimals. `guest` is already counted in `user`.
2. **The limit is 10%.** Idle oracle2 read 0.15% after 3 hours idle and 0-3% right after a run. A credit-starved oracle2 read 36-52%. 10% is more than three times the highest healthy reading and less than a third of the lowest starved one.
3. **The settle wait of ADR 0050 also waits for steal.** Each settle probe reads `/proc/stat` twice, 5 seconds apart, so the first probe has a value without an earlier probe. A probe is accepted when the load is at most 0.5 and the steal is at most 10%. The loop, the timeout, `ORACLE2_SETTLE_TIMEOUT` and the exit 3 rules are those of ADR 0050. The refusal message gives the load, the steal, both limits and the time waited. A steal that cannot be read fails the run.
4. **Results record the steal.** `steal_percent` is the share over the measured window, from a read right after `started_at` to one right before `finished_at`. `preflight.steal_percent_at_start` is the reading of the accepted probe, and `preflight.max_steal_percent` is the limit. A profiled run records neither.

## Consequences

- A probe takes 5 s longer, so the wait probes about every 15 s.
- Steal accrues only while a vCPU wants to run, so an idle, credit-starved host can read low at the probe and high during the run. `steal_percent` shows it. On 2026-12-19 two `small` validation runs read 0.1-0.2% at the probe and 22-31% over the window.
- Results published before #657 have no steal fields.

## Considered Options

- **The delta between consecutive probes**: rejected. The first probe has no value.
- **A busy-loop sample**: rejected. It spends CPU credit and raises the load that the same wait checks.
- **Reading the credit balance from the cloud console**: rejected. It is outside the runner and the account is out of scope.
