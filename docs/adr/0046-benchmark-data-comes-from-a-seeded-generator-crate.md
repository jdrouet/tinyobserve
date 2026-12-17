# Benchmark data comes from a seeded generator crate

Issue #611. Load tests and benchmarks need a realistic OTLP dataset. A day of production data cannot be shared: it holds host names, addresses and log bodies. Numbers measured on a toy dataset do not predict a real day.

## Decision

1. **A dev-tool crate.** `crates/dataset-gen`, package `tinyobserve-dataset-gen`, writes one OTLP Batch per file under `metrics/`, `logs/` and `traces/`. Each file is an uncompressed protobuf request that can be posted as it is. The release build never compiles it.
2. **Seeded and deterministic.** The same `--seed` and `--size` give byte-identical files. The PRNG is splitmix64 with integer operations only, one stream per Signal. No wall clock and no hash map order enters the output.
3. **Shape from counts only.** The Series catalogue, the log mix and the Span mix follow counts and distributions read from a production instance through its query API: about 5,360 Series, 10.2 million Points a day, 27,000 log records and 530,000 Spans. No value, name, address or body is copied. All attribute values are synthetic.
4. **Times from `--start`.** Times are `--start` plus an offset. The offsets and values never depend on `--start`, so a run can be moved in time without changing its content.
5. **Two sizes.** `day` is 1440 minutes. `small` is the first 15 minutes of the same catalogue, for tests.
6. **Limits respected.** Every file stays within the ingest limits of the OTLP adapter: body size, nested items and Points per request.

## Consequences

- A benchmark can generate the same dataset on any machine and compare runs.
- The dataset is an approximation. It matches counts and kind shares, not the values of real traffic.
- The crate uses the OTLP adapter's message types, which ADR 0003 forbade outside the binary. ADR 0003 gets an amendment for dev-tool binaries outside the release build.
- Posting the same file twice to one instance stores it once (ADR 0016), so a load scenario that loops over the dataset sees repeats deduplicated.

## Considered Options

- **Copy oracle1 day files**: rejected. They hold production names, addresses and log bodies, so they cannot be published or shared.
- **A script in another language**: rejected. It would copy the OTLP schema a second time, and it would not share the ingest limits tested here.
- **A random generator with no catalogue**: rejected. Series count, kind shares and body sizes drive storage and query cost, so they must match production.
