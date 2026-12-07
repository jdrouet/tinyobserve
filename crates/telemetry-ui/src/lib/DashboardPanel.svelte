<script>
  import { MediaQuery } from "svelte/reactivity";
  import Chart from "./Chart.svelte";
  import { LEVELS, TEXT, heading, logGroups } from "./dashboards.js";
  import { pretty, realId, rowTime } from "./logs.js";

  let { i, card, onretry, onlimit } = $props();

  const wide = new MediaQuery("(min-width: 60rem)");
  const kind = $derived(card.panel.kind);
  const lines = $derived((card.panel.query.by?.length ? 1 : 0) + (card.panel.thresholds ? 1 : 0));
  const [loading, empty, failed] = $derived(TEXT[kind]);
  const trace = (log, range) =>
    realId(log.trace_id, 32) ? `/traces/${log.trace_id}?${range}${realId(log.span_id, 16) ? "&span=" + log.span_id : ""}` : "";
</script>

<section class="panel panel-{kind} lines-{lines}" aria-labelledby="panel-{i}-title" aria-busy={card.busy ? "true" : "false"}>
  <div class="panel-head">
    <h2 class="label" id="panel-{i}-title" tabindex="-1">{heading(card.panel)}</h2>
    {#if card.href}
      <a href={card.href} aria-describedby="panel-{i}-title">Open in Logs</a>
    {/if}
  </div>
  <div class="body" class:stale={card.busy && card.outcome}>
    {#if !card.outcome}
      <p class="status">{loading}</p>
    {:else if card.outcome === "empty"}
      <div class="notice">
        <h3>{empty}</h3>
        <p>{card.text}</p>
      </div>
    {:else if card.outcome === "failed"}
      <div class="error-panel">
        <h3>{failed}</h3>
        <p>{card.text}</p>
        <button type="button" class="button" onclick={onretry}>Try again</button>
      </div>
    {:else if kind === "timeseries"}
      {#if card.view.unit}
        <p class="hint" id="panel-{i}-unit">{card.view.unit}</p>
      {/if}
      {#if card.view.note}
        <p class="hint" id="panel-{i}-note">{card.view.note}</p>
      {/if}
      {#key card.view.chart}
        <Chart {...card.view.chart} {onlimit} />
      {/key}
    {:else if kind === "value"}
      <ul class="tiles">
        {#each card.view.tiles as tile}
          <li class="tile">
            {#if tile.label}
              <span class="tile-label">{tile.label}</span>
            {/if}
            {#if tile.level}
              <span class="sev sev-{LEVELS[tile.level][0]}">{LEVELS[tile.level][1]}</span>
            {/if}
            <p class="tile-value">{tile.text}{#if tile.unit}{" "}<span>{tile.unit}</span>{/if}</p>
          </li>
        {/each}
      </ul>
    {:else}
      {#key card.view}
      <ol class="logs" aria-label="Log lines, newest first">
        {#each card.view.rows as { log, date, word, cls, service, noService, msg }}
          <li>
            <details>
              <summary class="log-row">
                <time datetime={date.toISOString()}>{rowTime(date, wide.current)}</time>
                <span class="sev sev-{cls}"><span>{word}</span></span>
                <span class="svc" class:muted={noService}>{service}</span>
                <span class="msg" class:muted={log.body === null}>{msg}</span>
              </summary>
              <div class="detail">
                <pre>{log.body === null ? "(no message)" : pretty(log.body)}</pre>
                {#each logGroups(log) as [title, pairs]}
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
                            {#if builtIn && trace(log, card.view.range)}
                              <a href={trace(log, card.view.range)}>Open trace</a>
                            {/if}
                          {/if}
                        </dd>
                      {/each}
                    </dl>
                  {:else}
                    <p class="muted">None</p>
                  {/if}
                {/each}
              </div>
            </details>
          </li>
        {/each}
      </ol>
      {/key}
      {#if card.view.more}
        <p class="muted">Older lines may match too. Open in Logs to see them.</p>
      {/if}
    {/if}
  </div>
</section>

<style>
  .panel {
    display: grid;
    align-content: start;
    gap: var(--space-3);
    min-width: 0;
  }

  .panel-head {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-1) var(--space-3);
  }

  .panel-head h2 {
    flex: 1 1 auto;
    min-width: 0;
  }

  .panel-head a {
    display: inline-flex;
    align-items: center;
    min-height: var(--control-h);
    font-size: var(--text-sm);
  }

  .body {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    align-content: start;
    min-height: var(--reserve);
    gap: var(--space-3);
    min-width: 0;
    overflow-wrap: anywhere;
  }

  h3 {
    margin: var(--space-3) 0 0;
    font-size: var(--text-sm);
    font-weight: var(--weight-bold);
  }

  .notice h3,
  .error-panel h3 {
    margin: 0;
    font-size: var(--text-md);
  }

  .panel-timeseries {
    --reserve: calc(2 * var(--text-sm) * var(--leading) + var(--chart-height) + var(--row-h) + 5 * var(--border-width) + var(--control-h) + 4 * var(--space-3));
  }

  .panel-logs {
    --reserve: var(--chart-height);
    grid-column: 1 / -1;
  }

  .panel-value {
    --reserve: calc(var(--text-value) * var(--leading) + 2 * var(--space-2) + var(--lines, 0) * (var(--text-sm) * var(--leading) + var(--space-1)));
    flex: 1 1 14rem;
  }

  .lines-1 {
    --lines: 1;
  }

  .lines-2 {
    --lines: 2;
  }

  .stale {
    opacity: 0.6;
  }

  .tiles,
  .logs {
    margin: 0;
    padding: 0;
    list-style: none;
  }

  .tiles {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
  }

  .tile {
    display: flex;
    flex: 1 1 8rem;
    flex-direction: column;
    gap: var(--space-1);
    min-width: 0;
    padding: var(--space-2) var(--space-3);
    border-radius: var(--radius);
    background: var(--color-surface);
  }

  .tile-label {
    color: var(--color-text-muted);
    font-family: var(--font-mono);
    font-size: var(--text-sm);
  }

  .tile-value {
    font-size: var(--text-value);
    font-weight: var(--weight-bold);
  }

  .tile-value span {
    color: var(--color-text-muted);
    font-size: var(--text-lg);
    font-weight: var(--weight-regular);
  }

  .logs {
    border-top: var(--border-width) solid var(--color-divider);
  }

  summary.log-row {
    cursor: pointer;
  }

  summary.log-row:hover {
    background: var(--color-surface);
  }

  details[open] > summary.log-row {
    background: var(--color-accent-subtle);
  }

  summary.log-row:focus-visible {
    outline-offset: calc(-1 * var(--focus-width));
  }

  .detail {
    padding: var(--space-2);
  }

  pre {
    margin: var(--space-2) 0;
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
    color: var(--color-text-muted);
  }
</style>
