import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { manifest } from "./.svelte-kit/output/server/manifest.js";

const page = manifest.routes.find((r) => r.id === "/")?.page;
if (!page) throw new Error("no / page in the SvelteKit manifest");
if (!manifest.client || !manifest.nodes) throw new Error("SvelteKit manifest has no client or nodes");

const chunks = JSON.parse(readFileSync(".svelte-kit/output/client-chunks.json", "utf8"));
const bare = (f) => f.replace(/^\//, "");
const nodes = [];
for (const i of [...page.layouts, ...page.errors, page.leaf]) if (i !== undefined) nodes.push(await manifest.nodes[i]());

// Kit lists a dynamically imported module's CSS in the node's stylesheets for SSR; the client loads it only with that import (ADR 0040).
const js = new Set([...manifest.client.imports, ...nodes.flatMap((n) => n.imports)].map(bare));
for (const f of js) if (!chunks.some((c) => c.file === f)) throw new Error(`first-load JS ${f} has no client chunk`);
const css = new Set(manifest.client.stylesheets.map(bare));
for (const chunk of chunks) if (js.has(chunk.file)) for (const f of chunk.css) css.add(f);
if (!css.size) throw new Error("no first-load CSS found");
for (const f of nodes.flatMap((n) => n.stylesheets.map(bare)))
  if (!css.has(f) && !chunks.some((c) => c.css.includes(f))) throw new Error(`first-load CSS ${f} belongs to no chunk`);

const files = new Set(["index.html", ...js, ...css]);
const html = readFileSync("build/index.html", "utf8");
for (const [, p] of html.matchAll(/(?:src|href)="\/(?!\/)([^"]*)"/g)) {
  if (!p.includes("//") && !/^[a-z][a-z0-9+.-]*:/i.test(p)) files.add(p);
}
const list = [...files].sort();
for (const f of list) if (!existsSync(`build/${f}`)) throw new Error(`first-load file missing from build: ${f}`);
writeFileSync("build/first-load.txt", list.join("\n") + "\n");

// Code of a lazy page must stay out of the first load. A chunk that holds any of it is owned, even if the Logs page also loads it.
const OWNED = {
  Metrics: [/\/src\/routes\/metrics\//, /\/src\/lib\/Chart\.svelte/, /\/src\/lib\/metrics\.js/, /\/node_modules\/uplot\//],
  Traces: [/\/src\/routes\/traces\//, /\/src\/lib\/traces\.js/, /\/src\/lib\/Waterfall\.svelte/, /\/src\/lib\/SpanDetail\.svelte/],
  Alerts: [/\/src\/routes\/alerts\//, /\/src\/lib\/alerts\.js/],
  "Log detail": [/\/src\/lib\/LogDetail\.svelte/, /\/src\/lib\/Pairs\.svelte/, /\/src\/lib\/detail\.js/],
  Dashboards: [/\/src\/routes\/dashboards\//, /\/src\/lib\/DashboardPanel\.svelte/, /\/src\/lib\/dashboards\.js/],
};
const owned = new Set();
for (const [group, patterns] of Object.entries(OWNED)) {
  const mine = new Set();
  for (const pattern of patterns) {
    const hits = chunks.filter((chunk) => chunk.modules.some((id) => pattern.test(id)));
    if (!hits.length) throw new Error(`no client chunk holds ${pattern} (${group})`);
    for (const chunk of hits) for (const f of [chunk.file, ...chunk.css]) mine.add(f);
  }
  if (![...mine].some((f) => f.endsWith(".css"))) throw new Error(`no CSS file belongs to the ${group} code`);
  const leaked = [...mine].filter((f) => list.includes(f));
  if (leaked.length) throw new Error(`${group} code is in the first load: ${leaked.join(", ")}`);
  for (const f of mine) owned.add(f);
}
console.log(`Files of lazy pages, not in the first load:\n${[...owned].sort().join("\n")}`);
