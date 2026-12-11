import type { ChangeDetail, Snapshot, Watch } from "../api/types";
import { makeChange, makeSnapshot, makeWatch } from "./fixtures";

/** In-memory backend state for MSW handlers. Reset after every test. */
export interface Db {
  watches: Watch[];
  changes: ChangeDetail[];
  snapshots: Snapshot[];
  checks: string[];
}

export const db: Db = { watches: [], changes: [], snapshots: [], checks: [] };

export function resetDb() {
  db.watches = [];
  db.changes = [];
  db.snapshots = [];
  db.checks = [];
}

/** A small realistic dataset used by most screen tests. */
export function seedDefault() {
  const w1 = makeWatch();
  const w2 = makeWatch({
    id: "44444444-4444-4444-8444-444444444444",
    name: null,
    url: "https://status.example.org/very/long/path/that/should/wrap/on/narrow/screens?x=1",
    consecutive_failures: 3,
    last_error: "connection refused",
  });
  const w3 = makeWatch({
    id: "55555555-5555-4555-8555-555555555555",
    name: "Paused blog",
    url: "https://blog.example.net/",
    enabled: false,
    last_checked_at: null,
    last_changed_at: null,
  });
  db.watches = [w1, w2, w3];
  db.changes = [
    makeChange(),
    makeChange({
      id: "66666666-6666-4666-8666-666666666666",
      created_at: "2026-12-09T08:00:00Z",
      severity: "none",
      signals: [],
      reviewed_at: "2026-12-09T09:00:00Z",
      diff: "@@ -1 +1 @@\n-a\n+b\n",
    }),
    makeChange({
      id: "77777777-7777-4777-8777-777777777777",
      watch_id: w2.id,
      created_at: "2026-12-08T08:00:00Z",
      severity: "low",
    }),
  ];
  db.snapshots = [
    makeSnapshot(),
    makeSnapshot({
      id: "88888888-8888-4888-8888-888888888888",
      fetched_at: "2026-12-11T09:50:00Z",
      status_code: 503,
      content_hash: null,
      error: "HTTP 503 Service Unavailable",
    }),
  ];
  return { w1, w2, w3 };
}
