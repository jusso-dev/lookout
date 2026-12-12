import { defineConfig, devices } from "@playwright/test";

/**
 * Full-stack Playwright + axe suite (#148) run against a live Docker Compose
 * stack (`docker-compose.yml` + `docker-compose.test.yml`).
 */
export default defineConfig({
  testDir: "./e2e-compose",
  outputDir: "./test-results-compose",
  fullyParallel: false,
  forbidOnly: Boolean(process.env.CI),
  retries: 0,
  workers: 1,
  timeout: 120_000,
  expect: {
    timeout: 15_000,
  },
  reporter: process.env.CI
    ? [["github"], ["html", { outputFolder: "playwright-report-compose", open: "never" }]]
    : [["list"], ["html", { outputFolder: "playwright-report-compose", open: "never" }]],
  use: {
    baseURL: process.env.E2E_BASE_URL ?? "http://localhost:8080",
    trace: "retain-on-failure",
    screenshot: "only-on-failure",
  },
  projects: [{ name: "chromium", use: { ...devices["Desktop Chrome"] } }],
});
