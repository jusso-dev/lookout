import type { Watch, WatchInput } from "../../api/types";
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

export interface WatchFormValues {
  name: string;
  url: string;
  interval: IntervalParts;
  enabled: boolean;
  include_selectors: string[];
  exclude_selectors: string[];
  ignore_selectors: string[];
}

export type WatchField =
  "name" | "url" | "interval" | "include_selectors" | "exclude_selectors" | "ignore_selectors";

export type WatchErrors = Partial<Record<WatchField, string>>;

/** Mirrors the API rules: http(s) only, <= 2048 chars, interval >= 60 s. */
export function validateUrl(raw: string): string | undefined {
  const url = raw.trim();
  if (!url) return "Enter the URL to watch";
  if (url.length > MAX_URL_LENGTH) return `URL must be ${MAX_URL_LENGTH} characters or fewer`;
  let parsed: URL;
  try {
    parsed = new URL(url);
  } catch {
    return "Enter a full URL, starting with https:// or http://";
  }
  if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
    return "URL must start with https:// or http://";
  }
  if (!parsed.hostname) return "URL must include a host name";
  return undefined;
}

function cleanSelectors(list: string[]): string[] {
  return list.map((s) => s.trim()).filter(Boolean);
}

/** Client-side selector checks, shared with the filter preview. */
export function validateSelectorField(list: string[]): string | undefined {
  const cleaned = cleanSelectors(list);
  if (cleaned.length > MAX_SELECTORS) return `Use ${MAX_SELECTORS} selectors or fewer`;
  const long = cleaned.find((s) => s.length > MAX_SELECTOR_LENGTH);
  if (long) return `Each selector must be ${MAX_SELECTOR_LENGTH} characters or fewer`;
  if (typeof document !== "undefined") {
    for (const s of cleaned) {
      try {
        document.createDocumentFragment().querySelector(s);
      } catch {
        return `"${s}" is not a valid CSS selector`;
      }
    }
  }
  return undefined;
}

export function validateWatch(v: WatchFormValues): WatchErrors {
  const errors: WatchErrors = {};
  const url = validateUrl(v.url);
  if (url) errors.url = url;
  if (v.name.trim().length > MAX_NAME_LENGTH) {
    errors.name = `Name must be ${MAX_NAME_LENGTH} characters or fewer`;
  }
  const secs = partsToSecs(v.interval);
  if (secs === null) errors.interval = "Enter a whole number for the custom interval";
  else if (secs < MIN_INTERVAL_SECS) errors.interval = "Interval must be at least 60 seconds";
  for (const field of ["include_selectors", "exclude_selectors", "ignore_selectors"] as const) {
    const e = validateSelectorField(v[field]);
    if (e) errors[field] = e;
  }
  return errors;
}

export function toWatchInput(v: WatchFormValues): WatchInput {
  const name = v.name.trim();
  return {
    name: name || null,
    url: v.url.trim(),
    interval_secs: partsToSecs(v.interval) ?? MIN_INTERVAL_SECS,
    enabled: v.enabled,
    include_selectors: cleanSelectors(v.include_selectors),
    exclude_selectors: cleanSelectors(v.exclude_selectors),
    ignore_selectors: cleanSelectors(v.ignore_selectors),
  };
}

const API_FIELD_MAP: Record<string, WatchField> = {
  name: "name",
  url: "url",
  interval_secs: "interval",
  interval: "interval",
  include_selectors: "include_selectors",
  exclude_selectors: "exclude_selectors",
  ignore_selectors: "ignore_selectors",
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
  return {
    name: watch?.name ?? "",
    url: watch?.url ?? "",
    interval: watch ? secsToParts(watch.interval_secs) : secsToParts(300),
    enabled: watch?.enabled ?? true,
    include_selectors: watch?.include_selectors ?? [],
    exclude_selectors: watch?.exclude_selectors ?? [],
    ignore_selectors: watch?.ignore_selectors ?? [],
  };
}
