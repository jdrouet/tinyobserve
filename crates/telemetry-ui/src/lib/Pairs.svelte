<script>
  import { pretty } from "./detail.js";

  // `href` is the trace link shown after a built-in field.
  let { list, href } = $props();
</script>

{#if list.length}
  <dl>
    {#each list as [key, value, builtIn]}
      <dt>{key}</dt>
      <dd>
        {#if value !== null && typeof value === "object"}
          <pre>{pretty(value)}</pre>
        {:else}
          {String(value)}
          {#if builtIn && href}
            <a href={href}>Open trace</a>
          {/if}
        {/if}
      </dd>
    {/each}
  </dl>
{:else}
  <p class="muted">None</p>
{/if}

<style>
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

  pre {
    margin: 0;
    font-family: var(--font-mono);
    font-size: var(--text-sm);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
</style>
