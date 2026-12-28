# CI fails when line coverage drops below a floor

Nothing measured test coverage, so it could fall without anyone noticing. The product owner wants CI to fail when it drops.

1. **Tool and scope.** `cargo-llvm-cov` 0.9.0 measures the tests of the workspace. One CI job, `coverage`, runs `scripts/coverage.sh`. It is separate from the `check` matrix.
2. **Merged runs.** The script cleans old profiles. It runs the default workspace tests, `-p tinyobserve --no-default-features`, and `-p tinyobserve --features fault-injection --test ingest --test alerting`, all without a report. It then prints the merged report. The runs mirror the Gate's test commands.
3. **Graceful stop.** The test guard for a server child sends SIGTERM and waits up to five seconds before SIGKILL, so the server exits through main and writes its profile. A child stopped with SIGKILL writes none. Tests that restart a server after a crash still kill it with SIGKILL.
4. **Floor.** The floor is the `floor` variable in `scripts/coverage.sh`. It only goes up: raise it when coverage rises, to the highest half percent at or below the measured value and never to that value itself, because the margin absorbs run-to-run jitter, and never lower it to let a change pass.
5. **Message.** The script compares the unrounded line percentage with the floor. On failure it prints both values and exits 1. It also writes them to the job summary.
6. **Install.** CI installs the tool with `taiki-e/install-action`, pinned by commit SHA. The action verifies checksums, and `fallback: none` stops it from building the tool from source. A local run needs a one-time `rustup component add llvm-tools` and `cargo install --locked cargo-llvm-cov@0.9.0`.

## Costs

- The coverage job builds and runs three test sets.
- A test that fails while its server hangs waits up to five seconds more.
- One more pinned action needs updates.

## Considered Options

- **A container image**: rejected. No maintained upstream image ships `cargo-llvm-cov` with `llvm-tools`. A stock Rust image would install the tool and rebuild cold on every run, and it would leave root-owned files in `target/`.
- **`--fail-under-lines` alone**: rejected. Its failure message omits the floor.
- **Per-crate floors**: out of scope.
- **Running the whole crate with `fault-injection`**: rejected. Only the ingest and alerting tests reach fault-injection code, and the rest repeats the default tests.
- **Only `--test search` for `--no-default-features`**: rejected. It drifts from the Gate.
