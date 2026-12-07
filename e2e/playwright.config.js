import { defineConfig, devices } from "@playwright/test";

// Browser specs that pass against the Svelte UI (#87); each page story adds its spec.
const ported = ["app.spec.js", "pages.spec.js", "logs-page.spec.js", "logs.spec.js", "metrics-page.spec.js", "metrics.spec.js", "traces-page.spec.js", "traces.spec.js", "url-write.spec.js", "dashboards-page.spec.js", "dashboards.spec.js"];

export default defineConfig({
  testDir: "tests",
  forbidOnly: !!process.env.CI,
  retries: 0,
  workers: 1,
  reporter: "list",
  use: {
    baseURL: "http://tinyobserve:18080",
    trace: "retain-on-failure",
    screenshot: "only-on-failure",
  },
  projects: [
    { name: "seed", testMatch: "seed.setup.js" },
    { name: "collector", testMatch: "collector.spec.js" },
    { name: "mcp", testMatch: "mcp.spec.js", dependencies: ["seed"] },
    {
      name: "chromium",
      use: { ...devices["Desktop Chrome"] },
      dependencies: ["seed"],
      testMatch: ported,
    },
    {
      name: "firefox",
      use: { ...devices["Desktop Firefox"] },
      dependencies: ["seed"],
      testMatch: ported,
    },
  ],
});
