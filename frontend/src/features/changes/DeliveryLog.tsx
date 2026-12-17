import type { Delivery } from "../../api/types";
import { Badge, type BadgeTone } from "../../components/Badge";
import { ErrorState } from "../../components/ErrorState";
import { Link } from "../../components/Link";
import { Skeleton } from "../../components/Skeleton";
import { Table, type Column } from "../../components/Table";
import { Time } from "../../components/Time";
import { channelKindLabel, formatNumber, t, type MessageKey } from "../../i18n";
import { useChangeDeliveries } from "./hooks";

const STATUS_TONE: Record<string, BadgeTone> = {
  sent: "success",
  pending: "info",
  failed: "warning",
  dead: "danger",
};

const STATUS_LABEL_KEY: Record<string, MessageKey> = {
  sent: "delivery.status.sent",
  pending: "delivery.status.pending",
  failed: "delivery.status.failed",
  dead: "delivery.status.dead",
};

const STATUS_HELP_KEY: Record<string, MessageKey> = {
  pending: "delivery.help.pending",
  failed: "delivery.help.failed",
  dead: "delivery.help.dead",
};

export function DeliveryStatusBadge({ status }: { status: string }) {
  const labelKey = STATUS_LABEL_KEY[status];
  return (
    <Badge tone={STATUS_TONE[status] ?? "neutral"} srPrefix={t("delivery.statusPrefix")}>
      {labelKey ? t(labelKey) : status}
    </Badge>
  );
}

const COLUMNS: Column<Delivery>[] = [
  {
    key: "channel",
    label: t("delivery.colChannel"),
    header: t("delivery.colChannel"),
    rowHeader: true,
    cell: (d) => (
      <span className="watch-cell">
        <Link to="/channels">{d.channel_name}</Link>
        <span className="muted">{channelKindLabel(d.channel_kind)}</span>
      </span>
    ),
  },
  {
    key: "status",
    label: t("common.status"),
    header: t("common.status"),
    cell: (d) => {
      const helpKey = STATUS_HELP_KEY[d.status];
      return (
        <span className="row">
          <DeliveryStatusBadge status={d.status} />
          {helpKey ? <span className="muted">{t(helpKey)}</span> : null}
        </span>
      );
    },
  },
  {
    key: "attempts",
    label: t("delivery.colAttempts"),
    header: t("delivery.colAttempts"),
    className: "num",
    cell: (d) => formatNumber(d.attempts),
  },
  {
    key: "result",
    label: t("delivery.colLastResult"),
    header: t("delivery.colLastResult"),
    cell: (d) =>
      d.last_error || d.last_status_code ? (
        <span className="stack-sm">
          {d.last_status_code ? (
            <span className="mono">{t("common.httpStatus", { code: d.last_status_code })}</span>
          ) : null}
          {d.last_error ? <code className="delivery-error">{d.last_error}</code> : null}
        </span>
      ) : (
        <span className="muted">{t("common.dash")}</span>
      ),
  },
  {
    key: "when",
    label: t("delivery.colWhen"),
    header: t("delivery.colWhen"),
    cell: (d) =>
      d.sent_at ? (
        <>
          {t("delivery.sentPrefix")} <Time value={d.sent_at} />
        </>
      ) : d.status === "pending" || d.status === "failed" ? (
        <>
          {t("delivery.nextTryPrefix")}{" "}
          <Time value={d.next_attempt_at} empty={t("delivery.soon")} />
        </>
      ) : (
        <>
          {t("delivery.queuedPrefix")} <Time value={d.created_at} />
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
        {t("delivery.heading")}
      </h2>
      {deliveries.isPending ? (
        <Skeleton rows={2} label={t("delivery.loading")} />
      ) : deliveries.isError ? (
        <ErrorState
          title={t("delivery.errorTitle")}
          error={deliveries.error}
          onRetry={() => void deliveries.refetch()}
          retrying={deliveries.isFetching}
        />
      ) : deliveries.data.length === 0 ? (
        <p className="muted">
          {t("delivery.emptyPrefix")} <Link to="/channels">{t("delivery.manageChannels")}</Link>
        </p>
      ) : (
        <Table
          caption={t("delivery.tableCaption")}
          captionHidden
          columns={COLUMNS}
          rows={deliveries.data}
          rowKey={(d) => d.id}
        />
      )}
    </section>
  );
}
