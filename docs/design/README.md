# tinyobserve design docs

The web UI is a SvelteKit app compiled into the binary (ADR 0033). It loads nothing from another host.

- `design-system.md`: the design system. Tokens for light and dark, type, density, components, severity, the app shell, and the accessibility and writing rules. Every screen uses it.
- `sign-in-and-shell.md`: session check, sign-in, sign-out and the shell around the pages.
- `logs-page.md`, `metrics-page.md`, `traces-page.md`, `dashboards-page.md`: the page specs. They were written for the hand-written UI. Their behaviour still holds, but `design-system.md` overrides their tokens and asset details (see the note under each title).

## Constraints

- Sources are in `crates/telemetry-ui/src`, JavaScript and Svelte only, with no TypeScript. The bundle is built by the npm build (`scripts/ui-bundle.sh` in CI and the Dockerfile) and embedded by `build.rs`. Without a bundle, cargo embeds a placeholder page (ADR 0033).
- Size: all built JS and CSS together stay within 300 KiB uncompressed, and the first page load within 150 KiB. The `bundle_stays_within_budget` test in `crates/telemetry-ui/src/lib.rs` enforces both on the embedded bundle (#87 decision 4).
- CSP: `default-src 'self'`, plus `script-src` with the hash of the one inline bootstrap script. There is no `'unsafe-inline'`, so `src/` holds no `style=`, no `{@html}` and no HTML sink. A test in `lib.rs` scans the sources for them. `design-system.md` lists the Svelte features this rules out.
- No web fonts, icon fonts or CDN. Use system font stacks, and text labels instead of icons.
- Charts: uPlot 1.6.32 from npm, wrapped in a Svelte component (#87 decision 6). It is no longer vendored.
- The UI supports current Firefox and Chrome. Safari and mobile browser engines are not supported (ADR 0028).
- The page works from 320 CSS px wide up to wide desktop screens, and at 200% zoom.
- Native HTML first: `<form>`, `<details>`/`<summary>`, `<select>`, `<input type="datetime-local">`, `<datalist>`.
- A change to the UI adds or updates an e2e test that fails without it (ADR 0020). On `ui/svelte`, only the specs in the `ported` list of `e2e/playwright.config.js` run.
