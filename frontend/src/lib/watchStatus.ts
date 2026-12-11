import type { Watch } from "../api/types";
import type { BadgeTone } from "../components/Badge";

export type WatchStatus = "paused" | "failing" | "pending" | "ok";

export function watchStatus(
  w: Pick<Watch, "enabled" | "consecutive_failures" | "last_checked_at">,
): WatchStatus {
  if (!w.enabled) return "paused";
  if (w.consecutive_failures > 0) return "failing";
  if (!w.last_checked_at) return "pending";
  return "ok";
}

export const STATUS_TONE: Record<WatchStatus, BadgeTone> = {
  ok: "success",
  failing: "danger",
  paused: "neutral",
  pending: "info",
};

export function watchLabel(w: Pick<Watch, "name" | "url">): string {
  return w.name?.trim() ? w.name : w.url;
}
