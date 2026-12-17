import type { Watch } from "../api/types";
import { t, type MessageKey } from "../i18n";
import { STATUS_TONE, watchStatus, type WatchStatus } from "../lib/watchStatus";
import { Badge } from "./Badge";

const STATUS_KEY: Record<WatchStatus, MessageKey> = {
  ok: "watchStatus.ok",
  failing: "watchStatus.failing",
  paused: "watchStatus.paused",
  pending: "watchStatus.pending",
};

export function WatchStatusBadge({ watch }: { watch: Watch }) {
  const status = watchStatus(watch);
  return (
    <Badge tone={STATUS_TONE[status]} srPrefix={t("common.statusPrefix")}>
      {t(STATUS_KEY[status])}
    </Badge>
  );
}
