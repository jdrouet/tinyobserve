# Product

<!-- impeccable:product-schema 1 -->

From the repository, the PO's brief on #87 and #461, and the PO's interview answers (2026-12-06). Facts still marked (inferred) were not confirmed.

## Platform

web

## Users
Homelab operators (#87, quoted: "As a homelab operator"). They run tinyobserve on a small machine (1 GB VM, Raspberry Pi) and open the UI through an SSH tunnel to answer a question about their services: what failed, when, and why. The PO investigates at a desk on a laptop or monitor, and uses a phone to check alerts (PO, 2026-12-06).

## Product Purpose
A small observability backend: receives logs, metrics and traces over OTLP/HTTP, stores them on local disk, and lets the operator query them in a web UI and over an HTTP API. Monitors send alerts through Connectors; Dashboards come from config files. Success: "I use the new UI daily and prefer it" (#87).

## Positioning
The information density and workflows of a commercial observability tool, on a machine with 200 MiB of memory and no third-party host (#87, README).

## Operating Context
Investigation sessions: scan many log rows, narrow by time range and filters, open a row or a trace, compare a metric over time (inferred from the logs, traces and metrics page docs). Reached over plain HTTP on loopback through an SSH tunnel; a single API token signs the browser in.

## Capabilities and Constraints
- Pages: Logs, Traces, Metrics, Dashboards; a sign-in page (#461).
- SvelteKit static build embedded in the binary; no third-party host at runtime; CSP `default-src 'self'` with no inline style; all JS and CSS under 300 KiB, first load under 150 KiB (#87 decisions 4, 5).
- Light and dark, following the system setting (#87).
- System fonts only: the binary ships no web font (inferred from the budget and the existing design system).

## Brand Commitments
- Visual world (PO, 2026-12-06): the category standard of observability consoles, played straight with no quirks: dark left sidebar, facet column, time histogram, dense row table, slide-in detail. Craft bar: Datadog (Log Explorer, Metrics explorer, APM traces), for finish and density only.
- Feels wrong to the PO: too much whitespace; a generic SaaS admin template. Density reference: Datadog Log Explorer.
- Name: tinyobserve, lowercase. No logo asset exists.
- Binding (PO, #87 and #461): "Datadog-like" means information density and workflows: compact rows, small type, tight spacing, many data points per screen, a dense nav. It must be tinyobserve's own look: no vendor branding, logos or exact visual copy.

## Evidence on Hand
Real data comes only from the operator's own telemetry. No customers, testimonials or benchmarks beyond docs/memory-budget.md. Do not invent any.

## Product Principles
- Data first: the screen spends its pixels on rows, values and time, not on chrome.
- Fast to read at a glance: severity and state are visible before the text is read.
- Small and self-contained: nothing loads from another host, nothing heavy ships.

## Accessibility & Inclusion
WCAG 2.2 AA contrast, keyboard use and focus visibility, reduced motion honoured, 44 px targets with a coarse pointer (existing design system, inferred as binding).
