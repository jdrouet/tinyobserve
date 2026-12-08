<script>
  import { entries, millis, rowTime, utc } from "./logs.js";
  import Pairs from "./Pairs.svelte";
  import { after, fmtDuration } from "./traces.js";

  // `filters` is the results query that Links keep.
  let { node, t0, filters, onback } = $props();

  let section = $state();

  const span = $derived(node.span);
  const stamp = (nanos) => `${rowTime(new Date(millis(nanos)), true)} (${utc(nanos)})`;
  const service = $derived(span.resource_attributes?.["service.name"]);
  const info = $derived.by(() => {
    const s = span;
    const status = ["Unset", "OK", "Error"][s.status_code] ?? s.status_code;
    const pairs = [
      ["Service", service === undefined ? "(no service)" : service],
      ["Status", status + (s.status_message ? ": " + s.status_message : "")],
      ["Kind", ["Unspecified", "Internal", "Server", "Client", "Producer", "Consumer"][s.kind] ?? s.kind],
      ["Start", stamp(s.start_time_unix_nano)],
      ["Offset", `${fmtDuration(node.start - t0)} after the trace start`],
      ["Duration", fmtDuration(after(s.end_time_unix_nano, node.start))],
      ["Span ID", s.span_id],
      ["Parent span ID", /^0*$/.test(s.parent_span_id) ? "None" : s.parent_span_id + (node.orphan ? " (not stored)" : "")],
    ];
    if (s.trace_state) pairs.push(["Trace state", s.trace_state]);
    if (s.flags) pairs.push(["Flags", s.flags]);
    if (s.scope_name || s.scope_version) pairs.push(["Scope", `${s.scope_name} ${s.scope_version}`.trim()]);
    return pairs;
  });
  const href = (link) => `/traces/${link.trace_id}?${filters ? filters + "&" : ""}span=${link.span_id}`;

  // Another span starts at the top of the panel.
  $effect(() => {
    node;
    section.scrollTop = 0;
  });
</script>

<section class="panel span-detail" aria-labelledby="span-title" bind:this={section}>
  <h3 id="span-title" class="title" tabindex="-1">{span.name}</h3>
  <button type="button" class="button" onclick={onback}>Back to the waterfall</button>
  <h3>Span</h3>
  <Pairs list={info} />
  <h3>Span attributes</h3>
  <Pairs list={entries(span.attributes)} />
  <h3>Resource attributes</h3>
  <Pairs list={entries(span.resource_attributes)} />
  <h3>Events ({span.events.length})</h3>
  {#if span.events.length}
    <ol>
      {#each span.events as event}
        <li>
          <span class="mono">+{fmtDuration(after(event.time_unix_nano, node.start))} {event.name}</span>
          {#if entries(event.attributes).length}
            <h4>Attributes</h4>
            <Pairs list={entries(event.attributes)} />
          {/if}
        </li>
      {/each}
    </ol>
  {:else}
    <p class="none">None</p>
  {/if}
  <h3>Links ({span.links.length})</h3>
  {#if span.links.length}
    <ol>
      {#each span.links as link}
        <li>
          Trace ID <a class="mono" href={href(link)}>{link.trace_id}</a>, span {link.span_id}{link.trace_state ? `, state ${link.trace_state}` : ""}
          {#if entries(link.attributes).length}
            <h4>Attributes</h4>
            <Pairs list={entries(link.attributes)} />
          {/if}
        </li>
      {/each}
    </ol>
  {:else}
    <p class="none">None</p>
  {/if}
</section>

<style>
  .span-detail {
    min-width: 0;
  }

  h3,
  h4 {
    margin: var(--space-3) 0 0;
    font-size: var(--text-sm);
    font-weight: var(--weight-bold);
    overflow-wrap: anywhere;
  }

  .title {
    margin-block-start: 0;
    font-family: var(--font-mono);
    font-size: var(--text-md);
  }

  .span-detail > .button {
    margin-block-start: var(--space-2);
  }

  .none {
    color: var(--color-text-muted);
  }

  ol {
    margin: 0;
    padding-inline-start: var(--space-4);
  }

  li {
    margin-block-start: var(--space-2);
  }

  .mono {
    font-family: var(--font-mono);
    font-size: var(--text-sm);
    overflow-wrap: anywhere;
  }

  @media (min-width: 60rem) {
    .span-detail {
      position: sticky;
      top: var(--space-3);
      max-height: calc(100dvh - 2 * var(--space-3));
      overflow-y: auto;
    }
  }
</style>
