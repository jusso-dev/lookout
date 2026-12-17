import { http, HttpResponse, type JsonBodyType } from "msw";
import {
  channelConfig,
  type ApiToken,
  type BulkImportInput,
  type Channel,
  type ChannelCreateInput,
  type ChannelUpdateInput,
  type ChangeDetail,
  type ChangeSummary,
  type ConflictPolicy,
  type FilterPreviewInput,
  type ImportReport,
  type ImportReportItem,
  type Member,
  type ProblemDetails,
  type PruneReport,
  type RetentionOverrides,
  type RetentionPolicy,
  type RetentionSettings,
  type Role,
  type SchedulePreviewInput,
  type ScheduleSpec,
  type Tag,
  type Watch,
  type WatchInput,
  type WatchRequestInput,
  type WatchRequestView,
  type WatchRetention,
  type WatchStorageUsage,
} from "../api/types";
import { passwordMatches, setPassword } from "./credentials";
import { CSRF, db, ownerSession } from "./db";
import { makeWatch, TAG_PALETTE } from "./fixtures";

/** Matches any origin so tests do not depend on jsdom's URL. */
export const API = "*/api/v1";

const PROBLEM_TITLES: Record<number, string> = {
  400: "Bad request",
  401: "Unauthenticated",
  403: "Forbidden",
  404: "Not found",
  409: "Conflict",
  413: "Payload too large",
  422: "Unprocessable entity",
  429: "Too many requests",
  502: "Bad gateway",
  503: "Service unavailable",
};

function apiError(
  status: number,
  code: string,
  message: string,
  details?: Record<string, unknown>,
) {
  const requestId = `req-${code}`;
  const problem: ProblemDetails = {
    type: `https://lookout.dev/problems/${code}`,
    title: PROBLEM_TITLES[status] ?? `HTTP ${status}`,
    status,
    detail: message,
    request_id: requestId,
    code,
    ...(details ? { details } : {}),
  };
  return HttpResponse.json(problem, {
    status,
    headers: {
      "Content-Type": "application/problem+json",
      "X-Request-Id": requestId,
    },
  });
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
    reviewed_at: c.reviewed_at ?? null,
    watch_name: w?.name ?? c.watch_name,
    watch_url: w?.url ?? c.watch_url,
    signal_count: c.signals.length,
    added_lines: c.added_lines,
    removed_lines: c.removed_lines,
    ai_status: c.ai_status ?? null,
    ai_verdict: c.ai_verdict ?? null,
    visual_change_pct: c.visual_change_pct ?? null,
  };
}

function cursorPage<T>(items: T[], url: URL) {
  const limit = Number(url.searchParams.get("limit") ?? 50);
  const start = Number(url.searchParams.get("cursor") ?? 0);
  const slice = items.slice(start, start + limit);
  const next = start + limit < items.length ? String(start + limit) : null;
  return { items: slice, next_cursor: next };
}

function enrichWatch(w: Watch): Watch {
  const tagIds = db.watchTags[w.id];
  const tags = tagIds
    ? tagIds
        .map((id) => db.tags.find((t) => t.id === id))
        .filter((t): t is Tag => Boolean(t))
        .map(({ id, name, colour }) => ({ id, name, colour }))
    : w.tags;
  const unreviewed_count = db.changes.filter((c) => c.watch_id === w.id && !c.reviewed_at).length;
  return { ...w, tags, unreviewed_count };
}

function mergeRequestView(
  current: WatchRequestView | undefined,
  input: WatchRequestInput | null | undefined,
): WatchRequestView {
  if (input === null) {
    return {
      method: "GET",
      user_agent: null,
      timeout_secs: null,
      header_names: [],
      body_set: false,
    };
  }
  if (!input) {
    return (
      current ?? {
        method: "GET",
        user_agent: null,
        timeout_secs: null,
        header_names: [],
        body_set: false,
      }
    );
  }
  const existingHeaders = current?.header_names ?? [];
  const headerNames =
    input.headers === undefined
      ? existingHeaders
      : input.headers === null
        ? []
        : Object.keys(input.headers).map((k) => k.toLowerCase());
  const bodySet = input.body === undefined ? (current?.body_set ?? false) : input.body !== null;
  return {
    method: input.method ?? "GET",
    user_agent: input.user_agent ?? null,
    timeout_secs: input.timeout_secs ?? null,
    header_names: headerNames,
    body_set: bodySet,
  };
}

function validate(body: Partial<WatchInput>): Record<string, string> | null {
  const fields: Record<string, string> = {};
  if (typeof body.url !== "string" || !/^https?:\/\//.test(body.url)) {
    fields.url = "url must be http or https";
  }
  if (typeof body.interval_secs === "number" && body.interval_secs < 60) {
    fields.interval_secs = "interval_secs must be at least 60";
  }
  const bad = body.ignore_selectors?.find((sel) => sel.includes(":has("));
  if (bad) fields.ignore_selectors = `"${bad}" is not supported (:has() is too slow)`;
  if (body.json_path && body.extract_mode && body.extract_mode !== "json") {
    fields.json_path = "is only used when extract_mode is json";
  }
  if (body.script_allowlist) {
    for (const h of body.script_allowlist) {
      if (!/^[a-z0-9-]+(\.[a-z0-9-]+)+$/i.test(h.trim().replace(/\.$/, ""))) {
        fields.script_allowlist = `"${h}" is not a host name like cdn.example.com`;
        break;
      }
    }
  }
  if (body.mask_selectors) {
    for (const sel of body.mask_selectors) {
      if (sel.startsWith("xpath:") || sel.startsWith("/") || sel.includes(":has(")) {
        fields.mask_selectors = `"${sel}" is not a valid CSS selector`;
        break;
      }
    }
  }
  if (body.schedule?.kind === "cron") {
    const parts = (body.schedule.cron ?? "").trim().split(/\s+/).filter(Boolean);
    if (parts.length !== 5) {
      fields.schedule = "cron must have five fields: minute hour day-of-month month day-of-week";
    }
  }
  return Object.keys(fields).length ? fields : null;
}

function effectiveRetention(): RetentionPolicy {
  return {
    days: db.retentionOverrides.days ?? db.retentionDefaults.days,
    snapshots: db.retentionOverrides.snapshots ?? db.retentionDefaults.snapshots,
    errors_days: db.retentionOverrides.errors_days ?? db.retentionDefaults.errors_days,
    deliveries_days: db.retentionOverrides.deliveries_days ?? db.retentionDefaults.deliveries_days,
    audit_days: db.retentionOverrides.audit_days ?? db.retentionDefaults.audit_days,
  };
}

function retentionResponse(): RetentionSettings {
  return {
    effective: effectiveRetention(),
    overrides: { ...db.retentionOverrides },
    defaults: { ...db.retentionDefaults },
    last_prune: db.lastPrune,
  };
}

function watchStorageFor(w: Watch): WatchStorageUsage {
  const snaps = db.snapshots.filter((s) => s.watch_id === w.id);
  const chgs = db.changes.filter((c) => c.watch_id === w.id);
  const delivs = db.deliveries.filter((d) => chgs.some((c) => c.id === d.change_id));
  const snapshotBytes = snaps.length * 4096;
  const changeBytes = chgs.reduce((acc, c) => acc + c.diff.length * 8, 0);
  return {
    watch_id: w.id,
    name: w.name || w.url,
    url: w.url,
    snapshots: snaps.length,
    snapshot_bytes: snapshotBytes,
    changes: chgs.length,
    change_bytes: changeBytes,
    deliveries: delivs.length,
    total_bytes: snapshotBytes + changeBytes,
  };
}

function resolvePaletteHex(colour: string | undefined): string | null {
  if (!colour) return TAG_PALETTE[0]!.hex;
  const trimmed = colour.trim().toLowerCase();
  const match = TAG_PALETTE.find(
    (c) => c.name.toLowerCase() === trimmed || c.hex.toLowerCase() === trimmed,
  );
  return match ? match.hex : null;
}

function refreshTagCounts() {
  for (const tag of db.tags) {
    let count = 0;
    for (const w of db.watches) {
      const ids = db.watchTags[w.id] ?? w.tags.map((t) => t.id);
      if (ids.includes(tag.id)) count++;
    }
    tag.watch_count = count;
  }
}

function makeImportJob(
  source: string,
  dryRun: boolean,
  conflictPolicy: ConflictPolicy,
  items: ImportReportItem[],
  warnings: string[] = [],
): ImportReport {
  const summary = {
    total: items.length,
    mapped: items.filter((i) => i.status === "mapped").length,
    mapped_with_changes: items.filter((i) => i.status === "mapped_with_changes").length,
    skipped: items.filter((i) => i.status === "skipped").length,
    created: items.filter((i) => i.action === "create").length,
    overwritten: items.filter((i) => i.action === "overwrite").length,
  };
  const job: ImportReport = {
    id: crypto.randomUUID(),
    source,
    dry_run: dryRun,
    conflict_policy: conflictPolicy,
    created_at: new Date().toISOString(),
    summary,
    report: { warnings, items },
  };
  db.importJobs.unshift(job);
  return job;
}

const PUBLIC_AUTH = [
  "/auth/session",
  "/auth/login",
  "/auth/setup",
  "/auth/password-reset/request",
  "/auth/password-reset/confirm",
  "/auth/oidc/start",
  "/auth/oidc/callback",
];

/**
 * Like the real API: protected routes answer 401 when signed out, and the
 * CSRF header of every unsafe request is recorded for assertions.
 */
const authGuard = http.all(`${API}/*`, ({ request }) => {
  const path = new URL(request.url).pathname.replace(/^.*\/api\/v1/, "");
  if (PUBLIC_AUTH.includes(path)) return undefined;
  if (!db.session.authenticated) return apiError(401, "unauthenticated", "sign in");
  if (!["GET", "HEAD", "OPTIONS"].includes(request.method)) {
    db.csrfSeen.push(request.headers.get("X-CSRF-Token"));
  }
  return undefined;
});

const authHandlers = [
  http.get(`${API}/auth/session`, () => json(db.session)),

  http.post(`${API}/auth/login`, async ({ request }) => {
    const body = (await request.json()) as { email: string; password: string };
    if (!passwordMatches(body.password)) {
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
    const body = (await request.json()) as {
      email: string;
      password: string;
      workspace_name?: string;
    };
    setPassword(body.password);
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

  http.post(`${API}/auth/password-reset/request`, async ({ request }) => {
    if (!db.session.password_reset_enabled) {
      return apiError(
        503,
        "smtp_not_configured",
        "email password reset is unavailable because SMTP is not configured",
      );
    }
    const body = (await request.json()) as { email: string };
    if (!body.email.includes("@")) {
      return apiError(400, "validation_failed", "1 field is invalid", {
        fields: { email: "must be an email address" },
      });
    }
    return json(
      {
        message: "If an account with that email exists, a password reset link has been sent.",
      },
      202,
    );
  }),

  http.post(`${API}/auth/password-reset/confirm`, async ({ request }) => {
    const body = (await request.json()) as { token: string; new_password: string };
    if (!db.resetToken || body.token !== db.resetToken) {
      return apiError(
        400,
        "invalid_reset_token",
        "this password reset link is invalid or has expired",
      );
    }
    setPassword(body.new_password);
    db.resetToken = null;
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
      workspaces: db.workspaces,
    });
  }),

  http.post(`${API}/workspaces`, async ({ request }) => {
    const { name } = (await request.json()) as { name: string };
    const ws = { id: crypto.randomUUID(), name, role: "owner" as Role };
    db.workspaces.push(ws);
    return json(ws, 201);
  }),

  http.post(`${API}/me/workspace`, async ({ request }) => {
    const { workspace_id } = (await request.json()) as { workspace_id: string };
    const ws = db.workspaces.find((w) => w.id === workspace_id);
    if (!ws) return apiError(404, "not_found", "workspace not found");
    db.session = { ...db.session, workspace: { id: ws.id, name: ws.name }, role: ws.role };
    return json(db.session);
  }),

  http.post(`${API}/me/password`, async ({ request }) => {
    const body = (await request.json()) as { current_password: string; new_password: string };
    if (!passwordMatches(body.current_password)) {
      return apiError(400, "validation_failed", "1 field is invalid", {
        fields: { current_password: "is incorrect" },
      });
    }
    setPassword(body.new_password);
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

  http.get(`${API}/audit`, ({ request }) => {
    if (db.session.role !== "owner") {
      return apiError(403, "forbidden", "your role does not allow this");
    }
    const url = new URL(request.url);
    const action = url.searchParams.get("action");
    const targetType = url.searchParams.get("target_type");
    const since = url.searchParams.get("since");
    const until = url.searchParams.get("until");
    let items = [...db.auditEntries];
    if (action) items = items.filter((e) => e.action === action);
    if (targetType) items = items.filter((e) => e.target_type === targetType);
    if (since) items = items.filter((e) => e.created_at >= since);
    if (until) items = items.filter((e) => e.created_at <= until);
    return json(cursorPage(items, url));
  }),
];

export { CSRF };

export const handlers = [
  authGuard,
  ...authHandlers,
  http.get(`${API}/watches`, ({ request }) => {
    const url = new URL(request.url);
    const limit = Number(url.searchParams.get("limit") ?? 50);
    const offset = Number(url.searchParams.get("offset") ?? 0);
    const tagId = url.searchParams.get("tag");
    const all = db.watches.map(enrichWatch);
    const filtered = tagId ? all.filter((w) => w.tags.some((t) => t.id === tagId)) : all;
    return json({ items: filtered.slice(offset, offset + limit), total: filtered.length });
  }),

  http.post(`${API}/watches`, async ({ request }) => {
    const body = (await request.json()) as WatchInput;
    const fields = validate(body);
    if (fields) return apiError(400, "validation_failed", "Invalid watch", { fields });
    const now = new Date().toISOString();
    const id = crypto.randomUUID();
    const watch: Watch = {
      id,
      name: body.name ?? "",
      url: body.url,
      interval_secs: body.interval_secs,
      enabled: body.enabled ?? true,
      include_selectors: body.include_selectors ?? [],
      exclude_selectors: body.exclude_selectors ?? [],
      ignore_selectors: body.ignore_selectors ?? [],
      baseline_snapshot_id: null,
      severity_overrides: body.severity_overrides ?? {},
      script_allowlist: body.script_allowlist ?? [],
      ignore_robots: body.ignore_robots ?? false,
      alert_min_severity: body.alert_min_severity ?? null,
      ai_enabled: body.ai_enabled ?? false,
      extract_mode: body.extract_mode ?? "html",
      json_path: body.json_path ?? null,
      ignore_text: body.ignore_text ?? [],
      ignore_regex: body.ignore_regex ?? [],
      ignore_whitespace: body.ignore_whitespace ?? false,
      ignore_case: body.ignore_case ?? false,
      trigger_rules: body.trigger_rules ?? {},
      request: mergeRequestView(undefined, body.request),
      schedule: body.schedule ?? {},
      retention_days: body.retention_days ?? null,
      retention_snapshots: body.retention_snapshots ?? null,
      render_mode: body.render_mode ?? "http",
      viewport_width: body.viewport_width ?? 1280,
      viewport_height: body.viewport_height ?? 800,
      wait_until: body.wait_until ?? "networkidle",
      visual_threshold_pct: body.visual_threshold_pct ?? 1,
      mask_selectors: body.mask_selectors ?? [],
      last_render_fallback_reason: null,
      include_empty_checks: 0,
      selector_warning: false,
      unreviewed_count: 0,
      tags: [],
      last_checked_at: null,
      next_check_at: now,
      last_changed_at: null,
      consecutive_failures: 0,
      last_error: null,
      created_at: now,
      updated_at: now,
    };
    db.watches.push(watch);
    return json(enrichWatch(watch), 201);
  }),

  http.get(`${API}/watches/:id`, ({ params }) => {
    const w = db.watches.find((x) => x.id === params.id);
    return w ? json(enrichWatch(w)) : apiError(404, "not_found", "Watch not found");
  }),

  http.patch(`${API}/watches/:id`, async ({ params, request }) => {
    const idx = db.watches.findIndex((x) => x.id === params.id);
    const current = db.watches[idx];
    if (!current) return apiError(404, "not_found", "Watch not found");
    const patch = (await request.json()) as Partial<WatchInput>;
    const fields = validate({ url: current.url, ...patch });
    if (fields) return apiError(400, "validation_failed", "Invalid watch", { fields });
    const updated: Watch = {
      ...current,
      name: patch.name !== undefined ? (patch.name ?? "") : current.name,
      url: patch.url ?? current.url,
      interval_secs: patch.interval_secs ?? current.interval_secs,
      enabled: patch.enabled ?? current.enabled,
      include_selectors: patch.include_selectors ?? current.include_selectors,
      exclude_selectors: patch.exclude_selectors ?? current.exclude_selectors,
      ignore_selectors: patch.ignore_selectors ?? current.ignore_selectors,
      severity_overrides: patch.severity_overrides ?? current.severity_overrides,
      script_allowlist: patch.script_allowlist ?? current.script_allowlist,
      ignore_robots: patch.ignore_robots ?? current.ignore_robots,
      alert_min_severity:
        patch.alert_min_severity !== undefined
          ? patch.alert_min_severity
          : current.alert_min_severity,
      ai_enabled: patch.ai_enabled ?? current.ai_enabled,
      extract_mode: patch.extract_mode ?? current.extract_mode,
      json_path: patch.json_path !== undefined ? patch.json_path : current.json_path,
      ignore_text: patch.ignore_text ?? current.ignore_text,
      ignore_regex: patch.ignore_regex ?? current.ignore_regex,
      ignore_whitespace: patch.ignore_whitespace ?? current.ignore_whitespace,
      ignore_case: patch.ignore_case ?? current.ignore_case,
      trigger_rules: patch.trigger_rules ?? current.trigger_rules,
      retention_days:
        patch.retention_days !== undefined ? patch.retention_days : current.retention_days,
      retention_snapshots:
        patch.retention_snapshots !== undefined
          ? patch.retention_snapshots
          : current.retention_snapshots,
      render_mode: patch.render_mode ?? current.render_mode,
      viewport_width: patch.viewport_width ?? current.viewport_width,
      viewport_height: patch.viewport_height ?? current.viewport_height,
      wait_until: patch.wait_until ?? current.wait_until,
      visual_threshold_pct: patch.visual_threshold_pct ?? current.visual_threshold_pct,
      mask_selectors: patch.mask_selectors ?? current.mask_selectors,
      ...(patch.request !== undefined
        ? { request: mergeRequestView(current.request, patch.request) }
        : {}),
      ...(patch.schedule !== undefined ? { schedule: patch.schedule ?? {} } : {}),
      updated_at: new Date().toISOString(),
    };
    db.watches[idx] = updated;
    return json(enrichWatch(updated));
  }),

  http.delete(`${API}/watches/:id`, ({ params }) => {
    const before = db.watches.length;
    db.watches = db.watches.filter((x) => x.id !== params.id);
    if (db.watches.length === before) return apiError(404, "not_found", "Watch not found");
    db.changes = db.changes.filter((c) => c.watch_id !== params.id);
    db.snapshots = db.snapshots.filter((s) => s.watch_id !== params.id);
    Reflect.deleteProperty(db.watchTags, String(params.id));
    refreshTagCounts();
    return new HttpResponse(null, { status: 204 });
  }),

  http.put(`${API}/watches/:id/baseline`, async ({ params, request }) => {
    const idx = db.watches.findIndex((x) => x.id === params.id);
    const current = db.watches[idx];
    if (!current) return apiError(404, "not_found", "Watch not found");
    const { snapshot_id } = (await request.json()) as { snapshot_id?: string };
    const snap = db.snapshots.find(
      (s) => s.id === snapshot_id && s.watch_id === current.id && !s.error,
    );
    if (!snap) {
      return apiError(400, "validation_failed", "1 field is invalid", {
        fields: { snapshot_id: "must be a successful snapshot of this watch" },
      });
    }
    const updated = {
      ...current,
      baseline_snapshot_id: snap.id,
      updated_at: new Date().toISOString(),
    };
    db.watches[idx] = updated;
    return json(enrichWatch(updated));
  }),

  http.delete(`${API}/watches/:id/baseline`, ({ params }) => {
    const idx = db.watches.findIndex((x) => x.id === params.id);
    const current = db.watches[idx];
    if (!current) return apiError(404, "not_found", "Watch not found");
    const updated = {
      ...current,
      baseline_snapshot_id: null,
      updated_at: new Date().toISOString(),
    };
    db.watches[idx] = updated;
    return json(enrichWatch(updated));
  }),

  http.put(`${API}/watches/:id/tags`, async ({ params, request }) => {
    const idx = db.watches.findIndex((x) => x.id === params.id);
    const current = db.watches[idx];
    if (!current) return apiError(404, "not_found", "Watch not found");
    const { tag_ids } = (await request.json()) as { tag_ids: string[] };
    const unknown = tag_ids.filter((tid) => !db.tags.some((t) => t.id === tid));
    if (unknown.length > 0) {
      return apiError(400, "validation_failed", "1 field is invalid", {
        fields: { tag_ids: `unknown tag ids: ${unknown.join(", ")}` },
      });
    }
    db.watchTags[current.id] = [...tag_ids];
    refreshTagCounts();
    const updated = enrichWatch(current);
    db.watches[idx] = updated;
    return json(updated);
  }),

  http.get(`${API}/watches/:id/retention`, ({ params }) => {
    const w = db.watches.find((x) => x.id === params.id);
    if (!w) return apiError(404, "not_found", "Watch not found");
    const eff = effectiveRetention();
    const days =
      w.retention_days !== null && w.retention_days !== undefined
        ? { value: w.retention_days, source: "watch" as const }
        : db.retentionOverrides.days !== null && db.retentionOverrides.days !== undefined
          ? { value: db.retentionOverrides.days, source: "settings" as const }
          : { value: db.retentionDefaults.days, source: "default" as const };
    const snapshots =
      w.retention_snapshots !== null && w.retention_snapshots !== undefined
        ? { value: w.retention_snapshots, source: "watch" as const }
        : db.retentionOverrides.snapshots !== null && db.retentionOverrides.snapshots !== undefined
          ? { value: db.retentionOverrides.snapshots, source: "settings" as const }
          : { value: db.retentionDefaults.snapshots, source: "default" as const };
    const errors_days =
      db.retentionOverrides.errors_days !== null && db.retentionOverrides.errors_days !== undefined
        ? { value: db.retentionOverrides.errors_days, source: "settings" as const }
        : { value: eff.errors_days, source: "default" as const };
    const daysText = days.value === 0 ? "forever" : `for ${days.value} days`;
    const snapsText =
      snapshots.value === 0
        ? "with no snapshot count limit"
        : `and at most ${snapshots.value} snapshots`;
    const errText = errors_days.value === 0 ? "forever" : `for ${errors_days.value} days`;
    const body: WatchRetention = {
      days,
      snapshots,
      errors_days,
      summary: `Keeps successful snapshots ${daysText} ${snapsText}; failed checks ${errText}. The latest snapshot and snapshots behind unreviewed changes are always kept.`,
    };
    return json(body);
  }),

  http.get(`${API}/watches/:id/storage`, ({ params }) => {
    const w = db.watches.find((x) => x.id === params.id);
    if (!w) return apiError(404, "not_found", "Watch not found");
    return json(watchStorageFor(w));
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

  http.get(`${API}/changes/export`, ({ request }) => {
    const url = new URL(request.url);
    const format = url.searchParams.get("format") || "csv";
    if (format !== "csv" && format !== "json") {
      return apiError(400, "invalid_query", "unsupported format; expected csv or json");
    }
    const watchId = url.searchParams.get("watch_id");
    const reviewedParam = url.searchParams.get("reviewed");
    const since = url.searchParams.get("since");
    const until = url.searchParams.get("until");
    const includeDiff = url.searchParams.get("include_diff") !== "false";

    let items = [...db.changes];
    if (watchId) items = items.filter((c) => c.watch_id === watchId);
    if (reviewedParam === "true") items = items.filter((c) => c.reviewed_at !== null);
    if (reviewedParam === "false") items = items.filter((c) => c.reviewed_at === null);
    if (since) items = items.filter((c) => c.created_at >= since);
    if (until) items = items.filter((c) => c.created_at <= until);

    if (format === "json") {
      const payload = {
        exported_at: "2026-12-17T00:00:00Z",
        changes: items.map((c) => ({
          id: c.id,
          watch_id: c.watch_id,
          watch_name: c.watch_name,
          watch_url: c.watch_url,
          detected_at: c.created_at,
          severity: c.severity,
          added_lines: c.added_lines,
          removed_lines: c.removed_lines,
          signal_count: c.signals.length,
          signals: c.signals,
          reviewed_at: c.reviewed_at,
          ai_verdict: c.ai_verdict,
          ai_summary: c.ai_summary,
          ...(includeDiff ? { diff: c.diff } : {}),
        })),
      };
      return new HttpResponse(JSON.stringify(payload), {
        status: 200,
        headers: {
          "Content-Type": "application/json; charset=utf-8",
          "Content-Disposition": 'attachment; filename="lookout-changes-20261217T000000Z.json"',
          "X-Request-Id": "req-changes-export",
        },
      });
    }

    const header = includeDiff
      ? "id,watch_id,watch_name,watch_url,detected_at,severity,added_lines,removed_lines,signal_count,signals,reviewed_at,ai_verdict,ai_summary,diff"
      : "id,watch_id,watch_name,watch_url,detected_at,severity,added_lines,removed_lines,signal_count,signals,reviewed_at,ai_verdict,ai_summary";
    const safeCell = (v: string) => (/^[=+\-@\t\r]/.test(v) ? `'${v}` : v);
    const quote = (v: string) => `"${safeCell(v).replaceAll('"', '""')}"`;
    const rows = items.map((c) => {
      const cols = [
        c.id,
        c.watch_id,
        quote(c.watch_name),
        quote(c.watch_url),
        c.created_at,
        c.severity,
        String(c.added_lines),
        String(c.removed_lines),
        String(c.signals.length),
        quote(c.signals.map((s) => s.rule_id).join(";")),
        c.reviewed_at ?? "",
        quote(c.ai_verdict ?? ""),
        quote(c.ai_summary ?? ""),
      ];
      if (includeDiff) cols.push(quote(c.diff));
      return cols.join(",");
    });
    return new HttpResponse([header, ...rows].join("\n") + "\n", {
      status: 200,
      headers: {
        "Content-Type": "text/csv; charset=utf-8",
        "Content-Disposition": 'attachment; filename="lookout-changes-20261217T000000Z.csv"',
        "X-Request-Id": "req-changes-export",
      },
    });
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

  http.get(`${API}/changes/:id/deliveries`, ({ params }) => {
    if (!db.changes.some((c) => c.id === params.id)) {
      return apiError(404, "not_found", "change not found");
    }
    return json({ items: db.deliveries.filter((d) => d.change_id === params.id) });
  }),

  http.post(`${API}/changes/:id/analyse`, ({ params }) => {
    const c = db.changes.find((x) => x.id === params.id);
    if (!c) return apiError(404, "not_found", "change not found");
    c.ai_status = "pending";
    return json({ queued: true }, 202);
  }),

  http.post(`${API}/watches/:id/selector-suggestions`, async ({ params, request }) => {
    const w = db.watches.find((x) => x.id === params.id);
    if (!w) return apiError(404, "not_found", "watch not found");
    if (!w.ai_enabled) {
      return apiError(409, "ai_disabled_for_watch", "turn on ai_enabled for this watch first");
    }
    const raw = await request.text();
    const body = raw ? (JSON.parse(raw) as { change_id?: string }) : {};
    const change = body.change_id
      ? db.changes.find((c) => c.id === body.change_id && c.watch_id === w.id)
      : db.changes.find((c) => c.watch_id === w.id);
    if (!change) {
      return body.change_id
        ? apiError(404, "not_found", "change not found")
        : apiError(409, "no_changes", "this watch has no recorded changes yet");
    }
    const existing = new Set(w.ignore_selectors);
    const candidates = [
      {
        selector: ".live-clock",
        reason: "Updates on every check with the current timestamp",
        match_count: 1,
        preview: "Updated 10:05 UTC",
      },
      {
        selector: "[data-testid='promo-banner']",
        reason: "Rotating promotional banner",
        match_count: 1,
        preview: "Summer Sale 20% off",
      },
    ];
    const suggestions = candidates.filter((c) => !existing.has(c.selector));
    return json({
      change_id: change.id,
      suggestions,
      dropped: 1,
      model: db.aiStatus.model ?? "mock",
      prompt_version: db.aiStatus.prompt_version,
    });
  }),

  http.get(`${API}/snapshots/:id/body`, ({ params }) => {
    const body = db.bodies[String(params.id)];
    if (body === undefined) return apiError(404, "not_found", "snapshot not found");
    return new HttpResponse(body, {
      headers: { "Content-Type": "text/plain; charset=utf-8", "X-Content-Type-Options": "nosniff" },
    });
  }),

  http.get(`${API}/snapshots/:id/screenshot`, () => {
    // 1x1 transparent PNG
    const png = new Uint8Array([
      137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0,
      0, 0, 31, 21, 196, 137, 0, 0, 0, 10, 73, 68, 65, 84, 120, 156, 99, 0, 1, 0, 0, 5, 0, 1, 13,
      10, 45, 180, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ]);
    return new HttpResponse(png, {
      headers: { "Content-Type": "image/png", "X-Content-Type-Options": "nosniff" },
    });
  }),

  http.get(`${API}/changes/:id/visual-diff`, () => {
    const png = new Uint8Array([
      137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0,
      0, 0, 31, 21, 196, 137, 0, 0, 0, 10, 73, 68, 65, 84, 120, 156, 99, 0, 1, 0, 0, 5, 0, 1, 13,
      10, 45, 180, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ]);
    return new HttpResponse(png, {
      headers: { "Content-Type": "image/png", "X-Content-Type-Options": "nosniff" },
    });
  }),

  http.get(`${API}/ai/status`, () => json(db.aiStatus)),

  http.get(`${API}/rules`, () =>
    json({
      items: [
        { id: "title_changed", description: "The page title changed.", default_severity: "low" },
        {
          id: "new_script_src",
          description:
            "A script now loads from a third-party host the page did not load scripts from before.",
          default_severity: "high",
        },
        {
          id: "new_inline_script",
          description: "A new inline script appeared on the page.",
          default_severity: "medium",
        },
        {
          id: "new_iframe",
          description: "A frame now embeds a third-party host the page did not embed before.",
          default_severity: "medium",
        },
        {
          id: "form_action_external",
          description: "A form now submits to a third-party host it did not submit to before.",
          default_severity: "high",
        },
        {
          id: "content_shrank",
          description: "The page text shrank sharply.",
          default_severity: "medium",
        },
        {
          id: "defacement_phrase",
          description: "Text often left by defacers.",
          default_severity: "high",
        },
        {
          id: "visual_change",
          description: "Rendered screenshots changed visually above the watch threshold.",
          default_severity: "medium",
        },
      ],
      weights: [
        { severity: "low", points: 1 },
        { severity: "medium", points: 3 },
        { severity: "high", points: 6 },
        { severity: "critical", points: 10 },
      ],
    }),
  ),

  http.get(`${API}/tags`, () => {
    refreshTagCounts();
    return json({ items: db.tags, palette: TAG_PALETTE });
  }),

  http.post(`${API}/tags`, async ({ request }) => {
    const body = (await request.json()) as { name?: string; colour?: string };
    const name = body.name?.trim() ?? "";
    if (!name || name.length > 50) {
      return apiError(400, "validation_failed", "1 field is invalid", {
        fields: { name: "must be 1 to 50 characters" },
      });
    }
    const hex = resolvePaletteHex(body.colour);
    if (!hex) {
      return apiError(400, "validation_failed", "1 field is invalid", {
        fields: { colour: "must be one of the palette colours" },
      });
    }
    if (db.tags.some((t) => t.name.toLowerCase() === name.toLowerCase())) {
      return apiError(409, "tag_exists", `a tag named "${name}" already exists`);
    }
    const tag: Tag = {
      id: crypto.randomUUID(),
      name,
      colour: hex,
      created_at: new Date().toISOString(),
      watch_count: 0,
    };
    db.tags.push(tag);
    return json(tag, 201);
  }),

  http.patch(`${API}/tags/:id`, async ({ params, request }) => {
    const tag = db.tags.find((t) => t.id === params.id);
    if (!tag) return apiError(404, "not_found", "tag not found");
    const body = (await request.json()) as { name?: string; colour?: string };
    if (body.name !== undefined) {
      const name = body.name.trim();
      if (!name || name.length > 50) {
        return apiError(400, "validation_failed", "1 field is invalid", {
          fields: { name: "must be 1 to 50 characters" },
        });
      }
      if (db.tags.some((t) => t.id !== tag.id && t.name.toLowerCase() === name.toLowerCase())) {
        return apiError(409, "tag_exists", `a tag named "${name}" already exists`);
      }
      tag.name = name;
    }
    if (body.colour !== undefined) {
      const hex = resolvePaletteHex(body.colour);
      if (!hex) {
        return apiError(400, "validation_failed", "1 field is invalid", {
          fields: { colour: "must be one of the palette colours" },
        });
      }
      tag.colour = hex;
    }
    refreshTagCounts();
    return json(tag);
  }),

  http.delete(`${API}/tags/:id`, ({ params }) => {
    const before = db.tags.length;
    db.tags = db.tags.filter((t) => t.id !== params.id);
    if (db.tags.length === before) return apiError(404, "not_found", "tag not found");
    for (const k of Object.keys(db.watchTags)) {
      db.watchTags[k] = (db.watchTags[k] ?? []).filter((id) => id !== params.id);
    }
    return new HttpResponse(null, { status: 204 });
  }),

  http.post(`${API}/schedules/preview`, async ({ request }) => {
    const body = (await request.json()) as SchedulePreviewInput;
    const interval = body.interval_secs ?? 3600;
    if (interval < 60 || interval > 604800) {
      return apiError(400, "validation_failed", "1 field is invalid", {
        fields: { interval_secs: "must be at least 60 seconds" },
      });
    }
    const spec: ScheduleSpec = { ...(body.schedule ?? {}) };
    const tz = spec.timezone?.trim() || "UTC";
    try {
      new Intl.DateTimeFormat("en-US", { timeZone: tz });
    } catch {
      return apiError(400, "validation_failed", "1 field is invalid", {
        fields: { schedule: `timezone "${tz}" is not a known IANA time zone` },
      });
    }
    if (spec.kind === "cron") {
      const expr = (spec.cron ?? "").trim();
      const parts = expr.split(/\s+/).filter(Boolean);
      if (parts.length !== 5) {
        return apiError(400, "validation_failed", "1 field is invalid", {
          fields: {
            schedule: "cron must have five fields: minute hour day-of-month month day-of-week",
          },
        });
      }
      if (expr.includes("invalid") || parts[0] === "61") {
        return apiError(400, "validation_failed", "1 field is invalid", {
          fields: { schedule: `cron "${expr}" is not valid` },
        });
      }
    }
    if (spec.active_hours) {
      const { start, end, days } = spec.active_hours;
      if (!/^\d{1,2}:\d{2}$/.test(start) || !/^\d{1,2}:\d{2}$/.test(end)) {
        return apiError(400, "validation_failed", "1 field is invalid", {
          fields: { schedule: "active_hours must be a time like 09:00" },
        });
      }
      if (start === end) {
        return apiError(400, "validation_failed", "1 field is invalid", {
          fields: { schedule: "active_hours start and end must differ" },
        });
      }
      if (days.length === 0) {
        return apiError(400, "validation_failed", "1 field is invalid", {
          fields: { schedule: "active_hours.days must list at least one day" },
        });
      }
    }
    const base = Date.UTC(2026, 11, 13, 9, 0, 0);
    const stepMs = spec.kind === "cron" ? 86400 * 1000 : interval * 1000;
    const next_runs = Array.from({ length: 5 }, (_, i) =>
      new Date(base + i * stepMs).toISOString(),
    );
    const description = spec.kind === "cron" ? `Cron schedule (${spec.cron}) in ${tz}.` : null;
    return json({
      schedule: { ...spec, timezone: tz },
      description,
      next_runs,
    });
  }),

  http.get(`${API}/settings/retention`, () => json(retentionResponse())),

  http.put(`${API}/settings/retention`, async ({ request }) => {
    const body = (await request.json()) as RetentionOverrides;
    const fields: Record<string, string> = {};
    for (const [k, max] of [
      ["days", 36500],
      ["snapshots", 1000000],
      ["errors_days", 36500],
      ["deliveries_days", 36500],
      ["audit_days", 36500],
    ] as const) {
      const val = body[k];
      if (val !== undefined && val !== null && (!Number.isInteger(val) || val < 0 || val > max)) {
        fields[k] = `must be a whole number from 0 to ${max}`;
      }
    }
    if (Object.keys(fields).length > 0) {
      return apiError(400, "validation_failed", "Invalid retention settings", { fields });
    }
    db.retentionOverrides = {
      days: body.days ?? null,
      snapshots: body.snapshots ?? null,
      errors_days: body.errors_days ?? null,
      deliveries_days: body.deliveries_days ?? null,
      audit_days: body.audit_days ?? null,
    };
    return json(retentionResponse());
  }),

  http.post(`${API}/admin/prune`, ({ request }) => {
    const url = new URL(request.url);
    const dryRun = url.searchParams.get("dry_run") === "true";
    const report: PruneReport = {
      dry_run: dryRun,
      changes: 4,
      snapshots: 12,
      error_snapshots: 2,
      deliveries: 3,
      audit_entries: 1,
      bytes: 524_288,
      started_at: new Date().toISOString(),
      duration_ms: 8,
    };
    if (!dryRun) {
      db.lastPrune = report;
    }
    return json(report);
  }),

  http.get(`${API}/storage`, () => {
    const watches = db.watches.map(watchStorageFor).sort((a, b) => b.total_bytes - a.total_bytes);
    const total = watches.reduce(
      (acc, w) => ({
        snapshots: acc.snapshots + w.snapshots,
        snapshot_bytes: acc.snapshot_bytes + w.snapshot_bytes,
        changes: acc.changes + w.changes,
        change_bytes: acc.change_bytes + w.change_bytes,
        deliveries: acc.deliveries + w.deliveries,
        total_bytes: acc.total_bytes + w.total_bytes,
      }),
      {
        snapshots: 0,
        snapshot_bytes: 0,
        changes: 0,
        change_bytes: 0,
        deliveries: 0,
        total_bytes: 0,
      },
    );
    return json({
      total,
      database_bytes: db.databaseBytes,
      top_watches: watches.slice(0, 10),
    });
  }),

  http.get(`${API}/export`, ({ request }) => {
    const url = new URL(request.url);
    const includeParam = url.searchParams.get("include") ?? "watches,channels,tags,settings";
    const sections = new Set(includeParam.split(",").filter(Boolean));
    const doc: Record<string, unknown> = {
      format: "lookout-export",
      schema_version: 1,
      exported_at: new Date().toISOString(),
      lookout_version: "0.2.0",
    };
    if (sections.has("watches")) {
      doc.watches = db.watches.map((w) => ({
        name: w.name,
        url: w.url,
        interval_secs: w.interval_secs,
        enabled: w.enabled,
      }));
    }
    if (sections.has("channels")) {
      doc.channels = db.channels.map((c) => ({
        name: c.name,
        kind: c.kind,
        config: c.config,
        min_severity: c.min_severity,
        enabled: c.enabled,
      }));
    }
    if (sections.has("tags")) {
      doc.tags = db.tags.map((t) => ({ name: t.name, colour: t.colour }));
    }
    if (sections.has("settings")) {
      doc.settings = { retention: db.retentionOverrides };
    }
    if (sections.has("history")) {
      doc.history = [];
    }
    return new HttpResponse(JSON.stringify(doc, null, 2), {
      status: 200,
      headers: {
        "Content-Type": "application/json",
        "Content-Disposition": 'attachment; filename="lookout-export-20261212T000000Z.json"',
        "X-Request-Id": "req-export",
      },
    });
  }),

  http.post(`${API}/import`, async ({ request }) => {
    const url = new URL(request.url);
    const dryRun = url.searchParams.get("dry_run") === "true";
    const conflictPolicy = (url.searchParams.get("conflict_policy") ?? "skip") as ConflictPolicy;
    const text = await request.text();
    if (!text.trim()) {
      return apiError(422, "invalid_import", "the file is empty");
    }
    let parsed: {
      format?: string;
      schema_version?: number;
      watches?: { name?: string; url?: string }[];
      history?: unknown[];
    };
    try {
      parsed = JSON.parse(text) as typeof parsed;
    } catch {
      return apiError(422, "invalid_import", "the file is not valid JSON");
    }
    if (parsed.format !== "lookout-export") {
      return apiError(422, "invalid_import", "not a lookout-export file");
    }
    if ((parsed.schema_version ?? 1) > 1) {
      return apiError(422, "invalid_import", "schema_version is newer than this server supports");
    }
    const warnings: string[] = [];
    if (Array.isArray(parsed.history) && parsed.history.length > 0) {
      warnings.push("History is kept in export files for backup but is not imported.");
    }
    const items: ImportReportItem[] = (parsed.watches ?? []).map((w, index) => {
      const watchUrl = w.url ?? "";
      const existing = db.watches.find((x) => x.url === watchUrl);
      if (!/^https?:\/\//.test(watchUrl)) {
        return {
          kind: "watch",
          index,
          name: w.name ?? `entry ${index + 1}`,
          url: watchUrl || null,
          status: "skipped",
          action: "none",
          reasons: ["url: must be http or https"],
        };
      }
      if (existing && conflictPolicy === "skip") {
        return {
          kind: "watch",
          index,
          name: w.name ?? watchUrl,
          url: watchUrl,
          status: "skipped",
          action: "none",
          reasons: ["already watched"],
        };
      }
      if (existing && conflictPolicy === "overwrite") {
        if (!dryRun) existing.name = w.name ?? existing.name;
        return {
          kind: "watch",
          index,
          name: w.name ?? watchUrl,
          url: watchUrl,
          status: "mapped",
          action: "overwrite",
          reasons: [],
          ...(dryRun ? {} : { id: existing.id }),
        };
      }
      const createdName = existing ? `${w.name ?? watchUrl} (imported)` : (w.name ?? watchUrl);
      const id = crypto.randomUUID();
      if (!dryRun) {
        const now = new Date().toISOString();
        db.watches.push(
          makeWatch({
            id,
            name: createdName,
            url: watchUrl,
            interval_secs: 3600,
            enabled: true,
            last_checked_at: null,
            next_check_at: now,
            last_changed_at: null,
            created_at: now,
            updated_at: now,
          }),
        );
      }
      return {
        kind: "watch",
        index,
        name: createdName,
        url: watchUrl,
        status: existing ? "mapped_with_changes" : "mapped",
        action: "create",
        reasons: existing ? ["renamed to avoid conflict"] : [],
        ...(dryRun ? {} : { id }),
      };
    });
    const job = makeImportJob("lookout", dryRun, conflictPolicy, items, warnings);
    return json(job, dryRun ? 200 : 201);
  }),

  http.post(`${API}/import/changedetection`, async ({ request }) => {
    const url = new URL(request.url);
    const dryRun = url.searchParams.get("dry_run") === "true";
    const conflictPolicy = (url.searchParams.get("conflict_policy") ?? "skip") as ConflictPolicy;
    const text = await request.text();
    if (!text.trim()) {
      return apiError(422, "invalid_import", "the file is empty");
    }
    const items: ImportReportItem[] = [
      {
        kind: "watch",
        index: 0,
        name: "Migrated shop",
        url: "https://migrated.example/",
        status: "mapped_with_changes",
        action: "create",
        reasons: ["notification URLs are not carried over; map an alert channel"],
        ...(dryRun ? {} : { id: crypto.randomUUID() }),
      },
    ];
    if (!dryRun) {
      const now = new Date().toISOString();
      db.watches.push(
        makeWatch({
          id: items[0]!.id!,
          name: "Migrated shop",
          url: "https://migrated.example/",
          interval_secs: 3600,
          enabled: true,
          last_checked_at: null,
          next_check_at: now,
          last_changed_at: null,
          created_at: now,
          updated_at: now,
        }),
      );
    }
    const job = makeImportJob("changedetection", dryRun, conflictPolicy, items);
    return json(job, dryRun ? 200 : 201);
  }),

  http.post(`${API}/watches/bulk`, async ({ request }) => {
    const url = new URL(request.url);
    const dryRun = url.searchParams.get("dry_run") === "true";
    const body = (await request.json()) as BulkImportInput;
    if (!body.content.trim()) {
      return apiError(400, "validation_failed", "1 field is invalid", {
        fields: { content: "is required" },
      });
    }
    const lines = body.content
      .split(/\r?\n/)
      .map((l) => l.trim())
      .filter((l) => l && !l.startsWith("#"));
    const items: ImportReportItem[] = lines.map((line, index) => {
      const candidate = body.format === "csv" ? (line.split(",")[0]?.trim() ?? "") : line;
      if (!/^https?:\/\//.test(candidate)) {
        return {
          kind: "watch",
          index,
          name: `entry ${index + 1}`,
          url: candidate || null,
          status: "skipped",
          action: "none",
          reasons: ["url: must be http or https"],
        };
      }
      if (db.watches.some((w) => w.url === candidate)) {
        return {
          kind: "watch",
          index,
          name: candidate,
          url: candidate,
          status: "skipped",
          action: "none",
          reasons: ["already watched"],
        };
      }
      const id = crypto.randomUUID();
      if (!dryRun) {
        const now = new Date().toISOString();
        db.watches.push(
          makeWatch({
            id,
            name: candidate,
            url: candidate,
            interval_secs: body.interval_secs ?? 3600,
            enabled: true,
            last_checked_at: null,
            next_check_at: now,
            last_changed_at: null,
            created_at: now,
            updated_at: now,
          }),
        );
      }
      return {
        kind: "watch",
        index,
        name: candidate,
        url: candidate,
        status: "mapped",
        action: "create",
        reasons: [],
        ...(dryRun ? {} : { id }),
      };
    });
    const job = makeImportJob("bulk", dryRun, "skip", items);
    return json(job, dryRun ? 200 : 201);
  }),

  http.get(`${API}/import/jobs`, () =>
    json({
      items: db.importJobs.slice(0, 50).map((j) => ({
        id: j.id,
        source: j.source,
        dry_run: j.dry_run,
        conflict_policy: j.conflict_policy,
        created_at: j.created_at,
        summary: j.summary,
      })),
    }),
  ),

  http.get(`${API}/import/jobs/:id`, ({ params, request }) => {
    const job = db.importJobs.find((j) => j.id === params.id);
    if (!job) return apiError(404, "not_found", "import job not found");
    const url = new URL(request.url);
    const headers: Record<string, string> = { "X-Request-Id": "req-ok" };
    if (url.searchParams.get("download") === "true") {
      headers["Content-Disposition"] = `attachment; filename="lookout-import-${job.id}.json"`;
    }
    return HttpResponse.json(job, { status: 200, headers });
  }),

  http.get(`${API}/channels`, () => json({ items: db.channels, total: db.channels.length })),

  http.post(`${API}/channels`, async ({ request }) => {
    const body = (await request.json()) as ChannelCreateInput;
    const fields = validateChannelCreate(body);
    if (fields) return apiError(400, "validation_failed", "Invalid channel", { fields });
    if (body.secret) db.secrets.push(body.secret);
    const now = new Date().toISOString();
    const isEmail = body.kind === "email";
    const isIncoming = body.kind === "slack" || body.kind === "teams" || body.kind === "discord";
    const recipients = body.to ?? [];
    const defaultName = isEmail
      ? `Email to ${recipients[0] ?? ""}`
      : isIncoming
        ? body.kind === "teams"
          ? "Teams"
          : body.kind === "discord"
            ? "Discord"
            : "Slack"
        : `Webhook to ${new URL(body.url ?? "").host}`;
    const channel: Channel = {
      id: crypto.randomUUID(),
      kind: body.kind,
      name: body.name ?? defaultName,
      config: isEmail
        ? { to: recipients }
        : isIncoming
          ? { host: new URL(body.url ?? "").host }
          : { url: body.url },
      min_severity: body.min_severity ?? "none",
      enabled: body.enabled ?? true,
      secret_set: isIncoming ? Boolean(body.url) : Boolean(body.secret),
      created_at: now,
      updated_at: now,
    };
    db.channels.push(channel);
    return json(channel, 201);
  }),

  http.get(`${API}/channels/:id`, ({ params }) => {
    const c = db.channels.find((x) => x.id === params.id);
    return c ? json(c) : apiError(404, "not_found", "channel not found");
  }),

  http.patch(`${API}/channels/:id`, async ({ params, request }) => {
    const idx = db.channels.findIndex((x) => x.id === params.id);
    const current = db.channels[idx];
    if (!current) return apiError(404, "not_found", "channel not found");
    const body = (await request.json()) as ChannelUpdateInput;
    const fields = validateChannelUpdate(current.kind, body);
    if (fields) return apiError(400, "validation_failed", "Invalid channel", { fields });
    if (body.secret) db.secrets.push(body.secret);
    const isIncoming =
      current.kind === "slack" || current.kind === "teams" || current.kind === "discord";
    const updated: Channel = {
      ...current,
      name: body.name ?? current.name,
      config:
        current.kind === "email"
          ? body.to !== undefined && body.to !== null
            ? { to: body.to }
            : current.config
          : isIncoming
            ? body.url !== undefined && body.url !== null
              ? { host: new URL(body.url).host }
              : current.config
            : body.url !== undefined && body.url !== null
              ? { url: body.url }
              : current.config,
      min_severity: body.min_severity ?? current.min_severity,
      enabled: body.enabled ?? current.enabled,
      secret_set: isIncoming
        ? body.url
          ? true
          : current.secret_set
        : body.secret
          ? true
          : current.secret_set,
      updated_at: new Date().toISOString(),
    };
    db.channels[idx] = updated;
    return json(updated);
  }),

  http.delete(`${API}/channels/:id`, ({ params }) => {
    const before = db.channels.length;
    db.channels = db.channels.filter((x) => x.id !== params.id);
    if (db.channels.length === before) return apiError(404, "not_found", "channel not found");
    for (const k of Object.keys(db.watchChannels)) {
      db.watchChannels[k] = (db.watchChannels[k] ?? []).filter((id) => id !== params.id);
    }
    return new HttpResponse(null, { status: 204 });
  }),

  http.post(`${API}/channels/:id/test`, ({ params }) => {
    const c = db.channels.find((x) => x.id === params.id);
    if (!c) return apiError(404, "not_found", "channel not found");
    const failing = (channelConfig(c).url ?? "").includes("fail");
    return json({
      ok: !failing,
      status_code: failing ? 500 : 204,
      error: failing ? "receiver returned HTTP 500" : null,
      delivery_id: crypto.randomUUID(),
    });
  }),

  http.get(`${API}/watches/:id/channels`, ({ params }) => {
    if (!db.watches.some((w) => w.id === params.id)) {
      return apiError(404, "not_found", "watch not found");
    }
    return json({ channel_ids: db.watchChannels[String(params.id)] ?? [] });
  }),

  http.put(`${API}/watches/:id/channels`, async ({ params, request }) => {
    if (!db.watches.some((w) => w.id === params.id)) {
      return apiError(404, "not_found", "watch not found");
    }
    const { channel_ids } = (await request.json()) as { channel_ids: string[] };
    const unknown = channel_ids.filter((id) => !db.channels.some((c) => c.id === id));
    if (unknown.length) {
      return apiError(400, "validation_failed", "Invalid", {
        fields: { channel_ids: `unknown channel ids: ${unknown.join(", ")}` },
      });
    }
    db.watchChannels[String(params.id)] = channel_ids;
    return json({ channel_ids });
  }),

  http.post(`${API}/filters/preview`, async ({ request }) => {
    const body = (await request.json()) as FilterPreviewInput;
    if (!/^https?:\/\//.test(body.url)) {
      return apiError(400, "validation_failed", "Invalid", {
        fields: { url: "url must be http or https" },
      });
    }
    if (body.url.includes("unreachable")) {
      return apiError(502, "fetch_failed", "could not fetch the page: connection refused");
    }
    const include = body.include_selectors ?? [];
    const exclude = body.exclude_selectors ?? [];
    const ignore = body.ignore_selectors ?? [];
    const count = (sel: string) => (sel.startsWith(".missing") ? 0 : 1);
    const matches = {
      include_selectors: include.map(count),
      exclude_selectors: exclude.map(count),
      ignore_selectors: ignore.map(count),
    };
    const warnings = [...include, ...exclude, ...ignore]
      .filter((sel) => count(sel) === 0)
      .map((sel) => `Selector "${sel}" matched nothing.`);
    return json({
      text: `Example Domain\nThis domain is for use in examples.\n<script>not run</script>\n`,
      warnings,
      matches,
      final_url: body.url,
      status_code: 200,
    });
  }),
];

function validateChannelCreate(body: ChannelCreateInput): Record<string, string> | null {
  const fields: Record<string, string> = {};
  if (body.kind === "email") {
    if (!body.to || body.to.length === 0) fields.to = "at least one recipient is required";
    return Object.keys(fields).length ? fields : null;
  }
  if (body.kind === "slack" || body.kind === "teams" || body.kind === "discord") {
    if (!/^https:\/\//.test(body.url ?? "")) {
      fields.url = "must be an https URL";
    }
    return Object.keys(fields).length ? fields : null;
  }
  if (body.kind !== "webhook") fields.kind = "must be webhook, slack, teams, discord or email";
  if (!/^https?:\/\//.test(body.url ?? "")) {
    fields.url = "url must be http or https";
  }
  if ((body.secret ?? "").length < 16) {
    fields.secret = "must be between 16 and 512 characters";
  }
  return Object.keys(fields).length ? fields : null;
}

function validateChannelUpdate(
  kind: string,
  body: ChannelUpdateInput,
): Record<string, string> | null {
  const fields: Record<string, string> = {};
  if (kind === "email") {
    if (body.to !== undefined && (!body.to || body.to.length === 0)) {
      fields.to = "at least one recipient is required";
    }
    return Object.keys(fields).length ? fields : null;
  }
  if (kind === "slack" || kind === "teams" || kind === "discord") {
    if (body.url !== undefined && !/^https:\/\//.test(body.url ?? "")) {
      fields.url = "must be an https URL";
    }
    return Object.keys(fields).length ? fields : null;
  }
  if (body.url !== undefined && !/^https?:\/\//.test(body.url ?? "")) {
    fields.url = "url must be http or https";
  }
  if (body.secret !== undefined && (body.secret ?? "").length < 16) {
    fields.secret = "must be between 16 and 512 characters";
  }
  return Object.keys(fields).length ? fields : null;
}

export { apiError };
