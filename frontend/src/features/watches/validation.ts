import type {
  ExtractMode,
  RequestMethod,
  ScheduleSpec,
  Severity,
  TriggerRules,
  Watch,
  WatchInput,
  WatchRequestInput,
} from "../../api/types";
import { formatNumber, t } from "../../i18n";
import {
  MIN_INTERVAL_SECS,
  partsToSecs,
  secsToParts,
  type IntervalParts,
} from "../../lib/interval";

export const MAX_URL_LENGTH = 2048;
export const MAX_NAME_LENGTH = 200;
export const MAX_SELECTORS = 50;
export const MAX_SELECTOR_LENGTH = 500;
export const MAX_ALLOWLIST = 100;
export const MAX_PATTERNS = 20;
export const MAX_PATTERN_LENGTH = 500;
export const MAX_TIMEOUT_SECS = 120;
export const MAX_RETENTION_DAYS = 36500;
export const MAX_RETENTION_SNAPSHOTS = 1000000;

export interface HeaderRow {
  id: string;
  name: string;
  /** Empty string when `stored` is true and unchanged (sends `null` to preserve stored value). */
  value: string;
  /** True when the backend already stores a value for this header name. */
  stored: boolean;
}

export interface WatchFormValues {
  name: string;
  url: string;
  interval: IntervalParts;
  enabled: boolean;
  tag_ids: string[];

  // Filters
  extract_mode: ExtractMode;
  json_path: string;
  include_selectors: string[];
  exclude_selectors: string[];
  ignore_selectors: string[];
  ignore_text: string[];
  ignore_regex: string[];
  ignore_whitespace: boolean;
  ignore_case: boolean;

  // Schedule
  schedule_kind: "interval" | "cron";
  cron: string;
  timezone: string;
  active_hours_enabled: boolean;
  active_hours_start: string;
  active_hours_end: string;
  active_hours_days: number[];

  // Request
  request_method: RequestMethod;
  request_user_agent: string;
  request_timeout_secs: string;
  request_headers: HeaderRow[];
  request_body_set: boolean;
  request_body_mode: "keep" | "replace" | "clear";
  request_body: string;

  // Triggers
  trigger_appears: string[];
  trigger_disappears: string[];
  trigger_regex: string[];
  trigger_min_change_percent: string;

  // Defacement, AI & Retention
  alert_min_severity: Severity | "inherit";
  ignore_robots: boolean;
  script_allowlist: string[];
  severity_overrides: Record<string, Severity>;
  ai_enabled: boolean;
  retention_days: string;
  retention_snapshots: string;
}

export type WatchField =
  | "name"
  | "url"
  | "interval"
  | "extract_mode"
  | "json_path"
  | "include_selectors"
  | "exclude_selectors"
  | "ignore_selectors"
  | "ignore_text"
  | "ignore_regex"
  | "schedule"
  | "request"
  | "trigger_rules"
  | "script_allowlist"
  | "severity_overrides"
  | "retention_days"
  | "retention_snapshots";

export type WatchErrors = Partial<Record<WatchField, string>>;

/** Mirrors the API rules: http(s) only, <= 2048 chars. */
export function validateUrl(raw: string): string | undefined {
  const url = raw.trim();
  if (!url) return t("validation.urlRequired");
  if (url.length > MAX_URL_LENGTH) {
    return t("validation.urlTooLong", { max: formatNumber(MAX_URL_LENGTH) });
  }
  let parsed: URL;
  try {
    parsed = new URL(url);
  } catch {
    return t("validation.urlInvalid");
  }
  if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
    return t("validation.urlProtocol");
  }
  if (!parsed.hostname) return t("validation.urlHostname");
  return undefined;
}

function cleanList(list: string[]): string[] {
  return list.map((s) => s.trim()).filter(Boolean);
}

function isXPath(selector: string): boolean {
  return selector.startsWith("xpath:") || selector.startsWith("/") || selector.startsWith("(");
}

/** Client-side selector checks, shared with the filter preview. Supports CSS and XPath. */
export function validateSelectorField(list: string[]): string | undefined {
  const cleaned = cleanList(list);
  if (cleaned.length > MAX_SELECTORS) {
    return t("validation.selectorsMax", { max: formatNumber(MAX_SELECTORS) });
  }
  const long = cleaned.find((s) => s.length > MAX_SELECTOR_LENGTH);
  if (long) return t("validation.selectorTooLong", { max: formatNumber(MAX_SELECTOR_LENGTH) });
  if (typeof document !== "undefined") {
    for (const s of cleaned) {
      if (isXPath(s)) continue;
      try {
        document.createDocumentFragment().querySelector(s);
      } catch {
        return t("validation.selectorInvalid", { selector: s });
      }
    }
  }
  return undefined;
}

/** Validate a hostname matching backend `validate_allowlist` rules (domain like `cdn.example.com`). */
export function isValidAllowlistHost(raw: string): boolean {
  const trimmed = raw.trim().replace(/\.$/, "");
  if (!trimmed || trimmed.length > 253) return false;
  if (/[/:@*\s]/.test(trimmed)) return false;
  if (!trimmed.includes(".")) return false;
  // Reject IPv4 literals (backend requires Domain, not IP)
  if (/^\d+(\.\d+){3}$/.test(trimmed)) return false;
  try {
    const parsed = new URL(`https://${trimmed}`);
    const host = parsed.hostname.toLowerCase();
    return (
      Boolean(host) && host.includes(".") && !host.startsWith("[") && !/^\d+(\.\d+){3}$/.test(host)
    );
  } catch {
    return false;
  }
}

export function validateAllowlistField(list: string[]): string | undefined {
  const cleaned = cleanList(list);
  if (cleaned.length > MAX_ALLOWLIST) {
    return t("validation.allowlistMax", { max: formatNumber(MAX_ALLOWLIST) });
  }
  for (const h of cleaned) {
    if (!isValidAllowlistHost(h)) {
      return t("validation.allowlistInvalid", { host: h });
    }
  }
  return undefined;
}

function validatePatternList(list: string[], label: string): string | undefined {
  const cleaned = cleanList(list);
  if (cleaned.length > MAX_PATTERNS) {
    return t("validation.patternsMax", { label, max: formatNumber(MAX_PATTERNS) });
  }
  const long = cleaned.find((s) => s.length > MAX_PATTERN_LENGTH);
  if (long) return t("validation.patternTooLong", { max: formatNumber(MAX_PATTERN_LENGTH) });
  return undefined;
}

function validateWholeNumber(
  raw: string,
  min: number,
  max: number,
  label: string,
): string | undefined {
  const tVal = raw.trim();
  if (!tVal) return undefined;
  if (!/^\d+$/.test(tVal)) {
    return t("validation.wholeNumberRange", {
      label,
      min: formatNumber(min),
      max: formatNumber(max),
    });
  }
  const n = Number(tVal);
  if (n < min || n > max) {
    return t("validation.wholeNumberRange", {
      label,
      min: formatNumber(min),
      max: formatNumber(max),
    });
  }
  return undefined;
}

export function validateScheduleValues(v: WatchFormValues): string | undefined {
  if (v.schedule_kind === "cron") {
    const expr = v.cron.trim();
    if (!expr) return t("validation.cronRequired");
    if (expr.split(/\s+/).length !== 5) {
      return t("validation.cronFiveFields");
    }
  }
  if (v.active_hours_enabled) {
    const hhmm = /^\d{1,2}:\d{2}$/;
    if (!hhmm.test(v.active_hours_start.trim()) || !hhmm.test(v.active_hours_end.trim())) {
      return t("validation.activeHoursFormat");
    }
    if (v.active_hours_start.trim() === v.active_hours_end.trim()) {
      return t("validation.activeHoursDiffer");
    }
    if (v.active_hours_days.length === 0) {
      return t("validation.activeHoursDays");
    }
  }
  return undefined;
}

export function validateWatch(v: WatchFormValues): WatchErrors {
  const errors: WatchErrors = {};
  const url = validateUrl(v.url);
  if (url) errors.url = url;
  if (v.name.trim().length > MAX_NAME_LENGTH) {
    errors.name = t("validation.nameTooLong", { max: formatNumber(MAX_NAME_LENGTH) });
  }
  const secs = partsToSecs(v.interval);
  if (secs === null) errors.interval = t("validation.intervalWholeNumber");
  else if (secs < MIN_INTERVAL_SECS) {
    errors.interval = t("validation.intervalMin", { min: formatNumber(MIN_INTERVAL_SECS) });
  }

  for (const field of ["include_selectors", "exclude_selectors", "ignore_selectors"] as const) {
    const e = validateSelectorField(v[field]);
    if (e) errors[field] = e;
  }

  if (v.extract_mode === "json" && v.json_path.trim().length > 500) {
    errors.json_path = t("validation.jsonPathTooLong", { max: formatNumber(500) });
  }

  const ignoreTextErr = validatePatternList(v.ignore_text, t("watchForm.ignoreTextLabel"));
  if (ignoreTextErr) errors.ignore_text = ignoreTextErr;
  const ignoreRegexErr = validatePatternList(v.ignore_regex, t("watchForm.ignoreRegexLabel"));
  if (ignoreRegexErr) errors.ignore_regex = ignoreRegexErr;

  const schedErr = validateScheduleValues(v);
  if (schedErr) errors.schedule = schedErr;

  const timeoutErr = validateWholeNumber(
    v.request_timeout_secs,
    1,
    MAX_TIMEOUT_SECS,
    t("validation.timeoutLabel"),
  );
  if (timeoutErr) errors.request = timeoutErr;
  else if (
    (v.extract_mode === "json" || v.extract_mode === "feed" || v.extract_mode === "pdf") &&
    v.request_method === "HEAD"
  ) {
    errors.request = t("validation.headRequiresBody", { mode: v.extract_mode.toUpperCase() });
  } else {
    for (const row of v.request_headers) {
      const name = row.name.trim();
      const val = row.value;
      if (!name && !val && !row.stored) continue;
      if (!name) {
        errors.request = t("validation.headerNameRequired");
        break;
      }
      if (!row.stored && !val) {
        errors.request = t("validation.headerValueRequired", { name });
        break;
      }
    }
  }

  if (v.trigger_min_change_percent.trim()) {
    const n = Number(v.trigger_min_change_percent.trim());
    if (!Number.isFinite(n) || n < 0 || n > 100) {
      errors.trigger_rules = t("validation.minChangePercentRange");
    }
  }

  const allowErr = validateAllowlistField(v.script_allowlist);
  if (allowErr) errors.script_allowlist = allowErr;

  const daysErr = validateWholeNumber(
    v.retention_days,
    0,
    MAX_RETENTION_DAYS,
    t("validation.retentionDaysLabel"),
  );
  if (daysErr) errors.retention_days = daysErr;
  const snapsErr = validateWholeNumber(
    v.retention_snapshots,
    0,
    MAX_RETENTION_SNAPSHOTS,
    t("validation.retentionSnapshotsLabel"),
  );
  if (snapsErr) errors.retention_snapshots = snapsErr;

  return errors;
}

export function buildScheduleSpec(v: WatchFormValues): ScheduleSpec {
  const hasCustom =
    v.schedule_kind === "cron" || v.active_hours_enabled || Boolean(v.timezone.trim());
  if (!hasCustom) return {};
  const spec: ScheduleSpec = {
    kind: v.schedule_kind,
  };
  if (v.schedule_kind === "cron") spec.cron = v.cron.trim();
  if (v.timezone.trim()) spec.timezone = v.timezone.trim();
  if (v.active_hours_enabled) {
    spec.active_hours = {
      start: v.active_hours_start.trim(),
      end: v.active_hours_end.trim(),
      days: [...v.active_hours_days].sort((a, b) => a - b),
    };
  }
  return spec;
}

function buildRequestInput(v: WatchFormValues, initial?: Watch): WatchRequestInput | undefined {
  const nonEmptyHeaders = v.request_headers.filter((h) => h.name.trim() !== "");
  const headersChanged =
    nonEmptyHeaders.some((h) => !h.stored || h.value !== "") ||
    (initial?.request.header_names ?? []).length !== nonEmptyHeaders.length;
  const hasHeaders = nonEmptyHeaders.length > 0;
  const ua = v.request_user_agent.trim() || null;
  const timeout = v.request_timeout_secs.trim() ? Number(v.request_timeout_secs.trim()) : null;
  const bodyChanged = v.request_body_mode !== "keep";

  const isAllDefault =
    v.request_method === "GET" &&
    ua === null &&
    timeout === null &&
    !hasHeaders &&
    !v.request_body_set &&
    !bodyChanged &&
    !headersChanged;
  if (isAllDefault && !initial?.request.header_names.length && !initial?.request.body_set) {
    return undefined;
  }

  const req: WatchRequestInput = {
    method: v.request_method,
    user_agent: ua,
    timeout_secs: timeout,
  };

  if (headersChanged || !initial) {
    const map: Record<string, string | null> = {};
    for (const h of nonEmptyHeaders) {
      const name = h.name.trim();
      map[name] = h.stored && h.value === "" ? null : h.value;
    }
    if (Object.keys(map).length > 0 || (initial?.request.header_names.length ?? 0) > 0) {
      req.headers = map;
    }
  }

  if (v.request_method === "POST") {
    if (v.request_body_mode === "replace") {
      req.body = v.request_body;
    } else if (v.request_body_mode === "clear") {
      req.body = null;
    }
  } else if (v.request_body_set || v.request_body_mode === "clear") {
    req.body = null;
  }

  return req;
}

export function toWatchInput(v: WatchFormValues, initial?: Watch): WatchInput {
  const name = v.name.trim();
  const appears = cleanList(v.trigger_appears);
  const disappears = cleanList(v.trigger_disappears);
  const regex = cleanList(v.trigger_regex);
  const minPct = v.trigger_min_change_percent.trim();
  const trigger_rules: TriggerRules = {
    ...(appears.length > 0 ? { appears } : {}),
    ...(disappears.length > 0 ? { disappears } : {}),
    ...(regex.length > 0 ? { regex } : {}),
    ...(minPct !== "" ? { min_change_percent: Number(minPct) } : {}),
  };

  const schedule = buildScheduleSpec(v);
  const request = buildRequestInput(v, initial);

  return {
    name: name || null,
    url: v.url.trim(),
    interval_secs: partsToSecs(v.interval) ?? MIN_INTERVAL_SECS,
    enabled: v.enabled,
    include_selectors: cleanList(v.include_selectors),
    exclude_selectors: cleanList(v.exclude_selectors),
    ignore_selectors: cleanList(v.ignore_selectors),
    extract_mode: v.extract_mode,
    json_path: v.extract_mode === "json" ? v.json_path.trim() || null : null,
    ignore_text: cleanList(v.ignore_text),
    ignore_regex: cleanList(v.ignore_regex),
    ignore_whitespace: v.ignore_whitespace,
    ignore_case: v.ignore_case,
    trigger_rules,
    schedule,
    ...(request !== undefined ? { request } : {}),
    alert_min_severity: v.alert_min_severity === "inherit" ? null : v.alert_min_severity,
    ignore_robots: v.ignore_robots,
    script_allowlist: cleanList(v.script_allowlist).map((h) => h.toLowerCase().replace(/\.$/, "")),
    severity_overrides: v.severity_overrides,
    ai_enabled: v.ai_enabled,
    retention_days: v.retention_days.trim() === "" ? null : Number(v.retention_days.trim()),
    retention_snapshots:
      v.retention_snapshots.trim() === "" ? null : Number(v.retention_snapshots.trim()),
  };
}

const API_FIELD_MAP: Record<string, WatchField> = {
  name: "name",
  url: "url",
  interval_secs: "interval",
  interval: "interval",
  extract_mode: "extract_mode",
  json_path: "json_path",
  include_selectors: "include_selectors",
  exclude_selectors: "exclude_selectors",
  ignore_selectors: "ignore_selectors",
  ignore_text: "ignore_text",
  ignore_regex: "ignore_regex",
  schedule: "schedule",
  request: "request",
  trigger_rules: "trigger_rules",
  script_allowlist: "script_allowlist",
  severity_overrides: "severity_overrides",
  retention_days: "retention_days",
  retention_snapshots: "retention_snapshots",
};

/** Map API validation details onto form fields; unknown keys are dropped. */
export function mapServerErrors(fieldErrors: Record<string, string>): WatchErrors {
  const out: WatchErrors = {};
  for (const [k, msg] of Object.entries(fieldErrors)) {
    const field = API_FIELD_MAP[k] ?? API_FIELD_MAP[k.replace(/\[\d+\]$/, "")];
    if (field && !out[field]) out[field] = msg;
  }
  return out;
}

export function initialValues(watch?: Watch): WatchFormValues {
  const sched = watch?.schedule;
  const req = watch?.request;
  const triggers = watch?.trigger_rules;
  return {
    name: watch?.name ?? "",
    url: watch?.url ?? "",
    interval: watch ? secsToParts(watch.interval_secs) : secsToParts(300),
    enabled: watch?.enabled ?? true,
    tag_ids: (watch?.tags ?? []).map((t) => t.id),

    extract_mode:
      watch?.extract_mode === "text" || watch?.extract_mode === "json"
        ? watch.extract_mode
        : "html",
    json_path: watch?.json_path ?? "",
    include_selectors: watch?.include_selectors ?? [],
    exclude_selectors: watch?.exclude_selectors ?? [],
    ignore_selectors: watch?.ignore_selectors ?? [],
    ignore_text: watch?.ignore_text ?? [],
    ignore_regex: watch?.ignore_regex ?? [],
    ignore_whitespace: watch?.ignore_whitespace ?? false,
    ignore_case: watch?.ignore_case ?? false,

    schedule_kind: sched?.kind === "cron" ? "cron" : "interval",
    cron: sched?.cron ?? "",
    timezone: sched?.timezone ?? "",
    active_hours_enabled: Boolean(sched?.active_hours),
    active_hours_start: sched?.active_hours?.start ?? "09:00",
    active_hours_end: sched?.active_hours?.end ?? "17:00",
    active_hours_days: sched?.active_hours?.days ?? [1, 2, 3, 4, 5],

    request_method: req?.method === "HEAD" || req?.method === "POST" ? req.method : "GET",
    request_user_agent: req?.user_agent ?? "",
    request_timeout_secs: req?.timeout_secs != null ? String(req.timeout_secs) : "",
    request_headers: (req?.header_names ?? []).map((name, i) => ({
      id: `stored-${i}-${name}`,
      name,
      value: "",
      stored: true,
    })),
    request_body_set: Boolean(req?.body_set),
    request_body_mode: "keep",
    request_body: "",

    trigger_appears: triggers?.appears ?? [],
    trigger_disappears: triggers?.disappears ?? [],
    trigger_regex: triggers?.regex ?? [],
    trigger_min_change_percent:
      triggers?.min_change_percent != null ? String(triggers.min_change_percent) : "",

    alert_min_severity: watch?.alert_min_severity ?? "inherit",
    ignore_robots: watch?.ignore_robots ?? false,
    script_allowlist: watch?.script_allowlist ?? [],
    severity_overrides: { ...(watch?.severity_overrides ?? {}) },
    ai_enabled: watch?.ai_enabled ?? false,
    retention_days: watch?.retention_days != null ? String(watch.retention_days) : "",
    retention_snapshots:
      watch?.retention_snapshots != null ? String(watch.retention_snapshots) : "",
  };
}
