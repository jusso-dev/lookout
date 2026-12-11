import { useSearchParams } from "react-router";
import type { Watch } from "../api/types";
import { Badge } from "../components/Badge";
import { Button } from "../components/Button";
import { EmptyState } from "../components/EmptyState";
import { ErrorState } from "../components/ErrorState";
import { Link } from "../components/Link";
import { PageHeader } from "../components/PageHeader";
import { Skeleton } from "../components/Skeleton";
import { Table, type Column } from "../components/Table";
import { Time } from "../components/Time";
import { WatchStatusBadge } from "../components/WatchStatusBadge";
import { useUnreviewedCounts, type UnreviewedCounts } from "../features/changes/hooks";
import { useWatchList, WATCH_PAGE_SIZE } from "../features/watches/hooks";
import { formatInterval } from "../lib/format";
import { useDocumentTitle } from "../lib/useDocumentTitle";
import { watchLabel } from "../lib/watchStatus";

function unreviewedCell(w: Watch, counts: UnreviewedCounts | undefined) {
  const n = w.unreviewed_count ?? counts?.byWatch.get(w.id);
  if (n === undefined) return <span className="muted">-</span>;
  if (n === 0) return <span className="muted">0</span>;
  const capped = w.unreviewed_count === undefined && counts?.capped;
  return (
    <Badge tone="warning">
      {n}
      {capped ? "+" : ""}
      <span className="visually-hidden"> unreviewed</span>
    </Badge>
  );
}

export function WatchesPage() {
  useDocumentTitle("Watches");
  const [params, setParams] = useSearchParams();
  const offset = Math.max(0, Number(params.get("offset") ?? 0) || 0);
  const list = useWatchList(offset);
  const counts = useUnreviewedCounts();

  const columns: Column<Watch>[] = [
    {
      key: "name",
      label: "Watch",
      header: "Watch",
      rowHeader: true,
      cell: (w) => (
        <div className="watch-cell">
          <Link to={`/watches/${w.id}`} className="watch-link">
            {watchLabel(w)}
          </Link>
          {w.name ? <span className="truncate-url muted">{w.url}</span> : null}
        </div>
      ),
    },
    {
      key: "status",
      label: "Status",
      header: "Status",
      cell: (w) => <WatchStatusBadge watch={w} />,
    },
    {
      key: "interval",
      label: "Interval",
      header: "Interval",
      cell: (w) => formatInterval(w.interval_secs),
    },
    {
      key: "checked",
      label: "Last checked",
      header: "Last checked",
      cell: (w) => <Time value={w.last_checked_at} />,
    },
    {
      key: "changed",
      label: "Last change",
      header: "Last change",
      cell: (w) => <Time value={w.last_changed_at} empty="None yet" />,
    },
    {
      key: "unreviewed",
      label: "Unreviewed",
      header: "Unreviewed",
      className: "num",
      cell: (w) => unreviewedCell(w, counts.data),
    },
  ];

  const total = list.data?.total ?? 0;
  const page = Math.floor(offset / WATCH_PAGE_SIZE) + 1;
  const pages = Math.max(1, Math.ceil(total / WATCH_PAGE_SIZE));

  function goTo(nextOffset: number) {
    setParams(nextOffset > 0 ? { offset: String(nextOffset) } : {});
  }

  return (
    <>
      <PageHeader
        title="Watches"
        description={list.data ? `${total} ${total === 1 ? "watch" : "watches"}` : undefined}
        actions={
          <Link to="/watches/new" variant="button" className="btn-primary">
            Add watch
          </Link>
        }
      />
      {list.isPending ? (
        <Skeleton rows={6} label="Loading watches" />
      ) : list.isError ? (
        <ErrorState
          title="Could not load watches"
          error={list.error}
          onRetry={() => void list.refetch()}
          retrying={list.isFetching}
        />
      ) : list.data.items.length === 0 && offset === 0 ? (
        <EmptyState
          title="No watches yet"
          action={
            <Link to="/watches/new" variant="button" className="btn-primary">
              Add your first watch
            </Link>
          }
        >
          A watch fetches a URL on a schedule and records every change. Add one for each page you
          want to monitor for defacement.
        </EmptyState>
      ) : (
        <div className="stack">
          <Table
            caption="Watches"
            captionHidden
            columns={columns}
            rows={list.data.items}
            rowKey={(w) => w.id}
          />
          {pages > 1 ? (
            <nav aria-label="Watches pagination" className="row">
              <Button
                size="sm"
                disabled={offset === 0}
                onClick={() => {
                  goTo(Math.max(0, offset - WATCH_PAGE_SIZE));
                }}
              >
                Previous
              </Button>
              <span aria-live="polite">
                Page {page} of {pages}
              </span>
              <Button
                size="sm"
                disabled={offset + WATCH_PAGE_SIZE >= total}
                onClick={() => {
                  goTo(offset + WATCH_PAGE_SIZE);
                }}
              >
                Next
              </Button>
            </nav>
          ) : null}
        </div>
      )}
    </>
  );
}
