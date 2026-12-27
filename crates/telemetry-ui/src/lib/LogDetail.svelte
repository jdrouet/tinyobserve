<script>
  import Pairs from "./Pairs.svelte";
  import { logGroups, pretty, traceHref } from "./detail.js";
  import { rowTime } from "./logs.js";

  let { row, range, onclose } = $props();

  const log = $derived(row.log);
  const groups = $derived(logGroups(log));
  const href = $derived(traceHref(log, range));
</script>

<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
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
    <Pairs list={pairs} {href} />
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

  .detail-message {
    margin: var(--space-2) 0;
    font-family: var(--font-mono);
    font-size: var(--text-sm);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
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
