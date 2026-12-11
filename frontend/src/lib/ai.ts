import type { BadgeTone } from "../components/Badge";

export interface VerdictInfo {
  label: string;
  tone: BadgeTone;
}

const VERDICTS: Record<string, VerdictInfo> = {
  likely_defacement: { label: "Likely defacement", tone: "danger" },
  benign_churn: { label: "Benign churn", tone: "success" },
  uncertain: { label: "Uncertain", tone: "warning" },
};

/** Text label and tone for a verdict. Unknown values are shown as given. */
export function verdictInfo(verdict: string): VerdictInfo {
  return VERDICTS[verdict] ?? { label: verdict.replace(/_/g, " "), tone: "neutral" };
}

/** "82%" for 0.82. Out-of-range or missing values give null. */
export function formatConfidence(value: number | null | undefined): string | null {
  if (typeof value !== "number" || !Number.isFinite(value)) return null;
  const clamped = Math.min(1, Math.max(0, value));
  return `${Math.round(clamped * 100)}%`;
}

export type AiState = "done" | "pending" | "failed" | "skipped" | "budget_exhausted" | "none";

/**
 * Where the analysis stands. Without `ai_status` (older servers) the
 * presence of a summary or verdict means done.
 */
export function aiState(c: {
  ai_status?: string | null;
  ai_summary?: string | null;
  ai_verdict?: string | null;
}): AiState {
  switch (c.ai_status) {
    case "pending":
    case "failed":
    case "skipped":
    case "budget_exhausted":
    case "done":
      return c.ai_status;
    default:
      return c.ai_summary || c.ai_verdict ? "done" : "none";
  }
}
