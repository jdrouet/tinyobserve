# Dashboards are defined in config and served by the query API

Dashboards live in the TOML config file under `[[dashboards]]`, like Monitors (ADR 0002), or one per file in a `dashboards` directory, so `config.toml` does not grow with every Dashboard (story #213). The `telemetry` core crate owns the section. There is no `dashboards` crate, because it would have no ports to justify one (ADR 0003).

1. **Panel Query.** A Panel Query uses the metric Monitor fields: `metric`, `aggregation`, `by` and `attributes`. It has no `step_secs`: the browser picks the step from the time range it shows.
2. **Panel kind.** `kind` is a required tag on each Panel. A Panel without it is a config error.
3. **Endpoint.** `POST /api/dashboards` lists the Dashboards. It follows ADR 0004: POST only, `Content-Type: application/json`, and the API token as a Bearer header or the session cookie. The Dashboards are encoded on each request from a live source, so a reload shows at once.
4. **Reload.** `SIGHUP` reloads the Dashboards with the Monitors (ADR 0002). Every file is validated with the config first. Any error in the config or in a Dashboard file keeps the previous Monitors and Dashboards and logs the setting that failed, naming the file.
5. **The directory.** `Config::load` reads the optional `dashboards` directory next to the config file. There is no setting for it. A missing directory means no files.
6. **The files.** Each `*.toml` file is one Dashboard (a symlink to a file is followed), named after the file stem. The file holds `title`, `range`, `[variable]` and `[[panels]]` at the top level. A `name` key or a `[[dashboards]]` wrapper is refused. Other files, hidden files and subdirectories are ignored. A file the service cannot read is logged with its path and skipped, and the other Dashboards load (story #260).
7. **Order and names.** The Dashboards of `config.toml` come first, then the files by name. A name used twice is refused, and the message names both places.

Non-goals: subdirectories, formats other than TOML, and Monitors in files.

## Considered Options

- **A new `dashboards` crate**: rejected. It has no port yet, so it would only hold types and validation, which the core crate already does for other config.
- **`[[api.dashboards]]` owned by the API adapter**: rejected. It ties the definitions to one adapter and the Panel Query to the metric Monitor fields that the core owns.
- **An `Alerts`-style port injected by the binary** (ADR 0008): rejected. Dashboards are static config with no store or other context to read, so the port would add indirection for nothing.
- **A port for the live source**: rejected. The binary passes a `watch` receiver to the API, which is the seam the `Alerts` port would add without a trait.
- **A `dashboards_dir` setting**: rejected. A fixed place next to the config file needs no setting.
- **A `name` key in the file**: rejected. A second source for the name allows a mismatch with the file name.
- **Per-file partial reload**: rejected. It breaks the all-or-nothing reload.
