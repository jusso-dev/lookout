import type { WatchStorageUsage } from "../api/types";
import { EmptyState } from "../components/EmptyState";
import { ErrorState } from "../components/ErrorState";
import { Link } from "../components/Link";
import { PageHeader } from "../components/PageHeader";
import { Skeleton } from "../components/Skeleton";
import { Table, type Column } from "../components/Table";
import { useStorageSummary } from "../features/retention/hooks";
import { formatBytes } from "../lib/format";
import { useDocumentTitle } from "../lib/useDocumentTitle";

export function StoragePage() {
  useDocumentTitle("Storage");
  const storage = useStorageSummary();

  const columns: Column<WatchStorageUsage>[] = [
    {
      key: "watch",
      label: "Watch",
      header: "Watch",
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
      label: "Snapshots",
      header: "Snapshots",
      className: "num",
      cell: (w) => `${w.snapshots.toLocaleString()} (${formatBytes(w.snapshot_bytes)})`,
    },
    {
      key: "changes",
      label: "Changes",
      header: "Changes",
      className: "num",
      cell: (w) => `${w.changes.toLocaleString()} (${formatBytes(w.change_bytes)})`,
    },
    {
      key: "deliveries",
      label: "Deliveries",
      header: "Deliveries",
      className: "num",
      cell: (w) => w.deliveries.toLocaleString(),
    },
    {
      key: "total",
      label: "Total size",
      header: "Total size",
      className: "num",
      cell: (w) => <span className="mono">{formatBytes(w.total_bytes)}</span>,
    },
  ];

  return (
    <>
      <PageHeader
        title="Storage"
        description="Snapshot, change, and database storage across this workspace."
        actions={
          <Link to="/settings" variant="button">
            Retention settings
          </Link>
        }
      />

      {storage.isPending ? (
        <Skeleton rows={6} label="Loading storage usage" />
      ) : storage.isError ? (
        <ErrorState
          title="Could not load storage usage"
          error={storage.error}
          onRetry={() => void storage.refetch()}
          retrying={storage.isFetching}
        />
      ) : (
        <div className="stack">
          <section className="card" aria-labelledby="storage-totals-h">
            <h2 id="storage-totals-h" className="section-title">
              Workspace totals
            </h2>
            <dl className="dl">
              <dt>Total content stored</dt>
              <dd className="mono">{formatBytes(storage.data.total.total_bytes)}</dd>
              <dt>Snapshots</dt>
              <dd>
                {storage.data.total.snapshots.toLocaleString()} (
                {formatBytes(storage.data.total.snapshot_bytes)})
              </dd>
              <dt>Changes</dt>
              <dd>
                {storage.data.total.changes.toLocaleString()} (
                {formatBytes(storage.data.total.change_bytes)})
              </dd>
              <dt>Alert deliveries</dt>
              <dd>{storage.data.total.deliveries.toLocaleString()}</dd>
              {storage.data.database_bytes !== null ? (
                <>
                  <dt>Database size on disk</dt>
                  <dd className="mono">{formatBytes(storage.data.database_bytes)}</dd>
                </>
              ) : null}
            </dl>
          </section>

          <section className="stack-sm" aria-labelledby="top-watches-h">
            <h2 id="top-watches-h" className="section-title">
              Largest watches
            </h2>
            {storage.data.top_watches.length === 0 ? (
              <EmptyState
                title="No stored watch data yet"
                headingLevel={3}
                action={
                  <Link to="/watches/new" variant="button" className="btn-primary">
                    Add a watch
                  </Link>
                }
              >
                Storage usage per watch appears here once watches have captured snapshots.
              </EmptyState>
            ) : (
              <Table
                caption="Largest watches by storage"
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
