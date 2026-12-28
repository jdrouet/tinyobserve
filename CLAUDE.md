# tinyobserve

Domain words are defined in CONTEXT.md. Use its capitalised terms in code, docs and commits. Decisions are in docs/adr/.

## Gate

These are the `check` job of .github/workflows/ci.yml, in order (the job also checks that .nvmrc matches the Dockerfile and that without a UI bundle cargo warns and the UI tests pass, or fails when required), plus the `shellcheck`, `coverage` and `e2e` jobs. ci.yml is the authority if they drift. Run all of them before handing off. When a fix after a full run changes only files under e2e/, rerun only the `scripts/e2e.sh` line: no other line reads those files.

```
export TINYOBSERVE_REQUIRE_UI=1
scripts/ui-bundle.sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo build --workspace --locked
cargo test --workspace --locked
cargo clippy -p tinyobserve --no-default-features --all-targets --locked -- -D warnings
cargo build -p tinyobserve --no-default-features --locked
cargo test -p tinyobserve --no-default-features --locked
cargo clippy -p tinyobserve --features fault-injection --all-targets --locked -- -D warnings
cargo test -p tinyobserve --features fault-injection --locked --test ingest --test alerting
cargo build -p tinyobserve --release --features fault-injection --locked
docker run --rm -v "$PWD:/mnt:ro" -w /mnt koalaman/shellcheck:v0.12.0 scripts/*.sh
scripts/oracle2.sh check
scripts/load-stack.sh check
docker run --rm -v "$PWD:/repo:ro" -w /repo rhysd/actionlint:1.7.12
scripts/coverage.sh
scripts/e2e.sh up --build --exit-code-from playwright
```

`scripts/ui-bundle.sh` builds crates/telemetry-ui/build in the Node image pinned in the Dockerfile and needs only Docker. The `check` and `coverage` jobs set `TINYOBSERVE_REQUIRE_UI=1`, so a missing bundle fails them instead of embedding the placeholder (ADR 0033). Without the bundle, local coverage falls below the floor.

The two `docker run` lines run the shellcheck job and lint the workflows in their upstream images, so neither tool needs installing. `scripts/oracle2.sh check` and `scripts/load-stack.sh check` are the rest of the shellcheck job: the first tests the oracle2 runner on inline fixtures, needs bash and jq, and never reaches oracle2; the second tests the load runner the same way and never starts the load stack.

The `coverage` job fails when workspace line coverage drops below `floor` in scripts/coverage.sh, and prints both values. The floor only goes up: when coverage rises, raise it to the highest half percent at or below the measured value (97.6% gives 97.5), never to the measured value itself, and never lower it to let a change pass. One-time local setup: `rustup component add llvm-tools` and `cargo install --locked cargo-llvm-cov@0.9.0`; the script also needs `jq`.

The `scripts/e2e.sh` line builds tinyobserve from the release Dockerfile and runs the browser tests, so it needs only Docker. Each checkout gets its own Compose project, so worktrees can run it at once without `-p`. Clean up with `scripts/e2e.sh down --rmi local`, which also removes the checkout's tinyobserve image.

The default features are `ui`, which serves the web UI, and `parquet`, the Parquet engine. Cfg-gated code must pass with default features, `--no-default-features` and `fault-injection`.

## CI-only jobs

- ci.yml `e2e` runs Playwright in the official image against tinyobserve built from the release Dockerfile. Locally it is the `scripts/e2e.sh` line in the Gate. CI builds the image first with a GitHub Actions layer cache, then runs the same script with `up --no-build`, in one job per browser; `e2e` is the required check that joins them (ADR 0020, ADR 0026, ADR 0029, ADR 0065). A new Playwright project must be added to that matrix, or CI does not run it. Tests live in e2e/tests/.
- A change to OTLP ingestion must keep e2e/tests/collector.spec.js passing. In the e2e stack a pinned OpenTelemetry Collector sends logs, metrics and traces to tinyobserve, and the spec reads each back through the query API. Run it with the `scripts/e2e.sh` line of the Gate.
- A change to the MCP server must keep e2e/tests/mcp.spec.js passing. In the e2e stack the spec runs a pinned MCP Inspector CLI against /mcp, checks each tool's input schema and call arguments with a pinned Ajv, then lists the tools and calls each one on seeded data. Run it with the `scripts/e2e.sh` line of the Gate.
- To update a PR that is behind main, run `gh pr update-branch <number>`. GitHub signs that merge commit, so it meets the signed-commit rule. It cannot resolve conflicts: then rebase the branch on origin/main, keep every commit signed, and push with `git push --force-with-lease=<branch>:<expected sha>`, so the history stays linear.
- release.yml jobs run on pull requests that touch Dockerfile, .dockerignore, deploy/, crates/, Cargo files, rust-toolchain.toml, cliff.toml, scripts/release-prepare.sh, scripts/ui-bundle.sh or the workflow itself. They cannot run locally: `build` step "Smoke test under systemd", `smoke-deb` step "Install, upgrade, remove and purge", `image` step "Smoke test the container and the Compose example". The `publish (dry run)` job runs scripts/release-prepare.sh, the publish job's no-secret steps, and never pushes or releases.
- A workflow `run:` step without `shell: bash` runs under `bash -e` with no pipefail, so a failing command before a pipe passes. Start a multi-command step with `set -euo pipefail`, and check `curl`'s exit status explicitly.

## Reload and startup changes

- A change to reload or startup behaviour needs a smoke test that proves the running service applied it: InvocationID unchanged (`systemctl show -p InvocationID --value tinyobserve`), the new content served, the journal line asserted. `--check` passing is not enough.
- Add it to release.yml `smoke-deb`. Copy the block "Reload applies [alerting] without a restart", or for a rejected reload the block "A reload that fails the config check is refused and the old dashboards stay".
- A new Config validation error is not a reload change: the block "A reload that fails the config check is refused and the old dashboards stay" already proves a refused reload under systemd. Cover the new error with `--check` and SIGHUP tests in-process.
- In-process coverage: crates/tinyobserve/tests/config.rs (for example `sighup_reloads_alerting_and_keeps_it_on_error`) and the `hangup`, `reload` and `signal` helpers in crates/tinyobserve/tests/alerting.rs.
- release.yml and docs/install.md quote log lines exactly. Grep both when you change a log line's text.

## Architecture

- Domain crates (telemetry, alerting) do no network or disk I/O and only declare ports. Adapters never depend on each other. Only the tinyobserve binary wires adapters to ports (0003).
- A context may use another context's domain, never its adapters (0003).
- Port futures are `+ Send`. Use cases are generic over ports, with no `dyn` (0003).
- Domain and adapter crates use typed `thiserror` errors. Only the binary uses `anyhow` (0003).
- OTLP types stay in telemetry-otlp, and domain crates have no prost derives. A storage adapter may encode its own private types with prost (0003).
- telemetry-api never depends on telemetry-ui or alerting. The binary injects them (0004, 0008).
- A Batch gets 200 only after its transaction commits. A dead storage thread ends the process (0010). A retried Batch is stored once (0016, 0032).
- Alert changes reach Connectors only through the notifications outbox (0013).
- Self-metrics go straight to the MetricStore (0014).
- Retention deletes whole day files (0011).
- Reload applies only `[alerting]` and `[[dashboards]]`. An invalid file keeps the running config (0002, 0024).
- When a decision changes, edit its ADR in place so that it states the current decision: git keeps the history. Never add an "Amended by" line or an ADR that amends another. Only a decision that no ADR covers gets the next number.
- Correct a fact that drifted, such as a quoted log line, in place too.

## Web UI

- crates/telemetry-ui is a SvelteKit app compiled to build/ and embedded by build.rs. The bundle is not committed (ADR 0033).
- Build it with `npm ci && npm run build` in crates/telemetry-ui (Node version in .nvmrc) or with `scripts/ui-bundle.sh`. Without it cargo embeds a placeholder page and warns. `TINYOBSERVE_REQUIRE_UI=1` makes that an error, and release builds set it.
- `cargo test -p tinyobserve-telemetry-ui` enforces the budget (all JS and CSS at most 300 KiB, first page load at most 150 KiB, from build/first-load.txt) and the source rules in src/: no `{@html}`, no HTML sinks, no `style=` attribute, no other host. Run it after building the bundle.
- The CSP allows the single inline bootstrap script by hash, computed at startup. Never add `'unsafe-inline'`.
- A change to the app sources adds or updates an e2e test that fails without it (ADR 0020), and the PR's Validation names that test.
- e2e tests select elements only by role, label or visible text, never by CSS class, id or attribute (ADR 0020).
- A design review drives the running app through the Playwright browser tools, which run in a container with host networking, so the app must be reachable on localhost. `scripts/localhost.sh` starts a seeded one and prints its URL and token; `scripts/localhost.sh down` removes it (e2e/README.md).

## Commits

- Conventional Commits: `type(scope): lowercase imperative summary`, with types feat, fix, test, docs, refactor, ci, chore.
- PR bodies have the sections `## Problem`, `## Behaviour` and `## Validation`.
- A change operators must act on when they upgrade carries a `BREAKING CHANGE:` footer. That footer appears in the release notes, which git-cliff generates from `cliff.toml`.
- Every commit is signed. Never pass `--no-gpg-sign`. Check signatures with `gh api repos/jdrouet/tinyobserve/commits/<sha> --jq .commit.verification.verified`; local verification has no allowed-signers file.
- To push to a contributor's fork, use `git push --force-with-lease=<branch>:<expected sha>`. The bare form fails, because the fork remote has no tracking ref.
