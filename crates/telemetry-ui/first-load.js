import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { manifest } from "./.svelte-kit/output/server/manifest.js";

const page = manifest.routes.find((r) => r.id === "/")?.page;
if (!page) throw new Error("no / page in the SvelteKit manifest");
if (!manifest.client || !manifest.nodes) throw new Error("SvelteKit manifest has no client or nodes");

const files = new Set(["index.html", ...manifest.client.imports, ...manifest.client.stylesheets]);
for (const i of [...page.layouts, ...page.errors, page.leaf]) {
  if (i === undefined) continue;
  const node = await manifest.nodes[i]();
  for (const f of [...node.imports, ...node.stylesheets]) files.add(f);
}
const html = readFileSync("build/index.html", "utf8");
for (const [, p] of html.matchAll(/(?:src|href)="\/(?!\/)([^"]*)"/g)) {
  if (!p.includes("//") && !/^[a-z][a-z0-9+.-]*:/i.test(p)) files.add(p);
}
const list = [...files].map((f) => f.replace(/^\//, "")).sort();
for (const f of list) if (!existsSync(`build/${f}`)) throw new Error(`first-load file missing from build: ${f}`);
writeFileSync("build/first-load.txt", list.join("\n") + "\n");
