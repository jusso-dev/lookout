import { formatNumber, plural, t } from "../i18n";

const UNITS: [Intl.RelativeTimeFormatUnit, number][] = [
  ["year", 365 * 24 * 3600],
  ["month", 30 * 24 * 3600],
  ["week", 7 * 24 * 3600],
  ["day", 24 * 3600],
  ["hour", 3600],
  ["minute", 60],
  ["second", 1],
];

/** Absolute date-time in the browser's locale and time zone. */
export function formatDateTime(iso: string, locale?: string): string {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  return new Intl.DateTimeFormat(locale, {
    dateStyle: "medium",
    timeStyle: "medium",
  }).format(d);
}

/** "3 minutes ago" / "in 2 hours". */
export function formatRelative(iso: string, now: number = Date.now(), locale?: string): string {
  const ts = new Date(iso).getTime();
  if (Number.isNaN(ts)) return iso;
  const diffSecs = Math.round((ts - now) / 1000);
  const abs = Math.abs(diffSecs);
  if (abs < 10) return t("time.justNow", undefined, locale);
  const rtf = new Intl.RelativeTimeFormat(locale, { numeric: "auto" });
  for (const [unit, secs] of UNITS) {
    if (abs >= secs || unit === "second") {
      return rtf.format(Math.round(diffSecs / secs), unit);
    }
  }
  return iso;
}

/** 300 -> "5 min", 3600 -> "1 h", 90 -> "90 s", 86400 -> "1 day". */
export function formatInterval(secs: number, locale?: string): string {
  if (secs % 86400 === 0) {
    return plural(secs / 86400, "interval.day", "interval.days", undefined, locale);
  }
  if (secs % 3600 === 0) {
    return t("interval.hours", { count: formatNumber(secs / 3600, undefined, locale) }, locale);
  }
  if (secs % 60 === 0) {
    return t("interval.minutes", { count: formatNumber(secs / 60, undefined, locale) }, locale);
  }
  return t("interval.seconds", { count: formatNumber(secs, undefined, locale) }, locale);
}

export function hostOf(url: string): string {
  try {
    return new URL(url).host;
  } catch {
    return url;
  }
}

const BYTE_UNIT_KEYS = ["bytes.B", "bytes.KB", "bytes.MB", "bytes.GB", "bytes.TB"] as const;

/** Human-readable byte size using `Intl.NumberFormat` (e.g. 0 B, 1.5 KB, 5.2 MB). */
export function formatBytes(bytes: number, locale?: string): string {
  if (!Number.isFinite(bytes) || bytes <= 0) {
    return `${formatNumber(0, undefined, locale)} ${t("bytes.B", undefined, locale)}`;
  }
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < BYTE_UNIT_KEYS.length - 1) {
    value /= 1024;
    unit++;
  }
  const maximumFractionDigits = unit === 0 ? 0 : value >= 10 ? 1 : 2;
  const formatted = formatNumber(value, { maximumFractionDigits }, locale);
  const unitKey = BYTE_UNIT_KEYS[unit] ?? "bytes.B";
  return `${formatted} ${t(unitKey, undefined, locale)}`;
}

/** Format an ISO timestamp in a specific IANA time zone (falls back to UTC on invalid zone). */
export function formatDateTimeInZone(
  iso: string,
  timeZone?: string | null,
  locale?: string,
): string {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  const tz = timeZone?.trim() || "UTC";
  const opts: Intl.DateTimeFormatOptions = {
    year: "numeric",
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
    timeZoneName: "short",
  };
  try {
    return new Intl.DateTimeFormat(locale, { ...opts, timeZone: tz }).format(d);
  } catch {
    return new Intl.DateTimeFormat(locale, { ...opts, timeZone: "UTC" }).format(d);
  }
}
