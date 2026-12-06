<script>
  import { entries, millis, pretty, realId, rowTime, utc } from "./logs.js";

  let { row, range, onclose } = $props();

  const log = $derived(row.log);
  const stamp = (nanos) => `${rowTime(new Date(millis(nanos)), true)} (${utc(nanos)})`;
  const traceHref = $derived(
    realId(log.trace_id, 32)
      ? `/traces?${range}#trace=${log.trace_id}${realId(log.span_id, 16) ? "&span=" + log.span_id : ""}`
      : "",
  );
  const info = $derived.by(() => {
    const pairs = [["Time", stamp(log.time_unix_nano)]];
    if (log.observed_time_unix_nano !== "0") pairs.push(["Observed time", stamp(log.observed_time_unix_nano)]);
    pairs.push(["Severity", `${log.severity_text} (${log.severity_number})`]);
    if (log.scope_name || log.scope_version) pairs.push(["Scope", `${log.scope_name} ${log.scope_version}`.trim()]);
    if (log.trace_id) pairs.push(["Trace ID", log.trace_id, true]);
    if (log.span_id) pairs.push(["Span ID", log.span_id]);
    if (log.flags) pairs.push(["Flags", log.flags]);
    return pairs;
  });
  const groups = $derived([
    ["Log attributes", entries(log.attributes)],
    ["Resource attributes", entries(log.resource_attributes)],
    ["Details", info],
  ]);
</script>

<aside
  class="panel detail"
  id="log-detail"
  aria-labelledby="detail-title"
  onkeydown={(event) => event.key === "Escape" && onclose()}
>
  <div class="detail-head">
    <h2 id="detail-title" tabindex="-1">
      <time datetime={row.date.toISOString()}>{rowTime(row.date, true)}</time>
      <span class="sev sev-{row.cls}"><span>{row.word}</span></span>
      <span>{row.service}</span>
    </h2>
    <button type="button" class="button" onclick={onclose}>Close</button>
  </div>
  <pre class="detail-message">{log.body === null ? "(no message)" : pretty(log.body)}</pre>
  {#each groups as [title, pairs]}
    <h3>{title}</h3>
    {#if pairs.length}
      <dl>
        {#each pairs as [key, value, builtIn]}
          <dt>{key}</dt>
          <dd>
            {#if value !== null && typeof value === "object"}
              <pre>{pretty(value)}</pre>
            {:else}
              {String(value)}
              {#if builtIn && traceHref}
                <a href={traceHref}>Open trace</a>
              {/if}
            {/if}
          </dd>
        {/each}
      </dl>
    {:else}
      <p class="none">None</p>
    {/if}
  {/each}
</aside>

<style>
  .detail {
    min-width: 0;
    animation: slide-in var(--duration-panel) var(--ease);
  }

  @keyframes slide-in {
    from {
      translate: var(--space-2) 0;
      opacity: 0;
    }
  }

  .detail-head {
    display: flex;
    align-items: flex-start;
    gap: var(--space-2);
  }

  h2 {
    flex: 1;
    min-width: 0;
    font-size: var(--text-md);
  }

  h2 time {
    font-family: var(--font-mono);
    font-size: var(--text-sm);
  }

  h3 {
    margin: var(--space-3) 0 0;
    font-size: var(--text-sm);
    font-weight: var(--weight-bold);
  }

  pre {
    margin: 0;
    font-family: var(--font-mono);
    font-size: var(--text-sm);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }

  .detail-message {
    margin-block: var(--space-2);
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

  @media (min-width: 60rem) {
    .detail {
      flex: none;
      width: var(--detail-w);
      min-height: 0;
      overflow: auto;
    }
  }

  @media (min-width: 60rem) and (max-width: 79.99rem) {
    .detail {
      position: absolute;
      inset-block: 0;
      inset-inline-end: 0;
      z-index: var(--z-overlay);
      box-shadow: var(--shadow-overlay);
    }
  }
</style>
