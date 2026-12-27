import { mkdirSync, writeFileSync } from "node:fs";
import { relative } from "node:path";
import adapter from "@sveltejs/adapter-static";
import { sveltekit } from "@sveltejs/kit/vite";
import { defineConfig } from "vite";

// Drops the announcer's inline style, which the CSP blocks (ADR 0035). Fails the build if SvelteKit changes it.
const done = new Set();
const announcerWithoutStyle = {
  name: "announcer-without-style",
  enforce: "pre",
  apply: "build",
  buildStart() {
    done.delete(this.environment.name);
  },
  transform(code, id) {
    if (!id.endsWith("/@sveltejs/kit/src/runtime/components/root.svelte")) return;
    const re = /(id="svelte-announcer"[^>]*?)\s+style="[^"]*"/g;
    if ((code.match(re) ?? []).length !== 1) throw new Error("svelte-announcer style not found once");
    done.add(this.environment.name);
    return code.replace(re, "$1");
  },
  buildEnd() {
    if (!done.has(this.environment.name)) throw new Error("svelte-announcer was not transformed");
  },
};

const KIT_CLIENT = "/@sveltejs/kit/src/runtime/client/";
const KIT_CLIENT_RE = RegExp.escape(KIT_CLIENT);

// Lists each client JS chunk with its module ids and CSS, outside build/, for first-load.js to prove the Metrics, Traces and Dashboards code stays out of the first load.
// Also fails the build if start.js imports more than the payload and preload chunks (ADR 0038).
const clientChunks = {
  name: "client-chunks",
  apply: "build",
  applyToEnvironment: (environment) => environment.name === "client",
  generateBundle(_, bundle) {
    const chunks = Object.values(bundle)
      .filter((item) => item.type === "chunk")
      .map((chunk) => ({ file: chunk.fileName, modules: chunk.moduleIds, css: [...(chunk.viteMetadata?.importedCss ?? [])] }));
    const start = Object.values(bundle).find((c) => c.type === "chunk" && c.facadeModuleId?.endsWith(`${KIT_CLIENT}entry.js`));
    if (!start) throw new Error("start.js must import only the payload and preload chunks: start chunk not found");
    const allowed = new RegExp(`${KIT_CLIENT_RE}payload\\.js$|vite\\/preload-helper\\.js$`);
    for (const file of start.imports) {
      const { moduleIds } = bundle[file];
      if (!moduleIds.every((id) => allowed.test(id)))
        throw new Error(`start.js must import only the payload and preload chunks: ${file} holds ${moduleIds.join(", ")}`);
    }
    mkdirSync(".svelte-kit/output", { recursive: true });
    writeFileSync(".svelte-kit/output/client-chunks.json", JSON.stringify(chunks));
  },
};

// Short scope classes (ADR 0038), hashed from the source path so an id changes only when a styled file is added or renamed.
const scopes = new Map();
const cssHash = ({ hash, filename }) => {
  const id = `_${hash(relative(import.meta.dirname, filename)).slice(-2)}`;
  if ((scopes.get(id) ?? filename) !== filename) throw new Error(`two components share the CSS scope ${id}: lengthen it`);
  scopes.set(id, filename);
  return id;
};

// Drops uPlot statics the app never calls so they are tree-shaken (ADR 0038). Fails the build if uPlot changes them.
const UPLOT_UNUSED = ["uPlot.join = join;", "(paths.stepped = stepped);", "(paths.bars    = bars);", "(paths.spline  = monotoneCubic);"];
let uplotDone = false;
const uplotTrimmed = {
  name: "uplot-trimmed",
  apply: "build",
  applyToEnvironment: (environment) => environment.name === "client",
  buildStart() {
    uplotDone = false;
  },
  transform(code, id) {
    if (!id.endsWith("/node_modules/uplot/dist/uPlot.esm.js")) return;
    for (const line of UPLOT_UNUSED) if (code.split(line).length !== 2) throw new Error(`uPlot: ${line} not found once`);
    uplotDone = true;
    return UPLOT_UNUSED.reduce((out, line) => out.replace(line, ""), code);
  },
  buildEnd() {
    if (!uplotDone) throw new Error("uPlot was not trimmed");
  },
};

const onwarn = (warning) => {
  throw new Error(`${warning.filename}: ${warning.message}`);
};

export default defineConfig({
  plugins: [uplotTrimmed, announcerWithoutStyle, clientChunks, sveltekit({ adapter: adapter({ fallback: "index.html" }), compilerOptions: { discloseVersion: false, cssHash }, onwarn })],
  // The CSP allows no data: URLs, so no asset may be inlined.
  build: { assetsInlineLimit: 0 },
  environments: {
    client: {
      build: {
        rolldownOptions: {
          output: {
            // "shared" takes svelte and clsx whole and app modules only if on the first load: never route pages or lazy-only code. e2e finds
            // chunks by their text, and the OWNED check catches only the modules it lists (ADR 0038). The log detail modules are the one
            // lazy group (ADR 0040). start.js must import only the payload and preload chunks: Kit reads the payload when its runtime evaluates.
            codeSplitting: {
              groups: [
                { name: "payload", test: new RegExp(`${KIT_CLIENT_RE}payload\\.js$`), priority: 2 },
                {
                  name: "shared",
                  priority: 1,
                  test: /node_modules\/(svelte|clsx)\/|\/src\/lib\/(logs\.js|session\.svelte\.js|url\.js|RangeFields\.svelte)|\/src\/routes\/\+(layout|error)\.svelte/,
                },
                { name: "detail", priority: 0, test: /\/src\/lib\/(LogDetail\.svelte|Pairs\.svelte|detail\.js)$/ },
              ],
            },
          },
        },
      },
    },
  },
});
