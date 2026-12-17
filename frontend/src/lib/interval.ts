import { t } from "../i18n";

export const MIN_INTERVAL_SECS = 60;

export interface IntervalPreset {
  value: string;
  label: string;
  secs: number;
}

export const INTERVAL_PRESETS: readonly IntervalPreset[] = [
  { value: "60", label: t("interval.preset.60"), secs: 60 },
  { value: "300", label: t("interval.preset.300"), secs: 300 },
  { value: "900", label: t("interval.preset.900"), secs: 900 },
  { value: "1800", label: t("interval.preset.1800"), secs: 1800 },
  { value: "3600", label: t("interval.preset.3600"), secs: 3600 },
  { value: "21600", label: t("interval.preset.21600"), secs: 21600 },
  { value: "43200", label: t("interval.preset.43200"), secs: 43200 },
  { value: "86400", label: t("interval.preset.86400"), secs: 86400 },
];

export const CUSTOM_PRESET = "custom";

export type IntervalUnit = "seconds" | "minutes" | "hours";

export const UNIT_SECS: Record<IntervalUnit, number> = {
  seconds: 1,
  minutes: 60,
  hours: 3600,
};

export interface IntervalParts {
  preset: string;
  amount: string;
  unit: IntervalUnit;
}

/** Map stored seconds back to form state: a preset if one matches, else custom. */
export function secsToParts(secs: number): IntervalParts {
  const preset = INTERVAL_PRESETS.find((p) => p.secs === secs);
  if (preset) return { preset: preset.value, amount: "", unit: "minutes" };
  if (secs % 3600 === 0)
    return { preset: CUSTOM_PRESET, amount: String(secs / 3600), unit: "hours" };
  if (secs % 60 === 0) return { preset: CUSTOM_PRESET, amount: String(secs / 60), unit: "minutes" };
  return { preset: CUSTOM_PRESET, amount: String(secs), unit: "seconds" };
}

/** Form state to seconds. Returns null when the custom amount is not a whole positive number. */
export function partsToSecs(parts: IntervalParts): number | null {
  if (parts.preset !== CUSTOM_PRESET) {
    const preset = INTERVAL_PRESETS.find((p) => p.value === parts.preset);
    return preset ? preset.secs : null;
  }
  const trimmed = parts.amount.trim();
  if (!/^\d+$/.test(trimmed)) return null;
  const n = Number(trimmed);
  if (!Number.isSafeInteger(n) || n <= 0) return null;
  return n * UNIT_SECS[parts.unit];
}
