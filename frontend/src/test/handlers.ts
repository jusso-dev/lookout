import { http, HttpResponse, type JsonBodyType } from "msw";
import type { ChangeDetail, ChangeSummary, Watch, WatchInput } from "../api/types";
import { db } from "./db";

/** Matches any origin so tests do not depend on jsdom's URL. */
export const API = "*/api/v1";

function apiError(
  status: number,
  code: string,
  message: string,
  details?: Record<string, unknown>,
) {
  return HttpResponse.json(
    { error: { code, message, ...(details ? { details } : {}) } },
    { status, headers: { "X-Request-Id": `req-${code}` } },
  );
}

function json(body: JsonBodyType, status = 200) {
  return HttpResponse.json(body, { status, headers: { "X-Request-Id": "req-ok" } });
}

function summary(c: ChangeDetail): ChangeSummary {
  const w = db.watches.find((x) => x.id === c.watch_id);
  return {
    id: c.id,
    watch_id: c.watch_id,
    created_at: c.created_at,
    severity: c.severity,
    reviewed_at: c.reviewed_at,
    watch_name: w?.name ?? null,
    watch_url: w?.url ?? null,
  };
}

function cursorPage<T>(items: T[], url: URL) {
  const limit = Number(url.searchParams.get("limit") ?? 50);
  const start = Number(url.searchParams.get("cursor") ?? 0);
  const slice = items.slice(start, start + limit);
  const next = start + limit < items.length ? String(start + limit) : null;
  return { items: slice, next_cursor: next };
}

function validate(body: Partial<WatchInput>): Record<string, string> | null {
  const fields: Record<string, string> = {};
  if (typeof body.url !== "string" || !/^https?:\/\//.test(body.url)) {
    fields.url = "url must be http or https";
  }
  if (typeof body.interval_secs === "number" && body.interval_secs < 60) {
    fields.interval_secs = "interval_secs must be at least 60";
  }
  return Object.keys(fields).length ? fields : null;
}

export const handlers = [
  http.get(`${API}/watches`, ({ request }) => {
    const url = new URL(request.url);
    const limit = Number(url.searchParams.get("limit") ?? 50);
    const offset = Number(url.searchParams.get("offset") ?? 0);
    return json({ items: db.watches.slice(offset, offset + limit), total: db.watches.length });
  }),

  http.post(`${API}/watches`, async ({ request }) => {
    const body = (await request.json()) as WatchInput;
    const fields = validate(body);
    if (fields) return apiError(400, "validation_failed", "Invalid watch", { fields });
    const now = new Date().toISOString();
    const watch: Watch = {
      ...body,
      id: crypto.randomUUID(),
      last_checked_at: null,
      next_check_at: now,
      last_changed_at: null,
      consecutive_failures: 0,
      last_error: null,
      created_at: now,
      updated_at: now,
    };
    db.watches.push(watch);
    return json(watch, 201);
  }),

  http.get(`${API}/watches/:id`, ({ params }) => {
    const w = db.watches.find((x) => x.id === params.id);
    return w ? json(w) : apiError(404, "not_found", "Watch not found");
  }),

  http.patch(`${API}/watches/:id`, async ({ params, request }) => {
    const idx = db.watches.findIndex((x) => x.id === params.id);
    const current = db.watches[idx];
    if (!current) return apiError(404, "not_found", "Watch not found");
    const patch = (await request.json()) as Partial<WatchInput>;
    const fields = validate({ url: current.url, ...patch });
    if (fields) return apiError(400, "validation_failed", "Invalid watch", { fields });
    const updated = { ...current, ...patch, updated_at: new Date().toISOString() };
    db.watches[idx] = updated;
    return json(updated);
  }),

  http.delete(`${API}/watches/:id`, ({ params }) => {
    const before = db.watches.length;
    db.watches = db.watches.filter((x) => x.id !== params.id);
    if (db.watches.length === before) return apiError(404, "not_found", "Watch not found");
    db.changes = db.changes.filter((c) => c.watch_id !== params.id);
    return new HttpResponse(null, { status: 204 });
  }),

  http.post(`${API}/watches/:id/check`, ({ params }) => {
    db.checks.push(String(params.id));
    return json({ queued: true }, 202);
  }),

  http.get(`${API}/watches/:id/changes`, ({ params, request }) => {
    const items = db.changes
      .filter((c) => c.watch_id === params.id)
      .sort((a, b) => b.created_at.localeCompare(a.created_at))
      .map(summary);
    return json(cursorPage(items, new URL(request.url)));
  }),

  http.get(`${API}/watches/:id/snapshots`, ({ params, request }) => {
    const items = db.snapshots
      .filter((s) => s.watch_id === params.id)
      .sort((a, b) => b.fetched_at.localeCompare(a.fetched_at));
    return json(cursorPage(items, new URL(request.url)));
  }),

  http.get(`${API}/changes`, ({ request }) => {
    const url = new URL(request.url);
    const reviewed = url.searchParams.get("reviewed");
    const items = db.changes
      .filter((c) =>
        reviewed === null ? true : reviewed === "true" ? c.reviewed_at : !c.reviewed_at,
      )
      .sort((a, b) => b.created_at.localeCompare(a.created_at))
      .map(summary);
    return json(cursorPage(items, url));
  }),

  http.get(`${API}/changes/:id`, ({ params }) => {
    const c = db.changes.find((x) => x.id === params.id);
    return c
      ? json({ ...c, ...summary(c), diff: c.diff, signals: c.signals })
      : apiError(404, "not_found", "Change not found");
  }),

  http.post(`${API}/changes/:id/review`, ({ params }) => {
    const c = db.changes.find((x) => x.id === params.id);
    if (!c) return apiError(404, "not_found", "Change not found");
    c.reviewed_at ??= new Date().toISOString();
    return json(summary(c));
  }),

  http.delete(`${API}/changes/:id/review`, ({ params }) => {
    const c = db.changes.find((x) => x.id === params.id);
    if (!c) return apiError(404, "not_found", "Change not found");
    c.reviewed_at = null;
    return json(summary(c));
  }),

  http.post(`${API}/filters/preview`, () => json({ text: "", warnings: [] })),
];

export { apiError };
