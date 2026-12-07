<script>
  import { onDestroy, tick, untrack } from "svelte";
  import { MediaQuery } from "svelte/reactivity";
  import { afterNavigate, beforeNavigate } from "$app/navigation";
  import { navigating, page } from "$app/state";
  import SpanDetail from "../../../lib/SpanDetail.svelte";
  import Waterfall from "../../../lib/Waterfall.svelte";
  import { NETWORK_ERROR, TZ, exactKeys, millis, rangeParams, readUrl, rowTime } from "../../../lib/logs.js";
  import { publishRange, request } from "../../../lib/session.svelte.js";
  import { BAD_ID, NOT_FOUND, buildTree, fmtDuration, traceFailure, traceIn, trip } from "../../../lib/traces.js";
  import { entry, go, oldLink, replaceUrl } from "../../../lib/url.js";

  const wide = new MediaQuery("(min-width: 60rem)");
  const plural = (n) => `${n.toLocaleString("en-US")} span${n === 1 ? "" : "s"}`;

  let trace = $state.raw(null);
  let failure = $state.raw(null);
  let selected = $state(0);
  let levels = $state(false);
  let open = $state.raw(new Set());
  let heading = $state();
  let errorHeading = $state();
  let waterfall = $state();

  const url = $derived(page.shallow?.url ?? page.url);
  const filters = $derived.by(() => {
    const query = new URLSearchParams(url.search);
    query.delete("span");
    return query.toString();
  });
  const spanFrom = (u) => u.searchParams.get("span")?.toLowerCase() ?? "";
  const missing = $derived.by(() => {
    const want = spanFrom(url);
    return !!want && !!trace && !trace.built.rows.some((n) => n.span.span_id === want);
  });
  const title = $derived(trace ? (trace.data.root?.name ?? "Trace without a root span") : "Loading trace");
  const tab = $derived(
    trace
      ? `Trace ${trace.data.root ? trace.data.root.name : trace.data.trace_id.slice(0, 8)}`
      : failure?.sentence === NOT_FOUND
        ? "Trace not found"
        : "Traces",
  );
  const status = $derived(
    failure
      ? "The trace did not load."
      : trace
        ? `${trace.note} ${levels ? "Levels 3 and deeper are collapsed. " : ""}Times are in ${TZ}.${missing ? " The linked span is not in this trace." : ""}`
        : "Loading trace…",
  );

  // The ID being shown or loaded, its request, and the outcome once it has rendered.
  let current = "";
  let controller;
  let shown = null;
  let fresh = false;

  onDestroy(() => controller?.abort());

  beforeNavigate(({ to }) => {
    if (to && to.route.id !== page.route.id) controller?.abort();
  });

  // The navigation that changes the trace ID opens the trace. The same ID again restarts only a trace with
  // no request in flight and nothing drawn, which a departure that was interrupted leaves behind.
  $effect(() => {
    const id = page.params.id?.toLowerCase();
    const here = url;
    untrack(() => {
      if (id === undefined || oldLink(here) !== undefined) return;
      if (id !== current || (!shown && (!controller || controller.signal.aborted))) openTrace(id);
    });
  });

  $effect(() => publishRange(rangeParams(readUrl(url.search)).toString()));

  // An own span write (a shallow goto) keeps the entry, its eligibility and the focus. The entry
  // can go back to the results view only when the one before it is that view.
  afterNavigate(({ from, type, delta, shallow }) => {
    if (type === "goto" && shallow) return;
    const i = entry().index;
    if (from?.route.id === "/traces" && (type === "link" || (type === "popstate" && delta === 1))) trip.eligible.add(i);
    else if (type !== "popstate") trip.eligible.delete(i);
    if (shown?.id === current) focusView();
  });

  function openTrace(id) {
    controller?.abort();
    current = id;
    shown = null;
    fresh = false;
    trace = failure = null;
    if (!/^[0-9a-f]{32}$/.test(id)) return showFailure(BAD_ID, false);
    load(id, (controller = new AbortController()));
  }

  async function load(id, mine) {
    // Stale once the URL, or the navigation under way, names another trace; span-only moves keep it.
    const owns = () => traceIn(location.pathname) === id && (!navigating.to || navigating.to.params?.id?.toLowerCase() === id);
    try {
      const result = await request("/api/traces/get", JSON.stringify({ trace_id: id }), mine.signal, undefined, () => !owns());
      if (!result) return mine.abort();
      if (result.error) return showFailure(traceFailure(result.error), result.error.status !== 404);
      draw(result.data);
    } catch {
      if (!mine.signal.aborted) showFailure(NETWORK_ERROR, true);
    }
  }

  function showFailure(sentence, retry) {
    failure = { sentence, retry };
    shown = { id: current, ok: false };
    if (!navigating.to) focusView();
  }

  function draw(data) {
    const spans = data.spans;
    if (!spans.length) return showFailure(NOT_FOUND, false);
    for (const s of spans) {
      exactKeys(s.attributes, s.resource_attributes, ...s.events.map((e) => e.attributes), ...s.links.map((l) => l.attributes));
    }
    let t0 = null;
    let end = 0n;
    for (const s of spans) {
      const [from, to] = [BigInt(s.start_time_unix_nano), BigInt(s.end_time_unix_nano)];
      if (t0 === null || from < t0) t0 = from;
      if (to > end) end = to;
    }
    const built = buildTree(spans);
    const deep = built.rows.length > 500;
    open = new Set(built.rows.filter((n) => n.children.length && (!deep || n.depth < 1)).map((n) => n.i));
    const returned = spans.length.toLocaleString("en-US");
    trace = {
      data,
      built,
      t0,
      total: end > t0 ? end - t0 : 0n,
      returned,
      truncated: data.truncated,
      incomplete: data.incomplete && (!data.truncated || !data.root || built.rows.some((n) => n.orphan)),
      note: data.truncated ? `Showing ${returned} of ${data.span_count.toLocaleString("en-US")} spans.` : plural(data.span_count) + ".",
    };
    levels = deep;
    failure = null;
    select(spanFrom(url));
    shown = { id: current, ok: true };
    fresh = true;
    if (!navigating.to) focusView();
  }

  // Selects the node, opening its ancestors; `write` also puts it in the URL when no navigation is under way.
  function choose(n, write) {
    const ancestors = [];
    for (let p = n.parent; p; p = p.parent) ancestors.push(p.i);
    open = new Set([...open, ...ancestors]);
    selected = n.i;
    if (!write) return;
    const id = n.span.span_id;
    if (spanFrom(url) !== id) {
      const query = new URLSearchParams(url.search);
      query.set("span", id);
      replaceUrl("?" + query, entry());
    }
    tick().then(() => waterfall?.row(n.i)?.scrollIntoView({ block: "nearest" }));
  }

  // Returns whether the span is in the trace; the default span is selected otherwise.
  function select(id) {
    const hit = id && trace.built.rows.find((n) => n.span.span_id === id);
    choose(hit || trace.built.first, false);
    return !!hit;
  }

  function toggle(n) {
    const next = new Set(open);
    const closing = next.delete(n.i);
    if (!closing) next.add(n.i);
    open = next;
    if (!closing) return;
    for (let p = trace.built.nodes[selected]; p; p = p.parent) if (p === n) return choose(n, true);
  }

  function expandAll() {
    open = new Set(trace.built.rows.filter((n) => n.children.length).map((n) => n.i));
    levels = false;
    tick().then(() => waterfall?.row(selected)?.focus());
  }

  async function focusView() {
    const id = current;
    const at = location.href;
    const hit = shown.ok && select(spanFrom(url));
    await tick();
    if (current !== id || shown?.id !== id || location.href !== at || navigating.to) return;
    const el = !shown.ok ? errorHeading : hit || !fresh ? waterfall?.row(selected) : heading;
    el?.focus({ preventScroll: true });
    el?.scrollIntoView({ block: "nearest" });
    fresh = false;
  }

  // Scrolls after the row's own deferred scroll, so the details are the last thing moved into view.
  function showDetails() {
    document.getElementById("span-title")?.focus();
    tick().then(() => document.getElementById("span-title")?.scrollIntoView({ block: "nearest" }));
  }

  function back() {
    if (trip.eligible.has(entry().index)) return history.back();
    go("/traces" + (filters ? "?" + filters : ""));
  }
</script>

<svelte:head><title>{tab} · tinyobserve</title></svelte:head>

<div class="page-head">
  <h1 tabindex="-1">Traces</h1>
  <button type="button" class="button" onclick={back}>Back to results</button>
</div>

<div class="panel trace-head">
  {#if failure}
    <div class="error-panel" role="alert">
      <h2 id="trace-title" tabindex="-1" bind:this={errorHeading}>Can't open the trace</h2>
      <p>{failure.sentence}</p>
      {#if failure.retry}
        <button type="button" class="button" onclick={() => openTrace(current)}>Try again</button>
      {/if}
    </div>
  {:else}
    <h2 id="trace-title" tabindex="-1" bind:this={heading}>{title}</h2>
    {#if trace}
      {@const data = trace.data}
      {@const date = new Date(millis(data.start_unix_nano))}
      <p class="meta">
        {#if data.error}<span class="sev sev-error">ERROR</span>{/if}
        <span class:muted={!data.root?.service}>{data.root?.service || "(no service)"}</span>
        <time datetime={date.toISOString()}>{rowTime(date, wide.current)}</time>
        <span class="mono">{fmtDuration(data.duration_nanos)}</span>
        <span>{plural(data.span_count)}</span>
      </p>
      <p class="trace-id"><span>Trace ID</span> <span class="id">{data.trace_id}</span></p>
      {#if trace.truncated || trace.incomplete}
        <div class="notices">
          {#if trace.truncated}
            <div class="notice">
              <h3>This trace is too large to show whole</h3>
              <p>Showing the first {trace.returned} of {data.span_count.toLocaleString("en-US")} spans, earliest first. Spans after that are left out.</p>
            </div>
          {/if}
          {#if trace.incomplete}
            <div class="notice">
              <h3>Part of this trace is missing</h3>
              <p>
                Some spans of this trace are not stored, often because retention deleted an older day. Spans whose parent is missing are shown at the top level and marked "(parent missing)".
              </p>
            </div>
          {/if}
        </div>
      {/if}
    {/if}
  {/if}
  <p class="status" role="status">{status}</p>
</div>

{#if trace && !failure}
  <div class="trace-body">
    <Waterfall
      bind:this={waterfall}
      built={trace.built}
      t0={trace.t0}
      total={trace.total}
      {open}
      {selected}
      onselect={(n) => choose(n, true)}
      ontoggle={toggle}
      onexpand={expandAll}
      ontitle={showDetails}
    />
    <SpanDetail
      node={trace.built.nodes[selected]}
      t0={trace.t0}
      {filters}
      onback={() => waterfall?.row(selected)?.focus()}
    />
  </div>
{/if}

<style>
  .trace-head {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }

  h2 {
    overflow-wrap: anywhere;
  }

  .meta {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-1) var(--space-3);
    font-size: var(--text-sm);
  }

  .meta time,
  .mono {
    font-family: var(--font-mono);
  }

  .muted,
  .trace-id {
    color: var(--color-text-muted);
  }

  .trace-id {
    font-size: var(--text-sm);
  }

  .id {
    color: var(--color-text);
    font-family: var(--font-mono);
    overflow-wrap: anywhere;
  }

  .notices {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }

  .notice h3 {
    margin: 0;
    font-size: var(--text-md);
  }

  .trace-body {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: var(--space-2);
    align-items: start;
  }

  @media (min-width: 60rem) {
    .trace-body {
      grid-template-columns: minmax(0, 1fr) var(--detail-w);
    }
  }
</style>
