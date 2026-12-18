# Benchmarks run on CodSpeed in CI

A change can make the ingest or query path slower with no test failing. ADR 0047 measures storage on oracle2 by hand, so it does not flag a regression on a pull request. CodSpeed measures instruction counts in simulation mode, which do not depend on the noise of a shared runner.

## Decision

1. **Regression benchmarks, not timings.** `crates/tinyobserve/benches/ingest.rs` and `query.rs` use divan through codspeed-divan-compat. CodSpeed runs them in simulation mode on every pull request and on main to flag regressions. Their numbers are not results. Storage timings come only from oracle2 (ADR 0047, ADR 0049).
2. **One sample is a whole path.** Ingest decodes and converts one OTLP Batch, calls `Ingest` and awaits the SQLite commit, for logs, metrics and traces at 1 and 1000 items, and gzip at 1000. Query sends one JSON body through `Routes`, Search and SQLite, for log search, a metric rate query and a trace get. Encoding, seeding and opening the store happen before the sample. Times come from a fixed base, so every run writes the same data.
3. **A bench target may call both adapters.** Only the binary package wires adapters (ADR 0003), and a bench target of that package is part of it.
4. **telemetry-api has `Routes`.** It answers the JSON query routes without HTTP: no method, token or content-type check, body limit, permit or headers. Only benches call it and no listener serves it. The HTTP handler and `Routes` share one route table. The HTTP layers of both adapters are outside every sample.

## Consequences

- Thread and syscall accounting is unverified until the first CI run. It passes when the flame graph for ingest `logs/1000` shows rusqlite or sqlite3 frames and `logs/1000` costs clearly more than `logs/1`.
- Simulation leaves out kernel time such as fsync, so a disk-bound regression does not show.
- cargo-codspeed and codspeed-divan-compat versions move together.
- The CodSpeed GitHub app must be installed on the repository.
- Local `cargo bench` uses the codspeed-divan-compat-walltime fallback. Its timings are not results.
- setup-rust installs cargo-cache and cargo-binstall without a version pin.
- ADR 0003 and ADR 0047 get an amendment.

## Considered Options

- **storage-bench in CI (ADR 0047)**: rejected. ADR 0047 keeps it timing-only on oracle2.
- **HTTP over loopback**: rejected. A socket in the sample adds noise that is not the code under test.
- **Public parse and encode functions in telemetry-api**: rejected. It adds public surface, and the bench copies the route glue.
- **A handler generic over the body**: rejected. It rewrites every route.
- **criterion**: rejected. CodSpeed supports divan through a drop-in crate, so the benches keep one API.
