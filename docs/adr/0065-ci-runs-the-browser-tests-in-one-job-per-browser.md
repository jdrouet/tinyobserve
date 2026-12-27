# CI runs the browser tests in one job per browser

Amends ADR 0020 and ADR 0029: the `e2e` check joins two jobs, and each of them builds the image.

The browser tests were the slowest part of CI, because one job ran Chromium and then Firefox, with one worker.

1. **One job per browser.** `e2e (chromium)` and `e2e (firefox)` each build the release image, start their own stack and run their projects with one worker. The `collector` and `mcp` projects use no browser and run once, in the Chromium job.
2. **`e2e` stays the required check.** It is a job that passes only if both browser jobs succeed, so branch protection does not change. It runs even when they fail or are cancelled, because GitHub counts a skipped required check as passed.
3. **The local command does not change.** `scripts/e2e.sh up --build --exit-code-from playwright` still runs every project. CI passes its projects to Playwright through `E2E_ARGS`.

Consequences:

- A new Playwright project must be added to the matrix in ci.yml, or CI does not run it.
- When the layer cache does not match, the image is compiled twice, which costs runner minutes but no waiting time.

## Considered Options

- **More workers in one job**: rejected. The tests share one server, and some of them are sensitive to load (#565).
- **One build job that hands the image to both**: rejected. The browser jobs would wait for the same build and also for the upload and download.
