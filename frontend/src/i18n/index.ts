import { CATALOGUES, DEFAULT_LOCALE, enAU, type MessageCatalogue, type MessageKey } from "./en-AU";

export { CATALOGUES, DEFAULT_LOCALE, enAU };
export type { MessageCatalogue, MessageKey };

export type MessageParams = Record<string, string | number>;

/** Active browser locale tag (for example `"en-AU"`), or `DEFAULT_LOCALE` in SSR/fallback. */
export function browserLocale(): string {
  if (typeof navigator !== "undefined") {
    const primary = navigator.languages[0] ?? navigator.language;
    if (primary) return primary;
  }
  return DEFAULT_LOCALE;
}

/**
 * Resolve the catalogue locale tag for `locale`: exact match, then matching
 * language subtag (for example `en-GB` -> `en-AU`), then `DEFAULT_LOCALE`.
 */
export function resolveLocale(locale?: string): string {
  const tag = (locale ?? browserLocale()).trim();
  if (tag && Object.prototype.hasOwnProperty.call(CATALOGUES, tag)) return tag;
  const lower = tag.toLowerCase();
  for (const key of Object.keys(CATALOGUES)) {
    if (key.toLowerCase() === lower) return key;
  }
  const lang = lower.split("-")[0];
  if (lang) {
    for (const key of Object.keys(CATALOGUES)) {
      if (key.toLowerCase().split("-")[0] === lang) return key;
    }
  }
  return DEFAULT_LOCALE;
}

/**
 * Pick the best message catalogue for `locale`: exact match, then matching
 * language subtag (for example `en-GB` -> `en-AU`), then `en-AU`.
 */
export function resolveCatalogue(locale?: string): MessageCatalogue {
  return CATALOGUES[resolveLocale(locale)] ?? enAU;
}

/**
 * Look up a message by key and replace `{name}` placeholders.
 */
export function t(key: MessageKey, params?: MessageParams, locale?: string): string {
  const template = resolveCatalogue(locale)[key];
  if (!params) return template;
  return template.replace(/\{(\w+)\}/g, (match, name: string) => {
    const value = params[name];
    return value === undefined ? match : String(value);
  });
}

/**
 * Pick singular or plural catalogue key using `Intl.PluralRules` for the
 * matched catalogue's locale (so grammar always matches the rendered copy)
 * and interpolate `{count}` via `Intl.NumberFormat` in the browser locale.
 */
export function plural(
  count: number,
  singularKey: MessageKey,
  pluralKey: MessageKey,
  params?: MessageParams,
  locale?: string,
): string {
  const category = new Intl.PluralRules(resolveLocale(locale)).select(count);
  const key = category === "one" ? singularKey : pluralKey;
  return t(key, { count: formatNumber(count, undefined, locale), ...params }, locale);
}

/** Format a number using `Intl.NumberFormat` with the browser locale. */
export function formatNumber(
  value: number,
  options?: Intl.NumberFormatOptions,
  locale?: string,
): string {
  return new Intl.NumberFormat(locale, options).format(value);
}

/** Format a 0..1 fraction as a percentage using `Intl.NumberFormat`. */
export function formatPercent(fraction: number, locale?: string): string {
  return new Intl.NumberFormat(locale, {
    style: "percent",
    maximumFractionDigits: 0,
  }).format(fraction);
}

const ROLE_KEYS: Record<string, MessageKey> = {
  owner: "role.owner",
  editor: "role.editor",
  viewer: "role.viewer",
};

/** Translate a workspace role value using the active catalogue, falling back to the raw value. */
export function roleLabel(role: string, locale?: string): string {
  const key = ROLE_KEYS[role];
  return key ? t(key, undefined, locale) : role;
}

const SEVERITY_KEYS: Record<string, MessageKey> = {
  none: "severity.none",
  low: "severity.low",
  medium: "severity.medium",
  high: "severity.high",
  critical: "severity.critical",
};

/** Translate a severity value using the active catalogue, falling back to the raw value. */
export function severityLabel(severity: string, locale?: string): string {
  const key = SEVERITY_KEYS[severity];
  return key ? t(key, undefined, locale) : severity;
}

const CHANNEL_KIND_KEYS: Record<string, MessageKey> = {
  webhook: "channelForm.kindWebhook",
  email: "channelForm.kindEmail",
  slack: "channelForm.kindSlack",
  teams: "channelForm.kindTeams",
  discord: "channelForm.kindDiscord",
};

/** Translate an alert channel kind using the active catalogue, falling back to the raw value. */
export function channelKindLabel(kind: string, locale?: string): string {
  const key = CHANNEL_KIND_KEYS[kind];
  return key ? t(key, undefined, locale) : kind;
}
