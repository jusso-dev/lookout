/**
 * Mock API for the e2e build only (`vite build --mode e2e`). Reuses the
 * Vitest MSW handlers and in-memory db, seeded on every page load, so
 * Playwright runs need no backend. Never part of the production bundle:
 * main.tsx imports this behind a build-time constant.
 */
import { http, HttpResponse } from "msw";
import { setupWorker } from "msw/browser";
import { db, seedDefault, signedOut } from "../test/db";
import { makeChange } from "../test/fixtures";
import { handlers } from "../test/handlers";

declare global {
  interface Window {
    /** Test hooks for Playwright: inspect and change the mock backend. */
    __lookoutMock?: {
      db: typeof db;
      makeChange: typeof makeChange;
      signedOut: typeof signedOut;
    };
  }
}

const STORAGE_KEY = "lookout.e2e.db";

export async function startMockApi(): Promise<void> {
  // State survives reloads within a tab (each Playwright test gets a fresh one).
  const saved = sessionStorage.getItem(STORAGE_KEY);
  if (saved) Object.assign(db, JSON.parse(saved) as typeof db);
  else seedDefault();
  window.addEventListener("pagehide", () => {
    // Never persist the mock password; after a reload it is the default again.
    const state = JSON.stringify(db, (key, value: unknown) =>
      key === "password" ? undefined : value,
    );
    sessionStorage.setItem(STORAGE_KEY, state);
  });
  window.__lookoutMock = { db, makeChange, signedOut };
  const config = http.get("/config.json", () =>
    HttpResponse.json({ apiBaseUrl: "/api/v1", aiEnabled: true, authMode: "none", version: "e2e" }),
  );
  await setupWorker(config, ...handlers).start({
    onUnhandledRequest: "bypass",
    quiet: true,
  });
}
