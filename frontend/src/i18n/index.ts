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
 * Pick the best message catalogue for `locale`: exact match, then matching
 * language subtag (for example `en-GB` -> `en-AU`), then `en-AU`.
 */
export function resolveCatalogue(locale?: string): MessageCatalogue {
  const tag = (locale ?? browserLocale()).trim();
  const exact = CATALOGUES[tag];
  if (exact) return exact;
  const lower = tag.toLowerCase();
  for (const [key, cat] of Object.entries(CATALOGUES)) {
    if (key.toLowerCase() === lower) return cat;
  }
  const lang = lower.split("-")[0];
  if (lang) {
    for (const [key, cat] of Object.entries(CATALOGUES)) {
      if (key.toLowerCase().split("-")[0] === lang) return cat;
    }
  }
  return enAU;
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
 * browser locale and interpolate `{count}` via `Intl.NumberFormat`.
 */
export function plural(
  count: number,
  singularKey: MessageKey,
  pluralKey: MessageKey,
  params?: MessageParams,
  locale?: string,
): string {
  const category = new Intl.PluralRules(locale).select(count);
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
