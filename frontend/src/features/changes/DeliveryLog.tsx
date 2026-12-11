import type { Delivery } from "../../api/types";
import { Badge, type BadgeTone } from "../../components/Badge";
import { ErrorState } from "../../components/ErrorState";
import { Link } from "../../components/Link";
import { Skeleton } from "../../components/Skeleton";
import { Table, type Column } from "../../components/Table";
import { Time } from "../../components/Time";
import { useChangeDeliveries } from "./hooks";

const STATUS_TONE: Record<string, BadgeTone> = {
  sent: "success",
  pending: "info",
  failed: "warning",
  dead: "danger",
};

const STATUS_HELP: Record<string, string> = {
  pending: "waiting to send",
  failed: "will retry",
  dead: "gave up",
};

export function DeliveryStatusBadge({ status }: { status: string }) {
  return (
    <Badge tone={STATUS_TONE[status] ?? "neutral"} srPrefix="Delivery:">
      {status}
    </Badge>
  );
}

const COLUMNS: Column<Delivery>[] = [
  {
    key: "channel",
    label: "Channel",
    header: "Channel",
    rowHeader: true,
    cell: (d) => (
      <span className="watch-cell">
        <Link to="/channels">{d.channel_name}</Link>
        <span className="muted">{d.channel_kind}</span>
      </span>
    ),
  },
  {
    key: "status",
    label: "Status",
    header: "Status",
    cell: (d) => (
      <span className="row">
        <DeliveryStatusBadge status={d.status} />
        {STATUS_HELP[d.status] ? <span className="muted">{STATUS_HELP[d.status]}</span> : null}
      </span>
    ),
  },
  {
    key: "attempts",
    label: "Attempts",
    header: "Attempts",
    className: "num",
    cell: (d) => d.attempts,
  },
  {
    key: "result",
    label: "Last result",
    header: "Last result",
    cell: (d) =>
      d.last_error || d.last_status_code ? (
        <span className="stack-sm">
          {d.last_status_code ? <span className="mono">HTTP {d.last_status_code}</span> : null}
          {d.last_error ? <code className="delivery-error">{d.last_error}</code> : null}
        </span>
      ) : (
        <span className="muted">-</span>
      ),
  },
  {
    key: "when",
    label: "When",
    header: "When",
    cell: (d) =>
      d.sent_at ? (
        <>
          Sent <Time value={d.sent_at} />
        </>
      ) : d.status === "pending" || d.status === "failed" ? (
        <>
          Next try <Time value={d.next_attempt_at} empty="soon" />
        </>
      ) : (
        <>
          Queued <Time value={d.created_at} />
        </>
      ),
  },
];

/** Alerts sent (or not) for one change: every channel, attempt count and last error. */
export function DeliveryLog({ changeId }: { changeId: string }) {
  const deliveries = useChangeDeliveries(changeId);
  return (
    <section className="stack-sm" aria-labelledby="deliveries-h">
      <h2 id="deliveries-h" className="section-title">
        Alerts
      </h2>
      {deliveries.isPending ? (
        <Skeleton rows={2} label="Loading alerts" />
      ) : deliveries.isError ? (
        <ErrorState
          title="Could not load alerts"
          error={deliveries.error}
          onRetry={() => void deliveries.refetch()}
          retrying={deliveries.isFetching}
        />
      ) : deliveries.data.length === 0 ? (
        <p className="muted">
          No alerts for this change. Alerts go to channels mapped to the watch when the change meets
          their minimum severity. <Link to="/channels">Manage channels</Link>
        </p>
      ) : (
        <Table
          caption="Alert deliveries"
          captionHidden
          columns={COLUMNS}
          rows={deliveries.data}
          rowKey={(d) => d.id}
        />
      )}
    </section>
  );
}
