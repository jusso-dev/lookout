/// <reference types="vitest/config" />
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { defineConfig, type Plugin } from "vite";
import react from "@vitejs/plugin-react";
import pkg from "./package.json" with { type: "json" };

const apiTarget = process.env.VITE_API_PROXY_TARGET ?? "http://localhost:8080";

/**
 * The production CSP from the nginx template, so the e2e preview runs under
 * the same policy as a real deployment and catches anything it would block.
 */
function productionCsp(): string {
  const template = readFileSync(
    new URL("./nginx/templates/security-headers.inc.template", import.meta.url),
    "utf8",
  );
  const match = /add_header Content-Security-Policy "([^"]+)"/.exec(template);
  if (!match?.[1]) throw new Error("CSP not found in the nginx security headers template");
  return match[1].replace("${LOOKOUT_WEB_CSP_CONNECT_SRC}", "");
}

/** e2e builds only: ship MSW's service worker next to index.html. */
function mswWorker(): Plugin {
  return {
    name: "lookout-msw-worker",
    apply: "build",
    generateBundle() {
      const file = createRequire(import.meta.url).resolve("msw/mockServiceWorker.js");
      this.emitFile({
        type: "asset",
        fileName: "mockServiceWorker.js",
        source: readFileSync(file, "utf8"),
      });
    },
  };
}

export default defineConfig(({ mode }) => ({
  plugins: [react(), ...(mode === "e2e" ? [mswWorker()] : [])],
  define: {
    __APP_VERSION__: JSON.stringify(pkg.version),
    __BUILD_ID__: JSON.stringify(process.env.LOOKOUT_BUILD_ID ?? (mode === "e2e" ? "e2e" : "dev")),
  },
  preview:
    mode === "e2e"
      ? {
          headers: {
            "Content-Security-Policy": productionCsp(),
            "X-Content-Type-Options": "nosniff",
          },
        }
      : {},
  server: {
    proxy: {
      "/api": { target: apiTarget, changeOrigin: false },
      "/healthz": { target: apiTarget, changeOrigin: false },
    },
  },
  build: {
    outDir: mode === "e2e" ? "dist-e2e" : "dist",
    sourcemap: false,
    target: "es2022",
  },
  test: {
    environment: "jsdom",
    globals: true,
    setupFiles: ["./src/test/setup.ts"],
    include: ["src/**/*.test.{ts,tsx}"],
    css: false,
    restoreMocks: true,
    coverage: {
      provider: "v8",
      reporter: ["text-summary", "lcov", "json-summary"],
      include: ["src/**/*.{ts,tsx}"],
      exclude: [
        "src/test/**",
        "src/mocks/**",
        "src/**/*.test.{ts,tsx}",
        "src/main.tsx",
        "src/vite-env.d.ts",
      ],
      // Floors sit a little under the current numbers (#149). Raise them as
      // coverage grows; never lower them to get a PR through.
      thresholds: {
        statements: 88,
        branches: 80,
        functions: 83,
        lines: 90,
      },
    },
  },
}));
