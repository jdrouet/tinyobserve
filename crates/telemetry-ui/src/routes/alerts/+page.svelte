<script>
  import { afterNavigate } from "$app/navigation";
  import { onDestroy, onMount, tick } from "svelte";
  import {
    alertHref,
    compact,
    condition,
    counts,
    groupText,
    loadAlerts,
    okAlerts,
    opened,
    openAlerts,
    settings,
    sortMonitors,
    spoken,
  } from "../../lib/alerts.js";
  import { NETWORK_ERROR, TZ, exactKeys, failure, local, millis } from "../../lib/logs.js";
  import { attentionText, nav, needAttention } from "../../lib/session.svelte.js";
  import { entry } from "../../lib/url.js";

  const STATES = {
    firing: ["error", "FIRING"],
    no_data: ["warn", "NO DATA"],
    ok: ["ok", "OK"],
  };

  let monitors = $state.raw();
  let checkedAt = $state(0);
  let status = $state("");
  let failed = $state("");
  let busy = $state(false);
  let controller;
  let heading;

  let firstLoad;

  onMount(() => (firstLoad = load()));
  let pending;

  // Kit commits the URL before swapping the page: if it is not the row's link, another navigation superseded the row.
  onDestroy(() => {
    controller?.abort();
    if (pending && location.href !== pending.href) opened.delete(pending.index);
  });

  function summary(list) {
    const n = needAttention(list);
    const need = n === 0 ? "No Alert needs attention" : attentionText(n);
    return `Checked at ${local(checkedAt).slice(11)}. ${need}. Times are in ${TZ}.`;
  }

  // Back from the Alert opened on this entry refocuses its row, unless the user moved focus or left meanwhile.
  afterNavigate(async ({ type, delta, from }) => {
    const index = entry().index;
    const mark = opened.get(index);
    opened.delete(index);
    if (!mark || type !== "popstate" || delta !== -1 || from?.route.id !== mark.route) return;
    const h1 = heading;
    await firstLoad;
    await tick();
    if (entry().index !== index || !h1?.isConnected || document.activeElement !== document.body) return;
    const link = [...document.querySelectorAll("a.alert-row")].find((a) => a.dataset.alert === mark.key);
    if (!link) return;
    const fold = link.closest("details");
    if (fold) fold.open = true;
    link.focus();
  });

  // `retry` is the Try again button; the heading takes focus only if the button still holds it.
  async function load(retry) {
    if (busy) return;
    busy = true;
    const prev = status;
    status = "Loading…";
    const mine = (controller = new AbortController());
    let result;
    try {
      result = await loadAlerts(mine.signal);
    } catch {
      if (!mine.signal.aborted) {
        failed = NETWORK_ERROR;
        nav.attention = 0;
        status = prev;
        busy = false;
      }
      return;
    }
    if (!result) return;
    if (result.error) {
      failed = failure(result.error, "alert listing");
      nav.attention = 0;
      status = prev;
    } else {
      for (const m of result.data.monitors) exactKeys(m.query.attributes);
      monitors = sortMonitors(result.data.monitors);
      nav.attention = needAttention(monitors);
      checkedAt = Date.now();
      failed = "";
      status = summary(monitors);
      if (retry && document.activeElement === retry) tick().then(() => heading?.focus());
    }
    busy = false;
  }
</script>

<svelte:head><title>Alerts · tinyobserve</title></svelte:head>

{#snippet row(m, a)}
  {@const [tone, word] = STATES[a.state]}
  {@const since = millis(a.since_unix_nano)}
  {@const key = m.name + "\n" + a.group}
  {@const fresh = (e) => (e.currentTarget.href = alertHref(m, a, Date.now()))}
  <li>
    <!-- The browser reads the href when it opens or copies the link, so each way in rebuilds it for now. -->
    <a
      class="alert-row"
      data-alert={key}
      href={alertHref(m, a, checkedAt)}
      onpointerdown={fresh}
      onauxclick={fresh}
      oncontextmenu={fresh}
      onclick={(e) => {
        const link = e.currentTarget;
        fresh(e);
        if (e.button === 0 && !e.ctrlKey && !e.metaKey && !e.shiftKey && !e.altKey && !e.defaultPrevented) {
          const index = entry().index;
          opened.set(index, { key, route: m.query.signal === "metrics" ? "/metrics" : "/" });
          pending = { index, href: link.href };
        }
      }}
    >
      <span class="sev sev-{tone} state">{word}</span>
      <span class="group">{groupText(a.group)}</span>
      <span class="for"
        ><span aria-hidden="true">{compact(checkedAt - since)}</span><span class="visually-hidden"
          >{spoken(checkedAt - since)}</span
        ></span
      >
      <time class="since" datetime={new Date(since).toISOString()}>{local(since).replace("T", " ")}</time>
      {#if a.notification_failed}
        <span class="sev sev-warn note">Notification failed</span>
      {/if}
      <span class="target"><span class="visually-hidden">Open in </span>{m.query.signal === "metrics" ? "Metrics" : "Logs"}</span>
    </a>
  </li>
{/snippet}

<div class="page-head">
  <h1 tabindex="-1" bind:this={heading}>Alerts</h1>
  <button type="button" class="button" aria-busy={busy ? "true" : undefined} onclick={() => load()}>
    {busy ? "Refreshing…" : "Refresh"}
  </button>
</div>

<p class="status" role="status" aria-atomic="true">{status}</p>

{#if failed}
  <div class="error-panel" role="alert">
    <h2>Error: Alerts could not be loaded.</h2>
    <p>{failed}</p>
    <button type="button" class="button" onclick={(e) => load(e.currentTarget)}>Try again</button>
  </div>
{/if}

{#if monitors}
  <div class="monitors" class:stale={busy || !!failed} aria-busy={busy ? "true" : undefined}>
    {#each monitors as m, i (m.name)}
      {@const open = openAlerts(m)}
      {@const ok = okAlerts(m)}
      <section class="panel" aria-labelledby="monitor-{i}">
        <div class="head">
          <h2 id="monitor-{i}">{m.name}</h2>
          <span class="condition">{condition(m)}</span>
          <span class="counts">{counts(m)}</span>
        </div>
        <p class="muted settings">{settings(m)}</p>
        {#if !m.alerts.length}
          <p class="muted">No Alert yet. The first check has not run.</p>
        {/if}
        {#if open.length}
          <ol>
            {#each open as a}
              {@render row(m, a)}
            {/each}
          </ol>
        {/if}
        {#if ok.length}
          <details>
            <summary>{ok.length} OK</summary>
            <ol>
              {#each ok as a}
                {@render row(m, a)}
              {/each}
            </ol>
          </details>
        {/if}
      </section>
    {:else}
      <div class="notice">
        No Monitors are configured. Monitors are defined in the [alerting] section of the config file.
      </div>
    {/each}
  </div>
{/if}

<style>
  .monitors {
    display: grid;
    gap: var(--space-2);
  }

  .stale {
    opacity: var(--opacity-stale);
  }

  .head {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    column-gap: var(--space-3);
    row-gap: var(--space-1);
  }

  .head h2 {
    overflow-wrap: anywhere;
    font-size: var(--text-md);
    font-weight: var(--weight-bold);
  }

  .condition {
    min-width: 0;
    overflow-wrap: anywhere;
  }

  .counts {
    margin-inline-start: auto;
    font-size: var(--text-sm);
  }

  .panel > p {
    overflow-wrap: anywhere;
    margin: var(--space-1) 0 0;
    font-size: var(--text-sm);
  }

  ol {
    margin: var(--space-2) 0 0;
    padding: 0;
    list-style: none;
  }

  details {
    margin-block-start: var(--space-2);
  }

  summary {
    display: list-item;
    align-content: center;
    min-height: var(--row-h);
    cursor: pointer;
    font-size: var(--text-sm);
  }

  li {
    border-bottom: var(--border-width) solid var(--color-divider);
  }

  .alert-row {
    display: grid;
    grid-template-columns: auto 1fr auto;
    grid-template-areas:
      "state for since"
      "group group target";
    column-gap: var(--space-2);
    align-items: center;
    min-height: var(--row-h);
    padding: var(--space-1) var(--space-2);
    color: inherit;
    text-decoration: none;
  }

  .alert-row:hover {
    background: var(--color-surface);
  }

  .alert-row:focus-visible {
    outline-offset: calc(-1 * var(--focus-width));
  }

  .target {
    grid-area: target;
    justify-self: end;
    font-size: var(--text-sm);
    text-decoration: underline;
  }

  .group,
  .for,
  .since {
    font: var(--weight-regular) var(--text-sm) / var(--leading-tight) var(--font-mono);
  }

  .state {
    grid-area: state;
  }

  .group {
    grid-area: group;
    min-width: 0;
    overflow-wrap: anywhere;
  }

  .for {
    grid-area: for;
    text-align: right;
  }

  .since {
    grid-area: since;
  }

  .note {
    grid-column: 1 / -1;
  }

  /* At 200 % zoom on a phone no two cells fit one line, so each takes its own. */
  @media (width < 20rem) {
    .alert-row {
      grid-template-columns: minmax(0, 1fr);
      grid-template-areas: "state" "for" "since" "group" "target";
    }

    .for {
      text-align: start;
    }

    .target {
      justify-self: start;
    }

    .note {
      white-space: normal;
    }
  }

  @media (min-width: 60rem) {
    .alert-row {
      grid-template-columns: calc(var(--dot-size) + var(--space-2) + 7ch) minmax(0, 1fr) 7ch 19ch 8ch;
      grid-template-areas: "state group for since target";
      padding-block: 0;
    }

    .group {
      overflow: hidden;
      text-overflow: ellipsis;
      white-space: nowrap;
    }
  }
</style>
