import { http, HttpResponse, type JsonBodyType } from "msw";
import type {
  ApiToken,
  ChangeDetail,
  ChangeSummary,
  Member,
  Role,
  Watch,
  WatchInput,
} from "../api/types";
import { CSRF, db, ownerSession } from "./db";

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

const PASSWORD = "correct horse battery";

/** Record the CSRF header on every unsafe request, like the real API checks it. */
const csrfRecorder = http.all(`${API}/*`, ({ request }) => {
  if (!["GET", "HEAD", "OPTIONS"].includes(request.method)) {
    db.csrfSeen.push(request.headers.get("X-CSRF-Token"));
  }
  return undefined;
});

const authHandlers = [
  http.get(`${API}/auth/session`, () => json(db.session)),

  http.post(`${API}/auth/login`, async ({ request }) => {
    const body = (await request.json()) as { email: string; password: string };
    if (body.password !== PASSWORD) {
      return apiError(401, "invalid_credentials", "email or password is incorrect");
    }
    db.session = ownerSession({
      user: { id: "u-owner", email: body.email, display_name: "" },
    });
    return json(db.session);
  }),

  http.post(`${API}/auth/setup`, async ({ request }) => {
    if (!db.session.setup_required) {
      return apiError(409, "setup_complete", "setup has already been completed; sign in");
    }
    const body = (await request.json()) as { email: string; workspace_name?: string };
    db.session = ownerSession({
      user: { id: "u-owner", email: body.email, display_name: "" },
      workspace: { id: "ws", name: body.workspace_name ?? "Default" },
    });
    return json(db.session);
  }),

  http.post(`${API}/auth/logout`, () => {
    db.session = { ...db.session, authenticated: false, user: null, csrf_token: null };
    return new HttpResponse(null, { status: 204 });
  }),

  http.get(`${API}/me`, () => {
    const s = db.session;
    if (!s.authenticated) return apiError(401, "unauthenticated", "sign in");
    return json({
      auth_mode: s.auth_mode,
      user: s.user,
      workspace: s.workspace,
      role: s.role,
      workspaces: s.workspace ? [{ ...s.workspace, role: s.role }] : [],
    });
  }),

  http.post(`${API}/me/password`, async ({ request }) => {
    const body = (await request.json()) as { current_password: string };
    if (body.current_password !== PASSWORD) {
      return apiError(400, "validation_failed", "1 field is invalid", {
        fields: { current_password: "is incorrect" },
      });
    }
    return new HttpResponse(null, { status: 204 });
  }),

  http.get(`${API}/me/sessions`, () => json({ items: db.sessions })),

  http.get(`${API}/tokens`, () => json({ items: db.tokens })),

  http.post(`${API}/tokens`, async ({ request }) => {
    const body = (await request.json()) as { name: string; role: Role; expires_in_days?: number };
    const token: ApiToken = {
      id: crypto.randomUUID(),
      name: body.name,
      prefix: "lk_AbCdEfGh",
      role: body.role,
      created_at: new Date().toISOString(),
      last_used_at: null,
      expires_at: body.expires_in_days ? "2027-03-01T00:00:00Z" : null,
      revoked_at: null,
    };
    db.tokens.unshift(token);
    return json({ ...token, secret: "lk_AbCdEfGhSECRETVALUE" }, 201);
  }),

  http.delete(`${API}/tokens/:id`, ({ params }) => {
    const t = db.tokens.find((x) => x.id === params.id);
    if (!t) return apiError(404, "not_found", "token not found");
    t.revoked_at = new Date().toISOString();
    return new HttpResponse(null, { status: 204 });
  }),

  http.get(`${API}/members`, () => json({ items: db.members })),

  http.post(`${API}/members`, async ({ request }) => {
    const body = (await request.json()) as { email: string; role: Role; display_name?: string };
    if (db.members.some((m) => m.email === body.email)) {
      return apiError(409, "already_member", "that person is already a member");
    }
    const member: Member = {
      user_id: crypto.randomUUID(),
      email: body.email,
      display_name: body.display_name ?? "",
      role: body.role,
      joined_at: new Date().toISOString(),
    };
    db.members.push(member);
    return json(member, 201);
  }),

  http.patch(`${API}/members/:id`, async ({ params, request }) => {
    const m = db.members.find((x) => x.user_id === params.id);
    if (!m) return apiError(404, "not_found", "member not found");
    m.role = ((await request.json()) as { role: Role }).role;
    return json(m);
  }),

  http.delete(`${API}/members/:id`, ({ params }) => {
    const m = db.members.find((x) => x.user_id === params.id);
    if (m?.role === "owner" && db.members.filter((x) => x.role === "owner").length === 1) {
      return apiError(409, "last_owner", "a workspace needs at least one owner");
    }
    db.members = db.members.filter((x) => x.user_id !== params.id);
    return new HttpResponse(null, { status: 204 });
  }),
];

export { CSRF };

export const handlers = [
  csrfRecorder,
  ...authHandlers,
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
