import type { Severity } from "../api/types";
import { t, type MessageKey } from "../i18n";
import { SEVERITY_TONE } from "../lib/severity";
import { Badge } from "./Badge";

const SEVERITY_KEY: Record<Severity, MessageKey> = {
  none: "severity.none",
  low: "severity.low",
  medium: "severity.medium",
  high: "severity.high",
  critical: "severity.critical",
};

export function SeverityBadge({ severity }: { severity: Severity | null | undefined }) {
  if (!severity) return <span className="muted">{t("common.notScored")}</span>;
  return (
    <Badge tone={SEVERITY_TONE[severity]} srPrefix={t("common.severityPrefix")}>
      {t(SEVERITY_KEY[severity])}
    </Badge>
  );
}
