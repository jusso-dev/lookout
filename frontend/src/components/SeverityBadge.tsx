import type { Severity } from "../api/types";
import { SEVERITY_TONE } from "../lib/severity";
import { Badge } from "./Badge";

export function SeverityBadge({ severity }: { severity: Severity | null | undefined }) {
  if (!severity) return <span className="muted">Not scored</span>;
  return (
    <Badge tone={SEVERITY_TONE[severity]} srPrefix="Severity:">
      {severity}
    </Badge>
  );
}
