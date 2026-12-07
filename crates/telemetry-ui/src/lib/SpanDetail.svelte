<script>
  import { entries, millis, pretty, rowTime, utc } from "./logs.js";
  import { fmtDuration } from "./traces.js";

  // `filters` is the results query that Links keep.
  let { node, t0, filters, onback } = $props();

  let section = $state();

  const span = $derived(node.span);
  const after = (nanos) => {
    const gap = BigInt(nanos) - node.start;
    return gap > 0n ? gap : 0n;
  };
  const stamp = (nanos) => `${rowTime(new Date(millis(nanos)), true)} (${utc(nanos)})`;
  const service = $derived(span.resource_attributes?.["service.name"]);
  const info = $derived.by(() => {
    const s = span;
    const status = ["Unset", "OK", "Error"][s.status_code] ?? s.status_code;
    const pairs = [
      ["Service", service === undefined ? "(no service)" : service],
      ["Status", status + (s.status_message ? ": " + s.status_message : "")],
    ];
    pairs.push(
      ["Kind", ["Unspecified", "Internal", "Server", "Client", "Producer", "Consumer"][s.kind] ?? s.kind],
      ["Start", stamp(s.start_time_unix_nano)],
      ["Offset", `${fmtDuration(node.start - t0)} after the trace start`],
      ["Duration", fmtDuration(after(s.end_time_unix_nano))],
      ["Span ID", s.span_id],
      ["Parent span ID", /^0*$/.test(s.parent_span_id) ? "None" : s.parent_span_id + (node.orphan ? " (not stored)" : "")],
    );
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

{#snippet pairs(list)}
  {#if list.length}
    <dl>
      {#each list as [key, value]}
        <dt>{key}</dt>
        <dd>
          {#if value !== null && typeof value === "object"}
            <pre>{pretty(value)}</pre>
          {:else}
            {String(value)}
          {/if}
        </dd>
      {/each}
    </dl>
  {:else}
    <p class="none">None</p>
  {/if}
{/snippet}

<section class="panel span-detail" aria-labelledby="span-title" bind:this={section}>
  <h3 id="span-title" class="title" tabindex="-1">{span.name}</h3>
  <button type="button" class="button" onclick={onback}>Back to the waterfall</button>
  <h3>Span</h3>
  {@render pairs(info)}
  <h3>Span attributes</h3>
  {@render pairs(entries(span.attributes))}
  <h3>Resource attributes</h3>
  {@render pairs(entries(span.resource_attributes))}
  <h3>Events ({span.events.length})</h3>
  {#if span.events.length}
    <ol>
      {#each span.events as event}
        <li>
          <span class="mono">+{fmtDuration(after(event.time_unix_nano))} {event.name}</span>
          {#if entries(event.attributes).length}
            <h4>Attributes</h4>
            {@render pairs(entries(event.attributes))}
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
            {@render pairs(entries(link.attributes))}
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

  pre {
    margin: 0;
    font-family: var(--font-mono);
    font-size: var(--text-sm);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }

  dl {
    display: grid;
    grid-template-columns: minmax(6rem, 40%) 1fr;
    column-gap: var(--space-2);
    margin: 0;
  }

  dt,
  dd {
    min-width: 0;
    min-height: var(--row-h);
    margin: 0;
    border-bottom: var(--border-width) solid var(--color-divider);
    font-family: var(--font-mono);
    font-size: var(--text-sm);
    overflow-wrap: anywhere;
  }

  dt {
    overflow-wrap: break-word;
    color: var(--color-text-muted);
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
