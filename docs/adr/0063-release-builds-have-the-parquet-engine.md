# Release builds have the Parquet engine

Amended by ADR 0064: `storage.traces` also selects Parquet, for spans.

The Parquet engine of ADR 0060 and ADR 0062 has to run on real traffic before it can become the default. That needs a normal release, not a build made for one host.

## Decision

1. **`parquet` is a default cargo feature.** The release binaries, packages and images have the engine.
2. **SQLite stays the default engine.** `storage.logs` and `storage.metrics` select Parquet, with the rules of ADR 0061.
3. **`--no-default-features` is the build without it.** The Gate no longer has separate `parquet` lines: the default run covers the engine, and the run without default features covers its absence.

## Consequences

- The static x86_64 binary grows from 8.3 to 11.9 MB, or from 3.8 to 5.2 MB compressed, for everyone. With both keys at `"sqlite"`, idle memory in use grows by about 0.7 MB, mostly file pages of the binary.
- With both keys at `"sqlite"`, tinyobserve opens no Parquet store. It lists and deletes the days that an earlier use of the engine left.
- Going back to SQLite takes a config change and a restart, not another binary.

## Considered Options

- **A custom build for the trial**: rejected. Each update would have to be built and deployed apart, and the trial would not test what is released.
- **Two variants of each release artifact**: rejected. It doubles the release matrix for an engine that is still being evaluated.
