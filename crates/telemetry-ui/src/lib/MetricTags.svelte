<script>
  import { jsonText, keyText, parseAttrs, scalarText, SOURCE_TEXT } from "./logs.js";

  const MAX_TAGS = 50;
  let { state: tags, attributes, onpick, onretry } = $props();

  const plural = (n, one, many) => `${n.toLocaleString("en-US")} ${n === 1 ? one : many}`;

  // A value is a button only when its Attributes line reads back as exactly this key and value.
  function item(tag) {
    const rows = tag.values.map(({ value, series, type }) => {
      const text = typeof value === "string" ? value : value === null || typeof value === "object" ? jsonText(value) : scalarText(value);
      const line = `${keyText(tag.key)}=${typeof value === "string" ? `"${value}"` : text}`;
      const parsed = parseAttrs(line);
      const safe = SOURCE_TEXT || !(typeof value === "bigint" || Number.isInteger(value)) || Number.isSafeInteger(Number(value));
      const keys = parsed.attrs && Object.keys(parsed.attrs);
      const button = type !== "bytes" && safe && keys?.length === 1 && keys[0] === tag.key && parsed.attrs[tag.key] === value;
      return { text, series, bytes: type === "bytes", empty: type !== "bytes" && value === "", button, line, target: value };
    });
    return { key: tag.key, hint: `${tag.kind} attribute, ${plural(tag.value_count, "value", "values")}`, rows, more: tag.value_count - tag.values.length };
  }

  const items = $derived(tags.data?.tags.slice(0, MAX_TAGS).map(item));
  const extra = $derived(tags.data ? tags.data.tags.length - MAX_TAGS : 0);
  const current = $derived(parseAttrs(attributes).attrs);
  const summary = $derived.by(() => {
    if (tags.loading) return "Loading tags…";
    if (!tags.data) return "";
    const { series, tags: list } = tags.data;
    const where = `of ${tags.name} in this time range`;
    if (!series) return `No Series ${where}.`;
    const total = series.toLocaleString("en-US");
    return list.length ? `${total} Series ${where}, ${plural(list.length, "tag", "tags")}.` : `${total} Series ${where}. This metric has no tags.`;
  });
</script>

{#snippet value(row)}
  {#if row.empty}<span class="hint">(empty)</span>{:else}{row.text}{/if}
{/snippet}

<section class="panel tags" aria-labelledby="tags-heading" aria-busy={tags.loading ? "true" : undefined}>
  <h2 id="tags-heading">Tags</h2>
  <p id="tags-summary" role="status" class="summary">{summary}</p>
  {#if tags.error}
    <div class="error-panel" role="alert">
      <h2>Can't load the tags</h2>
      <p>{tags.error}</p>
      <button type="button" class="button" onclick={onretry}>Try again</button>
    </div>
  {:else if items}
    {#key tags.data}
      <ul id="tags-list">
        {#each items as { key, hint, rows, more }}
          <li>
            <details>
              <summary><span class="summary-line"><span class="tag-key">{key}</span><span class="hint">{hint}</span></span></summary>
              <table class="tag-values">
                <caption class="visually-hidden">Values of {key}</caption>
                <thead>
                  <tr>
                    <th scope="col">Value</th>
                    <th scope="col">Series</th>
                  </tr>
                </thead>
                <tbody>
                  {#each rows as row}
                    <tr>
                      <td class:has-button={row.button}>
                        {#if row.button}
                          <button
                            type="button"
                            class="tag-value"
                            aria-pressed={String(!!current && current[key] === row.target)}
                            aria-label="Show only {key}={row.empty ? '(empty)' : row.text}"
                            onclick={() => onpick(key, row.line)}
                          >
                            {@render value(row)}
                          </button>
                        {:else}
                          {@render value(row)}{#if row.bytes}{row.text && " "}<span class="hint">(bytes)</span>{/if}
                        {/if}
                      </td>
                      <td>{row.series.toLocaleString("en-US")}</td>
                    </tr>
                  {/each}
                </tbody>
              </table>
              {#if more > 0}
                <p class="hint">and {more} more</p>
              {/if}
            </details>
          </li>
        {/each}
      </ul>
    {/key}
    {#if extra > 0}
      <p class="hint" id="tags-more">and {extra.toLocaleString("en-US")} more {extra === 1 ? "key" : "keys"}</p>
    {/if}
  {/if}
</section>

<style>
  .tags {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }

  .tags[aria-busy="true"] ul,
  .tags[aria-busy="true"] #tags-more {
    opacity: var(--opacity-stale);
  }

  h2 {
    font-size: var(--text-md);
  }

  .summary {
    margin: 0;
    overflow-wrap: anywhere;
    color: var(--color-text-muted);
  }

  ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }

  summary {
    display: list-item;
    align-content: center;
    min-height: var(--control-h);
    font-weight: var(--weight-medium);
    overflow-wrap: anywhere;
    cursor: pointer;
  }

  .summary-line {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
  }

  .tag-key {
    font-family: var(--font-mono);
    font-size: var(--text-sm);
  }

  table {
    border-collapse: collapse;
  }

  th {
    padding: 0 var(--space-2);
    color: var(--color-text-muted);
    font-size: var(--text-xs);
    font-weight: var(--weight-bold);
    text-align: left;
  }

  td {
    padding: 0 var(--space-2);
    border-top: var(--border-width) solid var(--color-divider);
    font-family: var(--font-mono);
    font-size: var(--text-sm);
  }

  td:first-child {
    overflow-wrap: anywhere;
  }

  td.has-button {
    padding: 0;
  }

  th:last-child,
  td:last-child {
    text-align: right;
  }

  details > :not(summary) {
    margin-inline-start: var(--space-3);
  }

  .tag-value {
    justify-content: flex-start;
    width: 100%;
    height: auto;
    min-height: var(--row-h);
    padding: 0 var(--space-2);
    border: 0;
    border-radius: 0;
    background: none;
    color: var(--color-text);
    font: inherit;
    text-align: left;
    text-decoration: underline;
    overflow-wrap: anywhere;
  }

  .tag-value[aria-pressed="true"] {
    font-weight: var(--weight-bold);
    text-decoration: none;
  }
</style>
