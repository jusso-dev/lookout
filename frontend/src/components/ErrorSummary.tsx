import { useEffect, useRef } from "react";
import { t } from "../i18n";

export interface ErrorSummaryItem {
  /** id of the control to focus. */
  fieldId: string;
  message: string;
}

export interface ErrorSummaryProps {
  errors: readonly ErrorSummaryItem[];
  /** Change this (e.g. a submit counter) to move focus to the summary again. */
  focusKey: number;
  title?: string;
  /** Optional hook called before focusing a field (e.g. to switch tabs). */
  onSelectField?: (fieldId: string) => void;
}

/**
 * GOV.UK-style error summary. Receives focus after a failed submit; each
 * entry links to its field and moves focus there.
 */
export function ErrorSummary({
  errors,
  focusKey,
  title = t("common.errorSummaryTitle"),
  onSelectField,
}: ErrorSummaryProps) {
  const ref = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (focusKey > 0 && errors.length > 0) ref.current?.focus();
    // Focus only when a submit fails, not on every edit.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [focusKey]);

  if (errors.length === 0) return null;
  return (
    <div
      ref={ref}
      className="error-summary"
      tabIndex={-1}
      role="alert"
      aria-labelledby="error-summary-title"
    >
      <h2 id="error-summary-title" className="error-summary-title">
        {title}
      </h2>
      <ul>
        {errors.map((e) => (
          <li key={e.fieldId}>
            <a
              href={`#${e.fieldId}`}
              onClick={(ev) => {
                ev.preventDefault();
                onSelectField?.(e.fieldId);
                const el = document.getElementById(e.fieldId);
                if (el) {
                  el.focus();
                  el.scrollIntoView({ block: "center" });
                } else {
                  setTimeout(() => {
                    const later = document.getElementById(e.fieldId);
                    later?.focus();
                    later?.scrollIntoView({ block: "center" });
                  }, 0);
                }
              }}
            >
              {e.message}
            </a>
          </li>
        ))}
      </ul>
    </div>
  );
}
