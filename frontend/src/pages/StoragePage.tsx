import type { WatchStorageUsage } from "../api/types";
import { EmptyState } from "../components/EmptyState";
import { ErrorState } from "../components/ErrorState";
import { Link } from "../components/Link";
import { PageHeader } from "../components/PageHeader";
import { Skeleton } from "../components/Skeleton";
import { Table, type Column } from "../components/Table";
import { useStorageSummary } from "../features/retention/hooks";
import { formatNumber, t } from "../i18n";
import { formatBytes } from "../lib/format";
import { useDocumentTitle } from "../lib/useDocumentTitle";

export function StoragePage() {
  useDocumentTitle(t("storage.title"));
  const storage = useStorageSummary();

  const columns: Column<WatchStorageUsage>[] = [
    {
      key: "watch",
      label: t("watches.colWatch"),
      header: t("watches.colWatch"),
      rowHeader: true,
      cell: (w) => (
        <div className="watch-cell">
          <Link to={`/watches/${w.watch_id}`} className="watch-link">
            {w.name || w.url}
          </Link>
          {w.name && w.name !== w.url ? <span className="truncate-url muted">{w.url}</span> : null}
        </div>
      ),
    },
    {
      key: "snapshots",
      label: t("watchDetail.snapshots"),
      header: t("watchDetail.snapshots"),
      className: "num",
      cell: (w) =>
        t("watchDetail.countWithBytes", {
          count: formatNumber(w.snapshots),
          bytes: formatBytes(w.snapshot_bytes),
        }),
    },
    {
      key: "changes",
      label: t("watchDetail.changes"),
      header: t("watchDetail.changes"),
      className: "num",
      cell: (w) =>
        t("watchDetail.countWithBytes", {
          count: formatNumber(w.changes),
          bytes: formatBytes(w.change_bytes),
        }),
    },
    {
      key: "deliveries",
      label: t("storage.colDeliveries"),
      header: t("storage.colDeliveries"),
      className: "num",
      cell: (w) => formatNumber(w.deliveries),
    },
    {
      key: "total",
      label: t("storage.colTotalSize"),
      header: t("storage.colTotalSize"),
      className: "num",
      cell: (w) => <span className="mono">{formatBytes(w.total_bytes)}</span>,
    },
  ];

  return (
    <>
      <PageHeader
        title={t("storage.title")}
        description={t("storage.description")}
        actions={
          <Link to="/settings" variant="button">
            {t("storage.retentionSettings")}
          </Link>
        }
      />

      {storage.isPending ? (
        <Skeleton rows={6} label={t("watchDetail.loadingStorage")} />
      ) : storage.isError ? (
        <ErrorState
          title={t("watchDetail.storageErrorTitle")}
          error={storage.error}
          onRetry={() => void storage.refetch()}
          retrying={storage.isFetching}
        />
      ) : (
        <div className="stack">
          <section className="card" aria-labelledby="storage-totals-h">
            <h2 id="storage-totals-h" className="section-title">
              {t("storage.totalsHeading")}
            </h2>
            <dl className="dl">
              <dt>{t("storage.totalContentStored")}</dt>
              <dd className="mono">{formatBytes(storage.data.total.total_bytes)}</dd>
              <dt>{t("watchDetail.snapshots")}</dt>
              <dd>
                {t("watchDetail.countWithBytes", {
                  count: formatNumber(storage.data.total.snapshots),
                  bytes: formatBytes(storage.data.total.snapshot_bytes),
                })}
              </dd>
              <dt>{t("watchDetail.changes")}</dt>
              <dd>
                {t("watchDetail.countWithBytes", {
                  count: formatNumber(storage.data.total.changes),
                  bytes: formatBytes(storage.data.total.change_bytes),
                })}
              </dd>
              <dt>{t("watchDetail.alertDeliveries")}</dt>
              <dd>{formatNumber(storage.data.total.deliveries)}</dd>
              {storage.data.database_bytes != null ? (
                <>
                  <dt>{t("storage.databaseSize")}</dt>
                  <dd className="mono">{formatBytes(storage.data.database_bytes)}</dd>
                </>
              ) : null}
            </dl>
          </section>

          <section className="stack-sm" aria-labelledby="top-watches-h">
            <h2 id="top-watches-h" className="section-title">
              {t("storage.largestHeading")}
            </h2>
            {storage.data.top_watches.length === 0 ? (
              <EmptyState
                title={t("storage.emptyTitle")}
                headingLevel={3}
                action={
                  <Link to="/watches/new" variant="button" className="btn-primary">
                    {t("storage.emptyAction")}
                  </Link>
                }
              >
                {t("storage.emptyBody")}
              </EmptyState>
            ) : (
              <Table
                caption={t("storage.tableCaption")}
                captionHidden
                columns={columns}
                rows={storage.data.top_watches}
                rowKey={(w) => w.watch_id}
              />
            )}
          </section>
        </div>
      )}
    </>
  );
}
