import { t } from "../i18n";
import { formatDateTime, formatRelative } from "../lib/format";

export interface TimeProps {
  value: string | null | undefined;
  /** Text when there is no timestamp. */
  empty?: string;
  mode?: "relative" | "absolute";
}

/** Relative or absolute time in the browser's locale, with the absolute time on hover. */
export function Time({ value, empty = t("common.never"), mode = "relative" }: TimeProps) {
  if (!value) return <span className="muted">{empty}</span>;
  const absolute = formatDateTime(value);
  return (
    <time dateTime={value} title={absolute}>
      {mode === "relative" ? formatRelative(value) : absolute}
    </time>
  );
}
