import type { Severity } from "../api/types";
import type { BadgeTone } from "../components/Badge";

export const SEVERITY_TONE: Record<Severity, BadgeTone> = {
  none: "neutral",
  low: "info",
  medium: "warning",
  high: "danger",
  critical: "danger",
};

export const SEVERITY_RANK: Record<Severity, number> = {
  none: 0,
  low: 1,
  medium: 2,
  high: 3,
  critical: 4,
};
