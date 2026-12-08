---
version: 1
slug: "crates-telemetry-ui-src-routes-layout-svelte"
primary_target: "crates/telemetry-ui/src/routes/+layout.svelte"
related_targets: ["crates/telemetry-ui/src/app.css"]
---

Scope: tinyobserve app shell (sidebar nav, toolbar, empty page routes) and the sign-in state; sets the system every page story (#462-#465) inherits. Mode: Operate. Build path: code-led (no image generation).

## Direction contract

THESIS: The category standard of observability consoles, executed at the craft level of Datadog's Log Explorer: maximum rows per screen, nothing roomy. It refuses both whitespace-heavy layouts and the generic SaaS admin template look.

OWN-WORLD: Dark slate sidebar (#1e1f26) with grey labels and one indigo accent (#5b6cf0) for the current item, the primary action and focus. Light work area #f7f8fa with white panels, 6 px radii, a hairline border and a 1 px soft shadow; dark theme uses #14151a ground and #1c1d24 panels. 13 px system UI type, 12 px tabular monospace for times and values, 11 px uppercase column labels. Rows 24 px, controls 28 px (44 px coarse pointer). Severity: dot plus word, red #e5484d, amber #f5a524, indigo info, grey debug, green #1a7f45 (dark #3fb06a) OK. No tinyobserve-specific motif: convention is the commitment.

STORY: The operator signs in with one token, lands on Logs, narrows by facets and time, scans dense rows, opens one in the slide-in detail panel.

FIRST VIEWPORT: Desktop: 200 px dark sidebar (wordmark, Logs, Metrics, Traces, Dashboards, Sign out at the bottom); a 44 px toolbar panel (page title, query field, time range, primary button); below it, page panels with 8-10 px gaps: facets 200 px left, histogram strip on top, row table centre, detail 320 px right on demand. Phone: top bar with wordmark and menu, tabs row, single column. Sign-in: centred 360 px panel on the work-area ground.

FORM: canon (the standing exit), chosen by the PO over the rolled directions; seed key 204e1f95.

FINISH: unreviewed and undocumented is unfinished; this build ends with the finish review, the verdict, DESIGN.md, and every shipping raster carrying its provenance
