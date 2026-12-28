# Browser tests run Playwright in a Compose stack against the release image

The UI is tested in real browsers with Playwright. The tests live in `e2e/`, outside the Cargo workspace. One command runs them locally and in CI: `scripts/e2e.sh up --build --exit-code-from playwright`.

1. **Toolchain.** `@playwright/test` is pinned to an exact version with a lockfile. The suite runs in Chromium and Firefox (ADR 0028).
2. **Test toolchain only.** Nothing in `e2e/` is compiled into, served by or shipped with the binary, the image or the .deb. The Docker context is an allowlist and the deb assets are explicit. The binary embeds every UI asset and loads nothing from another host.
3. **One stack.** `e2e/compose.yaml` holds three services. `tinyobserve` is built from the release Dockerfile, on its builder path. It is a build from source, not the bytes of the release job. `collector` runs a pinned OpenTelemetry Collector that sends logs, metrics and traces to tinyobserve for e2e/tests/collector.spec.js (story #337). `playwright` runs Playwright Test in the official image. The Playwright image tag is pinned to the `@playwright/test` version, and CI checks that they match. The Collector and Playwright images are pinned by digest, so a re-pushed tag cannot change them (#357).
4. **Seeding in the suite.** The first test polls read-only probes until tinyobserve answers. It then posts each OTLP Batch once, through the real ingest path, and requires 200 with an empty body. An empty body means the whole Batch was accepted. Every timestamp is relative to the current time, so the data stays inside the default time ranges.
5. **The default network.** The services share the Compose default network, and Playwright reaches tinyobserve by its service name. The e2e config listens on `0.0.0.0` and no port is published on the host. The Collector joins the same way. The MCP Inspector is not a service: a one-shot container would abort `up --exit-code-from` when it exits, so e2e/tests/mcp.spec.js runs the pinned Inspector CLI inside `playwright` against /mcp (story #338).
6. **Fresh data.** The data directory is a tmpfs, so every start begins empty.
7. **A script runs Compose.** `scripts/e2e.sh` runs `docker compose -f e2e/compose.yaml` and sets `E2E_USER` to the caller's uid and gid, so `playwright` writes no root-owned files (#350). It also gives each checkout its own Compose project, named from a checksum of its path, so worktrees can run at once (#354). `COMPOSE_PROJECT_NAME` overrides the name. A bare `docker compose` for this file fails on the `E2E_USER` guard, because Compose interpolates it for all commands.
8. **Selectors.** Tests use only roles, labels and visible text.
9. **CI: one job per browser.** The browser tests were the slowest part of CI when one job ran Chromium and then Firefox with one worker. `e2e (chromium)` and `e2e (firefox)` each build the release image, start their own stack and run their projects with one worker. The `collector` and `mcp` projects use no browser and run once, in the Chromium job. CI passes its projects to Playwright through `E2E_ARGS`. The local command runs every project.
10. **CI: `e2e` stays the required check.** It is a job that passes only if both browser jobs succeed, so branch protection does not change. It runs even when they fail or are cancelled, because GitHub counts a skipped required check as passed.
11. **CI builds the image first.** Each browser job builds the release image with `docker/build-push-action` and a GitHub Actions layer cache in `mode=max`, then runs the script with `up --no-build` and `COMPOSE_PROJECT_NAME=e2e`, so Compose uses the image built before (#349). While the build context is unchanged (Cargo files, toolchain, crates) and a matching cache entry is available to the run, the builder layers come from the cache. A failed cache upload does not fail the job.

Consequences:

- Contributors need Docker only. They need no Rust toolchain and no Node, and the host glibc does not matter.
- The builder keeps the cargo registry and target directory in BuildKit cache mounts (#367), so a persistent local builder reuses compiled dependencies after a source edit. Cache mounts are not exported, so CI compiles cold whenever the builder layers miss the layer cache.
- The suite sees the same binary layout, user and config path as an installed container.
- The CI jobs depend on the Compose project name and the image tag `e2e-tinyobserve` staying in step.
- When the layer cache does not match, the image is compiled twice, which costs runner minutes but no waiting time.
- A new Playwright project must be added to the matrix in ci.yml, or CI does not run it.
- Pinned packages and images need updates.
- The tests depend on the UI copy, so a wording change can break them.

## Considered Options

- **Node only, with `node:test` and the DevTools protocol by hand**: rejected. It is more code and has no auto-waiting.
- **Rust headless-browser crates** (`chromiumoxide`, `headless_chrome`, `fantoccini` with chromedriver): rejected. They keep one toolchain, but they add heavy async dependencies to the workspace lockfile and to the `check` build, and their locators are weaker.
- **Puppeteer**: rejected. It has no built-in role or label locators.
- **Cypress**: rejected. It is heavier and runs on Electron.
- **JSON seeding or a fixture data directory**: rejected. Both skip the ingest path, and the SQLite layout can drift from the fixture.
- **A one-shot seed service**: rejected. When it exits, `up --exit-code-from` aborts the stack.
- **A seed build stage and a derived Playwright image**: rejected. It adds an image to build and keep in step, and the suite can already post Batches itself.
- **Host-built binaries run in the Playwright image**: rejected. The host glibc can be newer than the image, so a binary can fail to start.
- **Playwright sharing the network namespace of tinyobserve**: rejected. Services would depend on each other's lifecycle, and later services could not reach tinyobserve by name.
- **`cache_from` and `cache_to` in `compose.yaml`**: rejected. The `gha` backend needs the Actions runtime, and the default Docker driver cannot export a cache, so local runs break.
- **A fixed `E2E_USER` default**: rejected. Compose cannot run `id`.
- **`chown` on exit**: rejected. It needs root in the container, an interrupted run leaves root-owned files, and it does not fix #354.
- **Project names from the directory basename**: rejected. Two checkouts can share a basename, and a basename can hold uppercase letters, which Compose rejects.
- **More workers in one job**: rejected. The tests share one server, and some of them are sensitive to load (#565).
- **One build job that hands the image to both browser jobs**: rejected. They would wait for the same build and also for the upload and download.
