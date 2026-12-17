import { useState } from "react";
import { isApiError } from "../../api/client";
import type { ErrorSummaryItem } from "../../components/ErrorSummary";
import { formatNumber, t } from "../../i18n";
import { describeError } from "../../lib/errors";

export const MIN_PASSWORD = 12;

/**
 * Field errors plus a summary for one form. `fields` maps API field names
 * to control ids, in visual order, so the summary links to each control.
 */
export function useFormErrors<F extends string>(fields: Record<F, string>) {
  const [errors, setErrors] = useState<Partial<Record<F, string>>>({});
  const [formError, setFormError] = useState<string | null>(null);
  const [focusKey, setFocusKey] = useState(0);

  const summary: ErrorSummaryItem[] = [
    ...(formError ? [{ fieldId: Object.values<string>(fields)[0] ?? "", message: formError }] : []),
    ...(Object.keys(fields) as F[])
      .filter((f) => errors[f])
      .map((f) => ({ fieldId: fields[f], message: errors[f] ?? "" })),
  ];

  return {
    errors,
    summary,
    focusKey,
    /** Show client-side errors; returns true if there were none. */
    check: (found: Partial<Record<F, string>>): boolean => {
      setFormError(null);
      setErrors(found);
      const ok = Object.values(found).every((v) => !v);
      if (!ok) setFocusKey((k) => k + 1);
      return ok;
    },
    /** Show an API failure: per-field messages when present, else the message. */
    fail: (error: unknown) => {
      const server = isApiError(error) ? error.fieldErrors() : {};
      const mapped: Partial<Record<F, string>> = {};
      for (const f of Object.keys(fields) as F[]) {
        if (server[f]) mapped[f] = `${label(f)} ${server[f]}`;
      }
      setErrors(mapped);
      setFormError(Object.keys(mapped).length ? null : describeError(error).message);
      setFocusKey((k) => k + 1);
    },
  };
}

function label(field: string): string {
  const words = field.replace(/_/g, " ");
  return words.charAt(0).toUpperCase() + words.slice(1);
}

export function validateEmail(value: string): string | undefined {
  return /^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(value.trim()) ? undefined : t("auth.emailInvalid");
}

export function validateNewPassword(value: string): string | undefined {
  return value.length >= MIN_PASSWORD
    ? undefined
    : t("auth.passwordTooShort", { min: formatNumber(MIN_PASSWORD) });
}

/** Only same-app paths, so `?next=` cannot send people to another site. */
export function safeNext(raw: string | null): string {
  if (!raw?.startsWith("/") || raw.startsWith("//") || raw.startsWith("/\\")) return "/";
  return raw;
}
