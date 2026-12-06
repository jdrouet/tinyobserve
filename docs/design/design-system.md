# tinyobserve design system

The visual system of the SvelteKit web UI (ADR 0033, #87, #461). Every page uses these tokens, components and rules. A raw color, size, spacing or duration value in a rule is a defect: add a token here first.

## Direction

tinyobserve is a tool an operator opens to answer a question about their homelab, often in the evening at a desk, sometimes on a phone. The UI is an instrument: a dark casing (the shell header, dark in both themes) around a calm, dense reading surface. Data is set in monospace at 13 px in hairline-divided rows. Controls are compact with a fine pointer and grow to 44 px with a coarse pointer. There is one cobalt accent for actions, focus and the current selection, and nothing else uses it. Severity colors are reserved for severity. Edges are crisp: 4 px radius, 1 px borders, no shadows, no gradients and no decorative motion.

Color strategy: restrained. Neutrals are a cool slate ramp, plus one accent and the semantic set.

## Theme

- The theme follows `prefers-color-scheme`. There is no manual toggle in scope.
- `:root` has `color-scheme: light dark`. The light values are declared on `:root`. The dark values override them inside `@media (prefers-color-scheme: dark) { :root { ... } }`.
- `app.html` carries `<meta name="color-scheme" content="light dark">`. The canvas is then dark before the stylesheet loads, so a dark-theme user sees no white flash.

## Color tokens

app.css declares only the tokens the shipped pages use; a page story adds the tokens it needs from these tables.

| Token | Light | Dark | Use |
|---|---|---|---|
| `--color-bg` | `#ffffff` | `#0f1217` | Page and input background, data surface, sign-in card |
| `--color-surface` | `#f4f6f8` | `#161b22` | Notices, row hover, open row, toolbars |
| `--color-surface-strong` | `#e9edf1` | `#1f252e` | Pressed secondary button, details panel inside an open row |
| `--color-divider` | `#d5dae0` | `#2b323c` | Hairlines between rows and regions (decorative, no contrast requirement) |
| `--color-border` | `#7d8590` | `#6e7886` | Input, select and secondary button borders (UI component, 3:1) |
| `--color-text` | `#151a21` | `#e4e8ed` | Body text, data |
| `--color-text-muted` | `#58616c` | `#9ba5b2` | Labels of secondary weight, hints, timestamps, column headers |
| `--color-accent` | `#1f55c6` | `#86a8ff` | Primary button background, links, current selection text |
| `--color-accent-hover` | `#1a479f` | `#a5bfff` | Primary button hover and active |
| `--color-on-accent` | `#ffffff` | `#0f1217` | Text on `--color-accent` and `--color-accent-hover` |
| `--color-accent-subtle` | `#e7eefc` | `#1c2a4a` | Selected row background, `::selection` background |
| `--color-focus` | `#1f55c6` | `#86a8ff` | Focus ring. The shell header overrides it with `--color-chrome-accent` |
| `--color-danger` | `#b3261e` | `#ff8a7e` | Field error text, invalid input border, error panel border |
| `--color-danger-subtle` | `#fcefed` | `#2c1715` | Error panel background |
| `--color-ok` | `#1b7a3a` | `#62d48c` | OK level (Dashboard value tile) |
| `--color-sev-low` | `#58616c` | `#9ba5b2` | TRACE, DEBUG, UNSET labels |
| `--color-sev-info` | `#0b6a85` | `#5cc6e2` | INFO label (teal, kept apart from the accent) |
| `--color-sev-warn` | `#8a5100` | `#f0b44c` | WARN label |
| `--color-sev-error` | `#b3261e` | `#ff8a7e` | ERROR label, FATAL badge background |
| `--color-on-sev-error` | `#ffffff` | `#0f1217` | FATAL label text |
| `--color-chrome` | `#1a2029` | `#0a0d11` | Shell header background |
| `--color-chrome-text` | `#eef1f5` | `#eef1f5` | Wordmark, current nav item, header button text |
| `--color-chrome-muted` | `#aeb7c2` | `#a3adba` | Other nav items |
| `--color-chrome-hover` | `#262e39` | `#1a2029` | Nav item and header button hover background; divider between the narrow header rows |
| `--color-chrome-border` | `#6f7987` | `#5d6774` | Header button border (3:1) |
| `--color-chrome-accent` | `#8fb1ff` | `#86a8ff` | Current nav indicator bar, focus ring inside the header |
| `--color-series-1` | `#1f55c6` | `#86a8ff` | Chart line, slot 1 |
| `--color-series-2` | `#b45309` | `#f0b45a` | Chart line, slot 2 |
| `--color-series-3` | `#0f766e` | `#2dd4bf` | Chart line, slot 3 |
| `--color-series-4` | `#a21caf` | `#f0abfc` | Chart line, slot 4 |
| `--color-series-5` | `#6d28d9` | `#c4b5fd` | Chart line, slot 5 |
| `--color-series-6` | `#4d7c0f` | `#a3e635` | Chart line, slot 6 |
| `--color-series-7` | `#b91c1c` | `#ff8a80` | Chart line, slot 7 |
| `--color-series-8` | `#57534e` | `#d6d3d1` | Chart line, slot 8 |
| `--color-grid` | `#dde2e7` | `#2b323c` | Chart grid lines (decorative) |

### Measured contrast

WCAG 2.1 relative luminance, light / dark. Text needs 4.5:1. UI components, focus rings and chart lines need 3:1.

| Pair | Light | Dark |
|---|---|---|
| text on bg / surface / surface-strong | 17.48 / 16.13 / 14.85 | 15.25 / 14.06 / 12.53 |
| text-muted on bg / surface / surface-strong | 6.28 / 5.80 / 5.34 | 7.52 / 6.93 / 6.18 |
| text / text-muted on accent-subtle | 15.01 / 5.40 | 11.53 / 5.69 |
| accent on bg / surface / accent-subtle | 6.62 / 6.11 / 5.68 | 8.09 / 7.46 / 6.12 |
| on-accent on accent / accent-hover | 6.62 / 8.59 | 8.09 / 10.27 |
| danger on bg / surface / danger-subtle | 6.54 / 6.03 / 5.82 | 8.21 / 7.57 / 7.41 |
| text on danger-subtle | 15.57 | 13.76 |
| ok on bg / surface / surface-strong | 5.40 / 4.98 / 4.59 | 10.11 / 9.32 / 8.31 |
| sev-info on bg / surface / accent-subtle | 6.15 / 5.68 / 5.28 | 9.50 / 8.76 / 7.19 |
| sev-warn on bg / surface / accent-subtle | 6.45 / 5.95 / 5.54 | 10.13 / 9.34 / 7.66 |
| sev-error on bg / surface / accent-subtle | 6.54 / 6.03 / 5.61 | 8.21 / 7.57 / 6.21 |
| sev-low on surface | 5.80 | 6.93 |
| on-sev-error on sev-error | 6.54 | 8.21 |
| border on bg / surface (component) | 3.73 / 3.44 | 4.19 / 3.87 |
| focus on bg / surface (component) | 6.62 / 6.11 | 8.09 / 7.46 |
| chrome-text on chrome / chrome-hover | 14.45 / 12.10 | 17.19 / 14.45 |
| chrome-muted on chrome / chrome-hover | 8.07 / 6.76 | 8.57 / 7.21 |
| chrome-border on chrome (component) | 3.71 | 3.39 |
| chrome-accent on chrome / chrome-hover (indicator, focus) | 7.72 / 6.46 | 8.40 / 7.06 |
| series 1 to 8 on bg (lowest) | 4.99 | 8.09 |
| series 1 to 8 on surface (lowest) | 4.61 | 7.46 |

Every pair passes in both themes. Re-measure if a value changes. Do not put text in a series color on `--color-surface-strong` in light (series 2 and 6 drop to 4.2).

## Typography

System stacks only. No web font, no icon font, nothing from another host.

| Token | Value | Use |
|---|---|---|
| `--font-sans` | `system-ui, -apple-system, "Segoe UI", Roboto, "Helvetica Neue", Arial, sans-serif` | Everything that is not data |
| `--font-mono` | `ui-monospace, SFMono-Regular, Menlo, Consolas, "Liberation Mono", monospace` | Data only: timestamps, log bodies, attribute values, IDs, metric values, severity labels, code |
| `--text-xs` | `0.75rem` (12 px) | Severity badges, column headers, field hints |
| `--text-sm` | `0.8125rem` (13 px) | Data rows, field errors, status line, narrow nav |
| `--text-md` | `0.875rem` (14 px) | UI body text, labels, inputs, buttons, nav (base size of `body`) |
| `--text-lg` | `1rem` (16 px) | `<h2>` section headings |
| `--text-xl` | `1.125rem` (18 px) | `<h1>` page heading, sign-in heading |
| `--text-value` | `2rem` | The number of a Dashboard value tile |
| `--leading` | `1.5` | Prose: intro paragraphs, notices, hints |
| `--leading-tight` | `1.25` | Rows, controls, headings |
| `--weight-regular` | `400` | Body |
| `--weight-medium` | `500` | Labels, nav items |
| `--weight-bold` | `600` | Headings, primary button, current nav item, WARN/ERROR/FATAL labels |

- Sizes are in `rem` and the root size is left to the browser, so the user's text size setting applies.
- `body`: `--font-sans`, `--text-md`, `--leading`, `--color-text` on `--color-bg`.
- Numbers in sans text that line up in columns (counts, durations) use `font-variant-numeric: tabular-nums`.
- Headings use `text-wrap: balance`. No letter-spacing changes, except the wordmark (`-0.01em`).
- No uppercase tracked labels and no kicker above a heading. Severity labels are uppercase because the value is uppercase.
- Inputs use `--text-md`. iOS Safari zooms in on inputs below 16 px, but Safari is not supported (ADR 0028).

## Space, size and shape

| Token | Value | Use |
|---|---|---|
| `--space-1` | `0.25rem` | Label to control, inside a badge, icon to text |
| `--space-2` | `0.5rem` | Input inline padding, cell padding (inline), gap between inline items |
| `--space-3` | `0.75rem` | Button inline padding, nav item padding, narrow page side padding |
| `--space-4` | `1rem` | Gap between fields and between page regions, wide page side padding, narrow card padding |
| `--space-5` | `1.5rem` | Wide header column gap, wide card padding |
| `--space-6` | `2rem` | Large separations (empty-state blocks) |
| `--space-7` | `3rem` | Sign-in card top margin, wide |
| `--control-h` | `2rem` (32 px); `2.75rem` (44 px) under `@media (pointer: coarse)` | Height of buttons, inputs, selects, narrow nav items; minimum width of buttons |
| `--row-h` | `1.75rem` (28 px); `2.75rem` under `@media (pointer: coarse)` | Minimum height of a data row |
| `--header-h` | `3rem` | Shell header bar height (each row of the narrow header is this or `--control-h`) |
| `--content-max` | `120rem` | Maximum width of the main column. Data pages use the full width up to it |
| `--measure` | `40rem` | Maximum width of prose (notices, empty states, intro text) |
| `--card-max` | `24rem` | Width of the sign-in card |
| `--radius-sm` | `0.125rem` | Badges |
| `--radius` | `0.25rem` | Inputs, buttons, panels, cards, notices |
| `--border-width` | `1px` | Every border and divider |
| `--focus-width` | `2px` | Focus ring width |
| `--focus-offset` | `2px` | Focus ring offset |
| `--indicator` | `2px` | Current nav item bar |
| `--z-header` | `10` | Sticky shell header; the skip link uses `calc(var(--z-header) + 1)` |
| `--opacity-stale` | `0.6` | Previous results while a new request runs |

The page-specific tokens of the old system keep their names and values until each page story re-specifies them: `--chart-height` (`15rem`, `20rem` from `48rem` up), `--chart-line` (`2px`), `--bar-height` (`0.5rem`), `--bar-min` (`2px`), `--indent` (`0.75rem`), `--indent-cap` (`4`, `16` from `48rem` up).

No shadows and no gradients. Depth comes from surface steps and 1 px borders.

## Breakpoint and density

- One layout breakpoint: `48rem` (768 px). Below it is the narrow layout (phones, including 480 px and under, and desktops at 200% zoom). At or above it is the wide layout. Write CSS mobile first and add wide rules in `@media (min-width: 48rem)`.
- Density follows the pointer, not the width: `@media (pointer: coarse)` raises `--control-h` and `--row-h` to 44 px. A desktop at 200% zoom keeps compact controls; a phone gets touch-size targets. The 24 px WCAG minimum holds everywhere.
- The layout works from 320 px wide and at 200% zoom with no horizontal page scroll. Long unbroken text (IDs, URLs, JSON) uses `overflow-wrap: anywhere`. A wide data table may scroll inside its own region, never the page.

## Motion

- `--duration-fast`: `120ms`. `--ease`: `cubic-bezier(0.2, 0, 0, 1)`.
- Motion is limited to `background-color`, `color` and `border-color` transitions on hover and press of buttons, nav items and rows, at `--duration-fast` `--ease`. Nothing moves, scales or fades in.
- `@media (prefers-reduced-motion: reduce)`: `transition: none` on everything (one global rule).
- The delayed reveal of "Checking your session…" (see `sign-in-and-shell.md`) is a `visibility` step, not motion, and stays under reduced motion.
- Motion is CSS only. Svelte `transition:`, `in:`, `out:` and `animate:` directives are not used.

## Browser surfaces

- `::selection`: `--color-accent-subtle` background, `--color-text` text.
- `:root`: `accent-color: var(--color-accent)` (checkboxes, radios), `caret-color: var(--color-accent)`.
- Scroll regions: `scrollbar-color: var(--color-border) transparent`.
- Links: `--color-accent`, underlined, `text-underline-offset: 0.15em`. Nav items are the only links without an underline.

## CSP and markup rules

The CSP is `default-src 'self'` with only the hashed bootstrap script (ADR 0033). These follow from it:

- No `style=` attribute and no Svelte `style:` directive. State shows through classes, `[hidden]`, `aria-*` and `data-*` attributes styled in CSS.
- No `<style>` in `<svelte:head>` and no compiler option that injects CSS at runtime (`css: "injected"`). Component `<style>` blocks are fine: the build extracts them to files.
- No `{@html}`, no images or fonts by `data:` URL (`assetsInlineLimit: 0` already), no request to another host.
- `[hidden] { display: none !important; }` is global.
- SvelteKit's `#svelte-announcer` gets the `.visually-hidden` declarations in the global stylesheet, so it stays available to screen readers, and the build removes its inline style (ADR 0035).
- The global stylesheet (tokens, base, components below) is one file imported by the root layout. It is part of the first load, so keep it small (a few KiB); the budget is 150 KiB for the first load and 300 KiB for all JS and CSS (#87 decision 4).

## Components

Shared primitives are global classes in the one global stylesheet, so pages stay consistent without a component per element. Pages add Svelte components for their own structures.

| Component | Markup | Spec |
|---|---|---|
| Primary button | `<button class="button-primary">` | `--color-accent` background, `--color-on-accent` text, `--weight-bold`, `--text-md`, height `--control-h`, inline padding `--space-3`, `--radius`, no border. Hover and active: `--color-accent-hover`. One per view. |
| Secondary button | `<button class="button">` | `--color-bg` background, `--color-text` text, `--weight-medium`, 1 px `--color-border`, same size as primary. Hover: `--color-surface`. Active: `--color-surface-strong`. |
| Header button | `<button class="button-chrome">` | Transparent background, `--color-chrome-text` text, 1 px `--color-chrome-border`, same size. Hover and active: `--color-chrome-hover` background. Only in the shell header. |
| Busy button | Any button with `aria-busy="true"` | Text changes to the busy label ("Signing in…"). The handler ignores presses while busy. Do not set `disabled`: it drops focus. No spinner. |
| Field | `<div class="field">` with `<label>`, the control, optional `<p class="hint" id>` | Label above the control, `--text-md`, `--weight-medium`, gap `--space-1`. Hint `--text-xs`, `--color-text-muted`, linked with `aria-describedby`. Never a placeholder as the label. |
| Text input, select | `<input>`, `<select>` | Height `--control-h`, inline padding `--space-2`, `--color-bg` background, 1 px `--color-border`, `--radius`, `--text-md`. Data inputs (attribute keys, IDs) use `--font-mono`. |
| Field error | `<p class="field-error" id role="alert">` after the control | Always rendered, empty when there is no error, so filling it is announced. `--text-sm`, `--color-danger`. Text starts with "Error: ". On error the control gets `aria-invalid="true"`, a `--color-danger` border, and the error id in `aria-describedby`. To repeat the same error, clear the text first, then set it. |
| Notice | `<div class="notice">` | Neutral information. `--color-surface` background, 1 px `--color-divider`, `--radius`, padding `--space-2` `--space-3`, `--text-md`, max width `--measure`. |
| Error panel | `<div class="error-panel" role="alert">` with `<h2 tabindex="-1">`, one `<p>`, optional button | `--color-danger-subtle` background, 1 px `--color-danger` border on all sides, `--radius`, padding `--space-3`, gap `--space-2`, max width `--measure`. Heading `--text-md` `--weight-bold` `--color-text`. |
| Status line | `<p class="status" role="status">` | Polite live region for loading and result counts. `--text-sm`, `--color-text-muted`. One per page. |
| Severity badge | `<span class="sev sev-error">ERROR</span>` | See Severity. |
| Data row | Page-defined (`<li>`, `<tr>`, `<summary>`) | Min height `--row-h`, padding `--space-1` `--space-2`, `--text-sm`, `--leading-tight`, 1 px `--color-divider` bottom border. Hover `--color-surface`. Open `--color-surface`. Selected `--color-accent-subtle` plus `aria-selected` or `aria-current`. No colored side border. |
| Column header | `<th scope="col">` | `--text-xs`, `--weight-bold`, `--color-text-muted`, left aligned (numbers right aligned), 1 px `--color-divider` bottom border. |
| Visually hidden | `.visually-hidden` | `position: absolute; width: 1px; height: 1px; margin: -1px; padding: 0; overflow: hidden; clip-path: inset(50%); white-space: nowrap;` |
| Skip link | `<a class="skip-link" href="#content">` | Visually hidden until focused. On focus: fixed at `--space-1` from the top-left, `z-index: calc(var(--z-header) + 1)`, `--color-bg` background, `--color-accent` text, 1 px `--color-border`, `--radius`, height `--control-h`, inline padding `--space-3`. |
| Focus target | `[tabindex="-1"]` (headings, status, `<main>`) | No focus ring when focused from script: `[tabindex="-1"]:focus { outline: none; }`. |

Every interactive element has these states:

- Focus: `:focus-visible { outline: var(--focus-width) solid var(--color-focus); outline-offset: var(--focus-offset); }`. Never remove it without this replacement. The shell header sets `--color-focus: var(--color-chrome-accent)` so the ring shows on the dark band.
- Hover and active: as in the table, through `--duration-fast` color transitions only.
- Disabled: avoid. Prefer a working control that explains what is wrong when used, or a busy label. If a control must be disabled, use the `disabled` attribute and `opacity: 0.6`.
- Loading: the status line says so. Previous results stay at `--opacity-stale` with `aria-busy="true"` on their container. No spinner in the middle of content.

## Severity

Severity always shows as an uppercase text label, so color is never the only cue: `--font-mono`, `--text-xs`, fixed width `5ch`, `--leading-tight`. Color and weight add a second cue.

| `severity_number` | Label | Style |
|---|---|---|
| 0 | `severity_text` in uppercase, cut to 5 characters, or `UNSET` when empty | `--color-sev-low` |
| 1 to 4 | `TRACE` | `--color-sev-low` |
| 5 to 8 | `DEBUG` | `--color-sev-low` |
| 9 to 12 | `INFO` | `--color-sev-info` |
| 13 to 16 | `WARN` | `--color-sev-warn`, `--weight-bold` |
| 17 to 20 | `ERROR` | `--color-sev-error`, `--weight-bold` |
| 21 to 24 | `FATAL` | Filled: `--color-sev-error` background, `--color-on-sev-error` text, `--weight-bold`, inline padding `--space-1`, `--radius-sm` |

The ranges are the OpenTelemetry severity numbers and match the `min_severity` values of the search API.

## App shell

The root layout renders the shell around every signed-in page. The sign-in, session-check and session-check-failed views use the same header with the wordmark only. States, copy and focus are in `sign-in-and-shell.md`.

```html
<a class="skip-link" href="#content">Skip to content</a>
<header class="shell-header">
  <span class="wordmark"><img src="/favicon.svg" alt="" width="16" height="16"> tinyobserve</span>
  <nav class="shell-nav" aria-label="Pages">
    <a href="/" aria-current="page">Logs</a> <a href="/metrics">Metrics</a>
    <a href="/traces">Traces</a> <a href="/dashboards">Dashboards</a>
  </nav>
  <button type="button" class="button-chrome">Sign out</button>
</header>
<div class="shell-alert" role="alert"></div>   <!-- sign-out failure only -->
<main id="content" tabindex="-1"> page </main>
```

`width` and `height` attributes on the `<img>` are allowed; they are not `style=`.

### Wide (48rem and up)

```
+--------------------------------------------------------------------------------+
| [#] tinyobserve   Logs  Metrics  Traces  Dashboards                [Sign out]  |  --color-chrome, 3rem, sticky
|                   ====                                                         |  current: 2px --color-chrome-accent bar
+--------------------------------------------------------------------------------+
| Logs                                                  [page controls, right]   |  page head
| ------------------------------------------------------------------------------ |
| page content, full width up to --content-max                                   |
```

- Header: `position: sticky; top: 0; z-index: var(--z-header)`, `--color-chrome` background, height `--header-h`, full viewport width. Grid `auto 1fr auto`, column gap `--space-5`, inline padding `--space-4`, items centered vertically.
- Wordmark: the existing `favicon.svg` at 1 rem, `--space-2` gap, then "tinyobserve" in `--font-sans`, `--text-md`, `--weight-bold`, `--color-chrome-text`, letter-spacing `-0.01em`. Plain text, not a link (Logs is one tab away).
- Nav: a flex row with no gap. Each link is `--header-h` tall, inline padding `--space-3`, `--text-md`, `--weight-medium`, `--color-chrome-muted`, no underline. Hover: `--color-chrome-hover` background, `--color-chrome-text`. Current (`aria-current="page"`): `--color-chrome-text`, `--weight-bold`, and an `--indicator` tall bar in `--color-chrome-accent` along the bottom edge. Every nav link has `border-block: var(--indicator) solid transparent`, and the current one colors its bottom border, so the label stays centered. The bold weight is the cue that does not rely on color.
- Sign out: header button, right column.

### Narrow (below 48rem, including phones at 480 px and under)

```
+------------------------------------+
| [#] tinyobserve        [Sign out]  |  row 1: --header-h
+------------------------------------+  1px --color-chrome-hover
|  Logs  | Metrics | Traces | Dashb. |  row 2: 4 equal cells, --control-h
|  ====  |         |        |        |
+------------------------------------+
| Logs                               |  page head
| [page controls, wrapped]           |
| content                            |
```

- Header is not sticky (screen height matters more than reach on a phone). Grid areas `"wordmark signout" "nav nav"`, inline padding `--space-3` on row 1.
- Nav row: `display: grid; grid-template-columns: repeat(auto-fit, minmax(5rem, 1fr))`, 1 px `--color-chrome-hover` top border. Each link fills its cell, centered text, height `--control-h`, `--text-sm`. At 320 px this gives four cells in one row. With a larger text size the cells wrap to two rows instead of overflowing. No hamburger menu: four items fit, and a visible nav costs one tap less.
- Narrow nav links use `--space-1` inline padding so "Dashboards" fits its 80 px cell at 320 px. The nav focus ring is drawn inside the link (`outline-offset: -2px`) so the header and cell edges do not clip it.
- All four labels are written out ("Dashboards" too); the sketch abbreviates for width only.

### Page head and content

- `<main id="content" tabindex="-1">`: inline padding `--space-3` (narrow) or `--space-4` (wide), block padding `--space-3` / `--space-4`, `max-width: var(--content-max)`, centered. Regions inside are separated by `--space-4`.
- Page head: a flex row that wraps, `justify-content: space-between`, `align-items: end`, gap `--space-3`, bottom margin `--space-3`. Left: the page `<h1>` (`--text-xl`, `--weight-bold`, `tabindex="-1"`). Right: the page's main controls (filled in by page stories). In narrow, the controls wrap under the heading at full width.
- Every page has a visible `<h1>`. The old pages hid it; the dense header no longer shows the page name in large text, so the heading is visible now.

## How the pages use the system

These are constraints for the page stories, not page designs.

- **Logs**: the filter form is the page-head controls (fields `--control-h`, gap `--space-3`). Results are data rows: time and body in `--font-mono` `--text-sm`, severity badge, service in `--text-sm` sans. An open row shows its details panel on `--color-surface-strong`. "Load older logs" is a secondary button. Loading keeps old rows at `--opacity-stale`.
- **Metrics**: form controls as on Logs. The chart sits on `--color-bg` in a 1 px `--color-divider` box with `--radius`, lines in `--color-series-1` to `-8` at `--chart-line`, grid in `--color-grid`, axis text `--text-xs` `--color-text-muted`. uPlot comes from npm (1.6.32) inside a Svelte component; its stylesheet is a file, never injected. Legend and value table use data rows and column headers.
- **Traces**: result rows are data rows. Waterfall bars are `--bar-height` tall in a series color, errors marked with the ERROR label as well as `--color-sev-error`. Durations use tabular numerals.
- **Dashboards**: Panels are bordered boxes (1 px `--color-divider`, `--radius`, padding `--space-3`) in a grid with `--space-4` gaps, one column in narrow. No cards inside cards. Value tiles use `--text-value` in `--font-mono` and `--color-ok` / `--color-sev-warn` / `--color-sev-error` for levels, always with a text label.

## Tokens from the old system

The page specs (`logs-page.md`, `metrics-page.md`, `traces-page.md`, `dashboards-page.md`) were written against the old tokens. Where they conflict, this file wins:

| Old | New |
|---|---|
| `--text-base` (1rem, body and inputs) | `--text-md` |
| `--text-small` | `--text-sm` (data, errors) or `--text-xs` (badges, hints) |
| `--text-title` (1.25rem) | `--text-xl` (1.125rem) |
| `--target` (44 px everywhere) | `--control-h` for controls, `--row-h` for rows; 44 px only with a coarse pointer |
| `--radius` 0.375rem | `--radius` 0.25rem |
| `--color-border` as divider | `--color-divider`. `--color-border` stays for control borders |
| `--content-max` 72rem | `--content-max` 120rem |
| `--leading` 1.45 | `--leading` 1.5, rows use `--leading-tight` |
| Error panel 2 px left border | 1 px border on all sides, `--color-danger-subtle` background |
| "No animation and no transition" | Color transitions only, see Motion |
| Visually hidden page `<h1>` | Visible page `<h1>` in the page head |

## Accessibility rules

The floor for every screen (WCAG 2.1 AA):

1. Every control has a visible `<label>`. Hints and errors attach through `aria-describedby`.
2. Everything works with a keyboard alone, in visual order, with a visible focus ring.
3. Targets are at least 24 px, and 44 px with a coarse pointer (`--control-h`, `--row-h`).
4. Each view has one `<h1>`. The document `<title>` is "<View> · tinyobserve".
5. Status changes go to the one `role="status"` region. Failures go to a `role="alert"` region or move focus to the error.
6. Never convey meaning by color alone. Errors start with "Error: ", severities have text labels, the current nav item is bold.
7. No horizontal page scroll at 320 px or at 200% zoom.
8. Contrast meets the table above in both themes.
9. `<meta name="viewport" content="width=device-width, initial-scale=1">`. Never block zoom.
10. `<html lang="en">`.

## Writing

- Plain words, short sentences, sentence case ("Load older logs", not "Load Older Logs").
- Buttons name the action: "Search", "Sign in", "Sign out", "Try again".
- Errors say what failed and what to do next.
- Busy labels end with the "…" character: "Signing in…", "Loading…".
- No em dash character anywhere in the UI text.
