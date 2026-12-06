# tinyobserve design system

Note: round 2 (2026-12-06) replaced the round-1 look (top header, 14 px base, cobalt accent, 32 px controls) with the Rack Front Panel direction after the PO review on #461.

The visual system of the SvelteKit web UI (ADR 0033, #87, #461). Every page uses these tokens, components and rules. A raw color, size, spacing or duration value in a rule is a defect: add a token here first.

## Direction

The UI is the front panel of the operator's own rack. A graphite rail holds the navigation, data sits in 24 px rows, state shows as an LED dot plus a word, and every other pixel goes to data. The PO's "Datadog-like" means density and workflows only: compact rows, small type, tight spacing, many data points per screen. It is tinyobserve's own look, with no vendor branding, logos, palette or exact layout copy.

- Rail: graphite `#17191d`, the same in both themes, 176 px wide on wide screens, a 40 px top bar plus a row of tabs on narrow ones.
- Data surface: white in light, `#121418` in dark. Hairline 1 px dividers, 2 to 3 px radii, no shadows, no gradients.
- Silk-screen labels: 11 px uppercase with `+0.04em` tracking, used only for section and column labels.
- State: a 6 px LED dot plus a word. Green ok, amber warn, red error, teal info, grey low.
- One accent, cable blue (`#2f6fde` light, `#7ea6ff` dark and on the rail). It appears only on the current nav item, the primary action, focus, and the current (selected) row or text selection. Links, chart lines and borders never use it.
- Fixed cells: columns never move or resize between states. A state change restyles a row in place. Time is the first column, with the same width and format on every page. Numbers use tabular figures.
- Series colors are fixed named slots: slot n is always the nth series of a chart, on every page.
- Motion: 120 ms color transitions only, none under reduced motion.

Color strategy: restrained. A cool neutral ramp, one accent, and the state set.

## Theme

- The theme follows `prefers-color-scheme`. There is no manual toggle in scope.
- `:root` has `color-scheme: light dark`. The light values and the rail (chrome) values are declared on `:root`. The dark values override the data-surface tokens inside `@media (prefers-color-scheme: dark) { :root { ... } }`. The chrome tokens are not overridden: the rail is the same in both themes.
- `app.html` carries `<meta name="color-scheme" content="light dark">`. The canvas is then dark before the stylesheet loads, so a dark-theme user sees no white flash.

## Color tokens

app.css declares only the tokens the shipped pages use; a page story adds the tokens it needs from these tables.

### Data surface

| Token | Light | Dark | Use |
|---|---|---|---|
| `--color-bg` | `#ffffff` | `#121418` | Data surface, page and input background, toolbar, sign-in panel |
| `--color-surface` | `#f4f5f7` | `#1a1d22` | Row hover, open row, notices |
| `--color-surface-strong` | `#e8eaee` | `#23272e` | Pressed secondary button, details panel inside an open row |
| `--color-divider` | `#dde0e5` | `#2c3038` | Hairlines between rows and regions, toolbar bottom edge (decorative, no contrast requirement) |
| `--color-border` | `#7b828c` | `#6c737e` | Input, select and secondary button borders (UI component, 3:1) |
| `--color-text` | `#16181c` | `#e3e6ea` | Body text, data, links |
| `--color-text-muted` | `#5a616b` | `#9aa1ab` | Silk-screen labels, column headers, hints, secondary values |
| `--color-accent` | `#2f6fde` | `#7ea6ff` | Primary button background. Never text on the data surface |
| `--color-accent-hover` | `#2457b5` | `#a3bfff` | Primary button hover and active |
| `--color-on-accent` | `#ffffff` | `#121418` | Text on `--color-accent` and `--color-accent-hover` |
| `--color-accent-subtle` | `#e8effc` | `#1d2a45` | Selected row background, `::selection` background |
| `--color-focus` | `#2f6fde` | `#7ea6ff` | Focus ring. The rail overrides it with `--color-chrome-accent` |
| `--color-danger` | `#b3261e` | `#ff8a7e` | Field error text, invalid input border, error panel and shell alert border |
| `--color-danger-subtle` | `#fcefed` | `#2a1617` | Error panel and shell alert background |
| `--color-ok` | `#18743a` | `#5fd08a` | OK LED and word |
| `--color-sev-low` | `#5a616b` | `#9aa1ab` | Low LED and word: TRACE, DEBUG, UNSET |
| `--color-sev-info` | `#0b6a85` | `#5cc6e2` | Info LED and word (teal, kept apart from the accent) |
| `--color-sev-warn` | `#8a5100` | `#f0b44c` | Warn LED and word |
| `--color-sev-error` | `#b3261e` | `#ff8a7e` | Error LED and word, FATAL badge background |
| `--color-on-sev-error` | `#ffffff` | `#121418` | FATAL badge text and dot |
| `--color-series-1` | `#1f55c6` | `#86a8ff` | Chart line, slot 1 |
| `--color-series-2` | `#b45309` | `#f0b45a` | Chart line, slot 2 |
| `--color-series-3` | `#0f766e` | `#2dd4bf` | Chart line, slot 3 |
| `--color-series-4` | `#a21caf` | `#f0abfc` | Chart line, slot 4 |
| `--color-series-5` | `#6d28d9` | `#c4b5fd` | Chart line, slot 5 |
| `--color-series-6` | `#4d7c0f` | `#a3e635` | Chart line, slot 6 |
| `--color-series-7` | `#b91c1c` | `#ff8a80` | Chart line, slot 7 |
| `--color-series-8` | `#57534e` | `#d6d3d1` | Chart line, slot 8 |
| `--color-grid` | `#dde0e5` | `#2c3038` | Chart grid lines (decorative) |

`--color-ok` moved from round 1's `#1b7a3a` to `#18743a` (same hue, slightly darker): the old value measured 4.48:1 on the new light `--color-surface-strong`.

### Rail (chrome), both themes

| Token | Value | Use |
|---|---|---|
| `--color-chrome` | `#17191d` | Rail and narrow top bar background |
| `--color-chrome-text` | `#eceef1` | Wordmark, current nav item, Sign out text |
| `--color-chrome-muted` | `#a4abb5` | Other nav items |
| `--color-chrome-hover` | `#25282e` | Nav item hover and current background, Sign out hover, rail hairlines (wordmark bottom edge, rail edge, tab row top edge) |
| `--color-chrome-border` | `#6c737e` | Sign out button border (3:1) |
| `--color-chrome-accent` | `#7ea6ff` | Current nav indicator bar, focus ring inside the rail |

### Measured contrast

WCAG 2.x relative luminance, light / dark. Text needs 4.5:1. UI components, focus rings, LED dots and chart lines need 3:1. Chrome pairs are the same in both themes.

| Pair | Light | Dark |
|---|---|---|
| text on bg / surface / surface-strong / accent-subtle | 17.77 / 16.29 / 14.76 / 15.39 | 14.73 / 13.50 / 11.97 / 11.42 |
| text-muted on bg / surface / surface-strong / accent-subtle | 6.26 / 5.73 / 5.19 / 5.42 | 7.08 / 6.49 / 5.75 / 5.49 |
| on-accent on accent / accent-hover | 4.72 / 6.76 | 7.71 / 10.06 |
| accent or focus on bg / surface / surface-strong (component) | 4.72 / 4.33 / 3.92 | 7.71 / 7.07 / 6.27 |
| focus on accent-subtle (component) | 4.09 | 5.98 |
| danger on bg / surface / danger-subtle | 6.54 / 5.99 / 5.82 | 8.07 / 7.39 / 7.50 |
| text on danger-subtle | 15.83 | 13.69 |
| ok on bg / surface / surface-strong / accent-subtle | 5.84 / 5.35 / 4.85 / 5.05 | 9.55 / 8.75 / 7.76 / 7.40 |
| sev-info on bg / surface / surface-strong / accent-subtle | 6.15 / 5.64 / 5.11 / 5.33 | 9.33 / 8.55 / 7.59 / 7.24 |
| sev-warn on bg / surface / surface-strong / accent-subtle | 6.45 / 5.91 / 5.35 / 5.58 | 9.95 / 9.12 / 8.09 / 7.72 |
| sev-error on bg / surface / surface-strong / accent-subtle | 6.54 / 5.99 / 5.43 / 5.66 | 8.07 / 7.39 / 6.56 / 6.25 |
| sev-low on bg / surface / surface-strong / accent-subtle | 6.26 / 5.73 / 5.19 / 5.42 | 7.08 / 6.49 / 5.75 / 5.49 |
| on-sev-error on sev-error | 6.54 | 8.07 |
| border on bg / surface / surface-strong (component) | 3.88 / 3.56 / 3.22 | 3.86 / 3.53 / 3.13 |
| series 1 to 8 on bg (lowest) | 4.99 | 7.95 |
| series 1 to 8 on surface (lowest) | 4.58 | 7.29 |
| chrome-text on chrome / chrome-hover | 15.14 / 12.71 | same |
| chrome-muted on chrome / chrome-hover | 7.60 / 6.38 | same |
| chrome-border on chrome (component) | 3.68 | same |
| chrome-accent on chrome / chrome-hover (indicator, focus) | 7.36 / 6.18 | same |

Every pair passes in both themes. Re-measure if a value changes. Rules that follow from the table:

- The light accent is 4.33:1 on `--color-surface`, so it is never text. It is a fill (primary button) or a ring (focus, 3:1). This is why links use `--color-text`.
- Do not put text in a series color on `--color-surface-strong` in light (series 2 and 6 drop to 4.2).
- In dark, the rail and the data surface differ by only 1.05:1. The rail's 1 px edge separates them (decorative): `--color-divider` in dark (block-end border in narrow, inline-end border in wide), `--color-chrome-hover` in light.

## Typography

System stacks only. No web font, no icon font, nothing from another host.

| Token | Value | Use |
|---|---|---|
| `--font-sans` | `system-ui, -apple-system, "Segoe UI", Roboto, "Helvetica Neue", Arial, sans-serif` | Everything that is not data |
| `--font-mono` | `ui-monospace, SFMono-Regular, Menlo, Consolas, "Liberation Mono", monospace` | Data only: timestamps, log bodies, attribute values, IDs, metric values, severity words, the token input |
| `--text-xs` | `0.6875rem` (11 px) | Silk-screen labels (section and column labels), severity words |
| `--text-sm` | `0.75rem` (12 px) | Data rows, field labels, hints, field errors, status line, narrow tabs |
| `--text-md` | `0.8125rem` (13 px) | Base size of `body`: UI text, inputs, buttons, rail nav, wordmark, notices |
| `--text-lg` | `0.875rem` (14 px) | `<h2>` section headings |
| `--text-xl` | `0.9375rem` (15 px) | `<h1>` in the toolbar, sign-in title |
| `--text-value` | `2rem` | The number of a Dashboard value tile (the dashboards story may re-specify it) |
| `--leading` | `1.5` | Prose: intro paragraphs, notices |
| `--leading-tight` | `1.25` | Rows, controls, headings, labels |
| `--tracking-label` | `0.04em` | Silk-screen labels only |
| `--weight-regular` | `400` | Body, data |
| `--weight-medium` | `500` | Field labels, nav items, silk-screen labels, secondary buttons |
| `--weight-bold` | `600` | Headings, wordmark, primary button, current nav item, WARN/ERROR/FATAL words |

- Sizes are in `rem` and the root size is left to the browser, so the user's text size setting applies. Pixel values above assume the 16 px default.
- `body`: `--font-sans`, `--text-md`, `--leading`, `--color-text` on `--color-bg`, and `font-variant-numeric: tabular-nums`, so every number lines up in its column (`--font-mono` is tabular already).
- Headings use `text-wrap: balance` and `overflow-wrap: anywhere` (a 200-character Dashboard title must wrap in the toolbar, not overflow).
- Silk-screen label (class `.label`, and `<th scope="col">`): `--text-xs`, uppercase, `--tracking-label`, `--weight-medium`, `--color-text-muted`, `--leading-tight`. Only for section and column labels. Never on buttons, field labels, headings or nav items. No kicker above a heading.
- Inputs use `--text-md`. iOS Safari zooms in on inputs below 16 px, but Safari is not supported (ADR 0028).

## Space, size and shape

The spacing scale is a 4 px grid.

| Token | Value | Use |
|---|---|---|
| `--space-1` | `0.25rem` (4) | Label to control, LED dot to word, toolbar block padding, cell block padding |
| `--space-2` | `0.5rem` (8) | Cell and input inline padding, gap between toolbar controls, notice inline padding, narrow top bar end padding |
| `--space-3` | `0.75rem` (12) | Button and nav item inline padding, toolbar and content inline padding, gap between regions |
| `--space-4` | `1rem` (16) | Sign-in panel padding and gaps |
| `--space-5` | `1.5rem` (24) | Narrow sign-in panel top margin |
| `--space-6` | `2rem` (32) | Large separations (empty-state blocks) |
| `--space-7` | `4rem` (64) | Wide sign-in panel top margin |
| `--row-h` | `1.5rem` (24 px); `2.75rem` (44 px) under `@media (pointer: coarse)` | Minimum height of a data row (the row module) |
| `--control-h` | `1.75rem` (28 px); `2.75rem` (44 px) under `@media (pointer: coarse)` | Height of buttons, inputs, selects and rail nav items; minimum width of buttons |
| `--tab-h` | `2rem` (32 px); `2.75rem` (44 px) under `@media (pointer: coarse)` | Height of a narrow nav tab |
| `--toolbar-h` | `2.25rem` (36 px) | Minimum height of the page toolbar; height of the rail wordmark cell, so both bottom edges line up |
| `--header-h` | `2.5rem` (40 px) | Narrow top bar height |
| `--rail-w` | `11rem` (176 px) | Wide rail width, border included |
| `--measure` | `40rem` | Maximum width of prose (notices, empty states, intro text) |
| `--card-max` | `20rem` (320 px) | Width of the sign-in panel |
| `--led-size` | `0.375rem` (6 px) | LED dot diameter |
| `--radius-sm` | `0.125rem` (2 px) | Badges, LED-adjacent fills, inputs inside rows |
| `--radius` | `0.1875rem` (3 px) | Inputs, buttons, panels, notices |
| `--border-width` | `1px` | Every border and divider |
| `--focus-width` | `2px` | Focus ring width |
| `--focus-offset` | `2px` | Focus ring offset |
| `--indicator` | `2px` | Current nav item bar |
| `--z-header` | `10` | Sticky toolbar; the skip link uses `calc(var(--z-header) + 1)` |
| `--opacity-stale` | `0.6` | Previous results while a new request runs; a disabled control |

Data pages use the full width of the data surface: there is no maximum content width. Prose keeps `--measure`.

The page-specific tokens of the old system keep their names and values until each page story re-specifies them: `--chart-height` (`15rem`, `20rem` from `48rem` up), `--chart-line` (`2px`), `--bar-height` (`0.5rem`), `--bar-min` (`2px`), `--indent` (`0.75rem`), `--indent-cap` (`4`, `16` from `48rem` up).

No shadows and no gradients. Depth comes from surface steps and 1 px hairlines.

## Breakpoint and density

- One layout breakpoint: `60rem` (960 px). Below it is the narrow layout (phones, tablets in portrait, and a 1280 px desktop at 200% zoom, which is 640 CSS px). At or above it is the wide layout with the rail. Write CSS mobile first and add wide rules in `@media (min-width: 60rem)`.
- Density follows the pointer, not the width: `@media (pointer: coarse)` raises `--control-h`, `--row-h` and `--tab-h` to 44 px. A desktop at 200% zoom keeps compact controls; a phone gets touch-size targets. The 24 px WCAG 2.2 minimum (2.5.8) holds everywhere: the smallest target is a 24 px row.
- The layout works from 320 px wide and at 200% zoom with no horizontal page scroll. Long unbroken text (IDs, URLs, JSON) uses `overflow-wrap: anywhere`. A wide data table may scroll inside its own region, never the page.

## Motion

- `--duration-fast`: `120ms`. `--ease`: `cubic-bezier(0.2, 0, 0, 1)`.
- Motion is limited to `background-color`, `color` and `border-color` transitions on hover and press of buttons, nav items and rows, at `--duration-fast` `--ease`. Nothing moves, scales or fades in. A state change restyles a row in place; it never moves the grid.
- `@media (prefers-reduced-motion: reduce)`: `transition: none` on everything (one global rule).
- The delayed reveal of "Checking your session…" (see `sign-in-and-shell.md`) is a `visibility` step, not motion, and stays under reduced motion.
- Motion is CSS only. Svelte `transition:`, `in:`, `out:` and `animate:` directives are not used.

## Browser surfaces

- `::selection`: `--color-accent-subtle` background, `--color-text` text.
- `:root`: `accent-color: var(--color-accent)` (checkboxes, radios: the checked state is the control's own action color), `caret-color: var(--color-accent)` (the caret marks focus).
- Scroll regions: `scrollbar-color: var(--color-border) transparent`.
- Links: `--color-text`, underlined, `text-underline-offset: 0.15em`. Nav items are the only links without an underline. Links are told apart by the underline, not by color.

## CSP and markup rules

The CSP is `default-src 'self'` with only the hashed bootstrap script (ADR 0033). These follow from it:

- No `style=` attribute and no Svelte `style:` directive. State shows through classes, `[hidden]`, `aria-*` and `data-*` attributes styled in CSS.
- No `<style>` in `<svelte:head>` and no compiler option that injects CSS at runtime (`css: "injected"`). Component `<style>` blocks are fine: the build extracts them to files.
- No `{@html}`, no images or fonts by `data:` URL (`assetsInlineLimit: 0` already), no request to another host.
- `[hidden] { display: none !important; }` is global.
- SvelteKit's `#svelte-announcer` gets the `.visually-hidden` declarations in the global stylesheet, so it stays available to screen readers, and the build removes its inline style (ADR 0035).
- The global stylesheet (tokens, base, components below) is one file imported by the root layout. It is part of the first load, so keep it near its current size (about 10 KiB); the budget is 150 KiB for the first load and 300 KiB for all JS and CSS (#87 decision 4), enforced by `cargo test -p tinyobserve-telemetry-ui`.
- No icons. The LED dot is a CSS `::before` circle, not an image.

## Components

Shared primitives are global classes in the one global stylesheet, so pages stay consistent without a component per element. Pages add Svelte components for their own structures.

| Component | Markup | Spec |
|---|---|---|
| Primary button | `<button class="button-primary">` | `--color-accent` background, `--color-on-accent` text, `--weight-bold`, `--text-md`, height `--control-h`, inline padding `--space-3`, `--radius`, no visible border. Hover and active: `--color-accent-hover`. One per view. |
| Secondary button | `<button class="button">` | `--color-bg` background, `--color-text` text, `--weight-medium`, 1 px `--color-border`, same size as primary. Hover: `--color-surface`. Active: `--color-surface-strong`. |
| Rail button | `<button class="button-chrome">` | Transparent background, `--color-chrome-text` text, 1 px `--color-chrome-border`, `--weight-medium`, same size. Hover and active: `--color-chrome-hover` background. Only in the rail and the narrow top bar. |
| Busy button | Any button with `aria-busy="true"` | Text changes to the busy label ("Signing in…"). The handler ignores presses while busy. Do not set `disabled`: it drops focus. No spinner. |
| Field | `<div class="field">` with `<label>`, the control, optional `<p class="hint" id>` | Label above the control, `--text-sm`, `--weight-medium`, `--color-text`, gap `--space-1`. Hint `--text-sm`, `--color-text-muted`, linked with `aria-describedby`. Never a placeholder as the label. Field labels are sentence case, not silk-screen. |
| Text input, select | `<input>`, `<select>` | Height `--control-h`, inline padding `--space-2`, `--color-bg` background, 1 px `--color-border`, `--radius`, `--text-md`. Data inputs (token, attribute keys, IDs) use `--font-mono`. |
| Field error | `<p class="field-error" id role="alert">` after the control | Always rendered, empty when there is no error, so filling it is announced. `--text-sm`, `--color-danger`. Text starts with "Error: ". On error the control gets `aria-invalid="true"`, a `--color-danger` border, and the error id in `aria-describedby`. To repeat the same error, clear the text first, then set it. |
| Notice | `<div class="notice">` | Neutral information. `--color-surface` background, 1 px `--color-divider`, `--radius`, padding `--space-1` `--space-2`, `--text-md`, `--leading`, max width `--measure`. |
| Error panel | `<div class="error-panel" role="alert">` with `<h2 tabindex="-1">`, one `<p>`, optional button | `--color-danger-subtle` background, 1 px `--color-danger` border on all sides, `--radius`, padding `--space-3`, gap `--space-2`, max width `--measure`. Heading `--text-md` `--weight-bold` `--color-text`. |
| Status line | `<p class="status" role="status">` | Polite live region for loading and result counts. `--text-sm`, `--color-text-muted`. One per page, in the toolbar or directly under it. |
| Silk-screen label | `<span class="label">`, `<th scope="col">` | See Typography. Column headers are left aligned, numbers right aligned, height `--row-h`, 1 px `--color-divider` bottom border. |
| LED state | `<span class="led led-warn">WARN</span>` | See LED state below. |
| Data row | Page-defined (`<li>`, `<tr>`, `<summary>`) | Min height `--row-h`, padding `0` `--space-2` (cells), `--text-sm`, `--leading-tight`, items centered vertically, 1 px `--color-divider` bottom border. First column is time, in `--font-mono`, fixed width. Hover `--color-surface`. Open `--color-surface`. Selected `--color-accent-subtle` plus `aria-selected` or `aria-current`. No colored side border. A state change restyles the row in place: no column changes width. |
| Visually hidden | `.visually-hidden` | `position: absolute; width: 1px; height: 1px; margin: -1px; padding: 0; overflow: hidden; clip-path: inset(50%); white-space: nowrap;` |
| Skip link | `<a class="skip-link" href="#content">` | Visually hidden until focused. On focus: fixed at `--space-1` from the top-left, `z-index: calc(var(--z-header) + 1)`, `--color-bg` background, `--color-text` text, 1 px `--color-border`, `--radius`, height `--control-h`, inline padding `--space-3`, focus ring in `--color-chrome-accent` (it sits over the rail). |
| Focus target | `[tabindex="-1"]` (headings, status, `<main>`) | No focus ring when focused from script: `[tabindex="-1"]:focus { outline: none; }`. |

Every interactive element has these states:

- Focus: `:focus-visible { outline: var(--focus-width) solid var(--color-focus); outline-offset: var(--focus-offset); }`. Never remove it without this replacement. The rail (`.shell-header`) sets `--color-focus: var(--color-chrome-accent)` so the ring shows on graphite.
- Hover and active: as in the table, through `--duration-fast` color transitions only.
- Disabled: avoid. Prefer a working control that explains what is wrong when used, or a busy label. If a control must be disabled, use the `disabled` attribute and `opacity: var(--opacity-stale)`.
- Loading: the status line says so. Previous results stay at `--opacity-stale` with `aria-busy="true"` on their container. No spinner in the middle of content.

## LED state

State is a dot plus a word, so color is never the only cue.

- `.led`: `display: inline-flex; align-items: center; gap: var(--space-1)`, `--leading-tight`. `::before` is the dot: empty content, `--led-size` square, `border-radius: 50%`, `background: currentColor`, `flex: none`.
- The modifier sets `color`, so the dot and the word share it: `.led-ok` `--color-ok`, `.led-info` `--color-sev-info`, `.led-warn` `--color-sev-warn` + `--weight-bold`, `.led-error` `--color-sev-error` + `--weight-bold`, `.led-low` `--color-sev-low`.
- Every state color passes 4.5:1 as text and 3:1 as a dot on `--color-bg`, `--color-surface`, `--color-surface-strong` and `--color-accent-subtle` (table above).
- LED colors are for state only. Nothing decorative uses them.

## Severity

Severity is an LED state with an uppercase word in `--font-mono` `--text-xs`: `<span class="led sev led-error">ERROR</span>`. `.sev` gives the cell a fixed width of `calc(var(--led-size) + var(--space-1) + 5ch)`, so the column never changes width between rows.

| `severity_number` | Word | Style |
|---|---|---|
| 0 | `severity_text` in uppercase, cut to 5 characters, or `UNSET` when empty | `.led-low` |
| 1 to 4 | `TRACE` | `.led-low` |
| 5 to 8 | `DEBUG` | `.led-low` |
| 9 to 12 | `INFO` | `.led-info` |
| 13 to 16 | `WARN` | `.led-warn` |
| 17 to 20 | `ERROR` | `.led-error` |
| 21 to 24 | `FATAL` | `.led-fatal`: `--color-sev-error` background, `--color-on-sev-error` text and dot, `--weight-bold`, inline padding `--space-1`, `--radius-sm` |

The ranges are the OpenTelemetry severity numbers and match the `min_severity` values of the search API.

## App shell

The root layout renders the shell around every signed-in page. The sign-in, session-check and session-check-failed views use the same chrome with the wordmark only. States, copy and focus are in `sign-in-and-shell.md`.

```html
<a class="skip-link" href="#content">Skip to content</a>
<header class="shell-header">
  <span class="wordmark">tinyobserve</span>
  <nav class="shell-nav" aria-label="Pages">
    <a href="/" aria-current="page">Logs</a> <a href="/metrics">Metrics</a>
    <a href="/traces">Traces</a> <a href="/dashboards">Dashboards</a>
  </nav>
  <button type="button" class="button-chrome">Sign out</button>
</header>
<div class="shell-alert" role="alert"></div>   <!-- sign-out failure only -->
<main id="content" class="page" tabindex="-1">
  <div class="page-head"><h1 tabindex="-1">Logs</h1> [page controls] </div>
  page content
</main>
```

The `<header>` stays a `<header>` in both layouts: it is the site banner (wordmark, navigation, Sign out), so `<aside>` (complementary) would be the wrong landmark. The wordmark is text only; the favicon image is not repeated in it.

### Wide (60rem and up)

```
+-------------+------------------------------------------------------------------+
| tinyobserve | Logs                                      [page controls, right] |  36 px: wordmark cell | toolbar
|-------------|------------------------------------------------------------------|  both bottom edges line up
|#Logs        | 12:04:01.123  * ERROR  checkout  payment declined                |  24 px rows
| Metrics     | 12:04:00.982  * INFO   api       GET /orders 200                 |
| Traces      | ...                                                              |
| Dashboards  |                                                                  |
|             |                                                                  |
|             |                                                                  |
|[ Sign out ] |                                                                  |
+-------------+------------------------------------------------------------------+
  176 px rail     data surface (full width)
```

- Rail (`.shell-header`): `position: fixed`, `inset-block: 0`, `inset-inline-start: 0`, width `--rail-w` (border included), `--color-chrome` background, 1 px `--color-chrome-hover` end border, `display: flex; flex-direction: column`, `overflow-y: auto`, block-end padding `--space-2`. `body` gets `padding-inline-start: var(--rail-w)`, so the alert and `<main>` start at the rail's edge.
- Wordmark cell: height `--toolbar-h`, inline padding `--space-3`, 1 px `--color-chrome-hover` bottom border, "tinyobserve" in `--font-sans`, `--text-md`, `--weight-bold`, `--color-chrome-text`, centered vertically. Plain text, not a link (Logs is one item away).
- Nav: a column with no gap and block padding `--space-2`. Each link fills the rail width, height `--control-h`, inline padding `--space-3`, `--text-md`, `--weight-medium`, `--color-chrome-muted`, no underline, `border-inline-start: var(--indicator) solid transparent`. Hover: `--color-chrome-hover` background, `--color-chrome-text`. Current (`aria-current="page"`): `--color-chrome-hover` background, `--color-chrome-text`, `--weight-bold`, and the start border in `--color-chrome-accent`. The bold weight and the background are the cues that do not rely on the accent.
- Sign out: rail button at the bottom (`margin-block-start: auto`), inline margin `--space-2`, so it is 160 px wide.
- The nav focus ring is drawn inside the link (`outline-offset: calc(-1 * var(--focus-width))`) so the rail edge does not clip it.

### Narrow (below 60rem, including 320 px phones)

```
+------------------------------------+
| tinyobserve            [Sign out]  |  40 px top bar, --color-chrome
+------------------------------------+  1 px --color-chrome-hover
|  Logs  | Metrics | Traces | Dashbo.|  32 px tabs (44 px coarse), 4 equal cells
|  ====  |         |        |        |
+------------------------------------+
| Logs        [page controls, wrap]  |  toolbar
| content                            |
```

- The header is in normal flow, not fixed or sticky (screen height matters more than reach on a phone). Grid areas `"wordmark signout" "nav nav"`, columns `1fr auto`, `--color-chrome` background.
- Row 1: height `--header-h`. Wordmark inline padding `--space-3`. Sign out (28 px, or 44 px coarse) with inline end margin `--space-2`. With a coarse pointer the row grows to fit the 44 px button.
- Tabs: `display: grid; grid-template-columns: repeat(auto-fit, minmax(5rem, 1fr))`, 1 px `--color-chrome-hover` top border. Each link fills its cell, centered text, height `--tab-h`, `--text-sm`, inline padding `--space-1`, `border-block: var(--indicator) solid transparent`. Current: bottom border `--color-chrome-accent`, `--color-chrome-text`, `--weight-bold`, `--color-chrome-hover` background. At 320 px this gives four 80 px cells in one row, and "Dashboards" in bold 12 px fits. With a larger text size the cells wrap to two rows instead of overflowing. No hamburger menu.
- All four labels are written out ("Dashboards" too); the sketch abbreviates for width only.

### Toolbar and content

- `<main id="content" class="page" tabindex="-1">`: no padding of its own, full width of the data surface. Children after the toolbar are inset by `--space-3` inline and separated by `--space-3`; the last one has `--space-3` below it.
- Toolbar (`.page-head`): a flex row that wraps, `justify-content: space-between`, `align-items: center`, column gap `--space-2`, row gap `--space-1`, `min-height: var(--toolbar-h)`, padding `--space-1` `--space-3` (a 28 px control plus 4 px above and below makes 36 px), `--color-bg` background, 1 px `--color-divider` bottom border. Left: the page `<h1>` (`--text-xl`, `--weight-bold`, `tabindex="-1"`). Right: the page's main controls (filled in by page stories). In narrow, the controls wrap under the heading.
- Wide: the toolbar is sticky (`position: sticky; top: 0; z-index: var(--z-header)`), so the page controls stay in reach while rows scroll. Narrow: not sticky.
- The toolbar height is a minimum: a long heading wraps and the toolbar grows. Nothing in it is cut or overflows.
- Every page has a visible `<h1>`.

## How the pages use the system

These are constraints for the page stories, not page designs.

- **Logs**: the filter form is the toolbar controls (fields `--control-h`, gap `--space-2`). Results are 24 px data rows: time first (`--font-mono` `--text-sm`, fixed width), severity LED, service in `--text-sm` sans, body in `--font-mono`. Column headers are silk-screen labels. An open row shows its details panel on `--color-surface-strong`. "Load older logs" is a secondary button. Loading keeps old rows at `--opacity-stale`.
- **Metrics**: form controls as on Logs. The chart sits on `--color-bg` in a 1 px `--color-divider` box with `--radius`, lines in `--color-series-1` to `-8` at `--chart-line`, grid in `--color-grid`, axis text `--text-xs` `--color-text-muted` with tabular figures. uPlot comes from npm (1.6.32) inside a Svelte component; its stylesheet is a file, never injected. Legend and value table use data rows and silk-screen column headers.
- **Traces**: result rows are data rows. Waterfall bars are `--bar-height` tall in `--color-series-1` (not the accent), errors in `--color-sev-error` and marked with the ERROR LED. Durations use tabular figures. A selected row uses the data-row selected style.
- **Dashboards**: Panels are hairline boxes (1 px `--color-divider`, `--radius`, padding `--space-2`) in a grid with `--space-2` gaps, one column in narrow. Panel titles are silk-screen labels. No cards inside cards. Value tiles use `--text-value` in `--font-mono` and an LED state (`.led-ok`, `.led-warn`, `.led-error`) for levels, always with a word.

## Tokens from older specs

The page specs (`logs-page.md`, `metrics-page.md`, `traces-page.md`, `dashboards-page.md`) were written against the pre-Svelte tokens, and round 1 of #461 changed some again. Where they conflict, this file wins:

| Old | Now |
|---|---|
| `--text-base` (1rem, body and inputs), round-1 `--text-md` 14 px | `--text-md` 13 px |
| `--text-small` | `--text-sm` 12 px (data, errors, hints) or `--text-xs` 11 px (silk-screen labels, severity words) |
| `--text-title` (1.25rem), round-1 `--text-xl` 18 px | `--text-xl` 15 px |
| `--target` (44 px everywhere), round-1 `--control-h` 32 px | `--control-h` 28 px for controls, `--row-h` 24 px for rows, `--tab-h` 32 px for narrow tabs; 44 px only with a coarse pointer |
| `--radius` 0.375rem, round-1 0.25rem | `--radius` 3 px, `--radius-sm` 2 px |
| `--color-border` as divider | `--color-divider`. `--color-border` stays for control borders |
| `--content-max` (72rem, round-1 120rem) | Removed: data uses the full width of the data surface |
| `--header-h` 3rem (round-1 header bar) | `--header-h` 2.5rem, the narrow top bar only. Wide uses `--rail-w` and `--toolbar-h` |
| `--color-accent` for links, link-styled buttons, the pressed metric-cell button | `--color-text` with an underline. The pressed state keeps `--weight-bold`, no underline and `aria-pressed` |
| `--color-accent` for waterfall bars | `--color-series-1` |
| `--color-accent` 2 px bottom border on the current nav link | `--color-chrome-accent` start border (wide) or bottom border (narrow tabs), in the rail |
| Selected row with an inset accent side border | `--color-accent-subtle` background plus `aria-selected` |
| Severity as colored text only (`.sev .sev-error`) | LED state: `.led .sev .led-error`, dot plus word |
| `--leading` 1.45 | `--leading` 1.5, rows use `--leading-tight` |
| Error panel 2 px left border | 1 px border on all sides, `--color-danger-subtle` background |
| "No animation and no transition" | Color transitions only, see Motion |
| Visually hidden page `<h1>`, round-1 header bar | Visible page `<h1>` in the toolbar |
| Breakpoint `48rem` | `60rem` |

## Accessibility rules

The floor for every screen (WCAG 2.2 AA):

1. Every control has a visible `<label>`. Hints and errors attach through `aria-describedby`.
2. Everything works with a keyboard alone, in visual order, with a visible focus ring.
3. Targets are at least 24 px, and 44 px with a coarse pointer (`--control-h`, `--row-h`, `--tab-h`).
4. Each view has one `<h1>`. The document `<title>` is "<View> · tinyobserve".
5. Status changes go to the one `role="status"` region. Failures go to a `role="alert"` region or move focus to the error.
6. Never convey meaning by color alone. Errors start with "Error: ", states and severities have words next to their LED, the current nav item is bold on a lighter cell, links are underlined.
7. No horizontal page scroll at 320 px or at 200% zoom.
8. Contrast meets the table above in both themes. 11 px silk-screen labels still need 4.5:1: use `--color-text-muted` or stronger.
9. `<meta name="viewport" content="width=device-width, initial-scale=1">`. Never block zoom.
10. `<html lang="en">`.

## Writing

- Plain words, short sentences, sentence case ("Load older logs", not "Load Older Logs"). Silk-screen labels are uppercased by CSS only; the source text stays sentence case, so screen readers read words, not letters.
- Buttons name the action: "Search", "Sign in", "Sign out", "Try again".
- Errors say what failed and what to do next.
- Busy labels end with the "…" character: "Signing in…", "Loading…".
- No em dash character anywhere in the UI text.
