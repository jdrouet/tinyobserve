# Day files get new indexes at startup

Amended by ADR 0045: metrics day files also get series_names_list, the names listing reads it instead of scanning the table, and a file without it is read through series_name with a partial sort.

Note: the failure log lines now name the index: `Series index <index> failed for metrics day file <day>: <err>`. A failure that concerns no single index logs `Series indexes failed for metrics day file <day>: <err>`, or `Series indexes failed: <err>` when the metrics folder cannot be listed.

Note: the success line now says `Series indexes added to metrics day files: N`. N counts the files that lacked series_name, series_names_list or both and got every missing index (ADR 0045).

Amended by ADR 0059: the startup backfill is a writer job of its own, which the binary runs after the first Retention pass and before the first disk cap reading.

Amends ADR 0005. The tags of a metric read the whole `series` table of each metrics day file, because the table had no index on the name (issue #221). Metrics day files now have `series_name ON series(name)`.

1. **Writer only.** Only the storage writer applies the day-file schema. Readers open day files read-only, so they cannot build an index. A day file the writer creates or reopens gets the index, and the writer adds it to a file that lacks it.
2. **Startup backfill.** During the first Retention pass at startup, after expired days are deleted and before the pass gets its reply, the storage writer adds the index to every existing metrics day file that lacks it. The disk cap measures after that pass, so its first reading includes the index bytes. The writer logs `Series name index added to metrics day files: N` when N is above 0. It never creates a file for this.
3. **An optimisation, not a duty.** A failed build is logged as `Series index <index> failed for metrics day file <day>: <err>`. It never fails a write and never counts towards the consecutive write failures of ADR 0010. That file keeps answering with a full scan, and a later start tries again. A failed listing of the metrics folder is logged as `Series indexes failed: <err>`.
4. **Names listing.** The names listing keeps its table scan (`NOT INDEXED`). It reads every Series, and the name index would add a row lookup per Series.
5. **Tags in the API.** The UI shows at most 50 tags, then "and N more keys". The REST API and the MCP server still return every tag.
6. **Not breaking.** Operators do nothing and there is no schema version. Older binaries ignore the index.

Consequences:

- The first start after the upgrade takes longer, once: one pass over the `series` table of each metrics day file. The listeners open after it, because startup waits for Retention.
- Every later start opens each metrics day file once to check for the index.
- Each new Series also updates the index. Its bytes count towards the disk cap.

## Considered Options

- **Lazy only, adding the index when a day is written again**: rejected. Older days keep scanning until Retention deletes them.
- **Composite index on name, kind, monotonic and unit**: rejected. The aggregate query is ordered by Series id, so the engine would sort every Series of that name before the first row, outside the query limits and the cancellation check.
- **Build the index on read**: rejected. Readers are read-only.
- **A cap on tag keys in the API**: rejected. It would change REST and MCP replies for a display problem. The UI caps the list instead.
