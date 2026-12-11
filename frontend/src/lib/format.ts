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
  const t = new Date(iso).getTime();
  if (Number.isNaN(t)) return iso;
  const diffSecs = Math.round((t - now) / 1000);
  const abs = Math.abs(diffSecs);
  if (abs < 10) return "just now";
  const rtf = new Intl.RelativeTimeFormat(locale, { numeric: "auto" });
  for (const [unit, secs] of UNITS) {
    if (abs >= secs || unit === "second") {
      return rtf.format(Math.round(diffSecs / secs), unit);
    }
  }
  return iso;
}

/** 300 -> "5 min", 3600 -> "1 h", 90 -> "90 s", 86400 -> "1 day". */
export function formatInterval(secs: number): string {
  if (secs % 86400 === 0) {
    const d = secs / 86400;
    return d === 1 ? "1 day" : `${d} days`;
  }
  if (secs % 3600 === 0) return `${secs / 3600} h`;
  if (secs % 60 === 0) return `${secs / 60} min`;
  return `${secs} s`;
}

export function hostOf(url: string): string {
  try {
    return new URL(url).host;
  } catch {
    return url;
  }
}
