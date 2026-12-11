import type { Watch } from "../api/types";
import { STATUS_TONE, watchStatus } from "../lib/watchStatus";
import { Badge } from "./Badge";

export function WatchStatusBadge({ watch }: { watch: Watch }) {
  const status = watchStatus(watch);
  return (
    <Badge tone={STATUS_TONE[status]} srPrefix="Status:">
      {status}
    </Badge>
  );
}
