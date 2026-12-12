import { useContext, useState } from "react";
import { useSearchParams } from "react-router";
import type { Watch } from "../api/types";
import { Badge } from "../components/Badge";
import { Button } from "../components/Button";
import { EmptyState } from "../components/EmptyState";
import { ErrorState } from "../components/ErrorState";
import { Link } from "../components/Link";
import { PageHeader } from "../components/PageHeader";
import { Select } from "../components/Select";
import { Skeleton } from "../components/Skeleton";
import { Table, type Column } from "../components/Table";
import { Time } from "../components/Time";
import { WatchStatusBadge } from "../components/WatchStatusBadge";
import { SessionContext } from "../features/auth/session-context";
import { useUnreviewedCounts, type UnreviewedCounts } from "../features/changes/hooks";
import { useTags } from "../features/tags/hooks";
import { TagBadge } from "../features/tags/TagBadge";
import { TagManagerDialog } from "../features/tags/TagManagerDialog";
import { useWatchList, WATCH_PAGE_SIZE } from "../features/watches/hooks";
import { formatInterval } from "../lib/format";
import { useDocumentTitle } from "../lib/useDocumentTitle";
import { watchLabel } from "../lib/watchStatus";

const ALL_TAGS = "all";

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
  const session = useContext(SessionContext);
  const [params, setParams] = useSearchParams();
  const offset = Math.max(0, Number(params.get("offset") ?? 0) || 0);
  const activeTag = params.get("tag") || null;
  const [manageTagsOpen, setManageTagsOpen] = useState(false);

  const list = useWatchList(offset, activeTag);
  const counts = useUnreviewedCounts();
  const tagsQuery = useTags();
  const tags = tagsQuery.data?.items ?? [];
  const canEdit = session?.role !== "viewer";

  const columns: Column<Watch>[] = [
    {
      key: "name",
      label: "Watch",
      header: "Watch",
      rowHeader: true,
      cell: (w) => (
        <div className="watch-cell">
          <div className="row">
            <Link to={`/watches/${w.id}`} className="watch-link">
              {watchLabel(w)}
            </Link>
            {w.selector_warning ? (
              <Badge tone="warning" srPrefix="Warning:">
                selector empty
              </Badge>
            ) : null}
          </div>
          {w.name ? <span className="truncate-url muted">{w.url}</span> : null}
          {w.tags && w.tags.length > 0 ? (
            <div className="tag-list" aria-label="Tags">
              {w.tags.map((t) => (
                <TagBadge key={t.id} tag={t} />
              ))}
            </div>
          ) : null}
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
      cell: (w) =>
        w.schedule?.kind === "cron" && w.schedule.cron
          ? w.schedule.cron
          : formatInterval(w.interval_secs),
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

  function updateParams(nextOffset: number, nextTag: string | null) {
    const next: Record<string, string> = {};
    if (nextOffset > 0) next.offset = String(nextOffset);
    if (nextTag) next.tag = nextTag;
    setParams(next);
  }

  const tagOptions = [
    { value: ALL_TAGS, label: "All tags" },
    ...tags.map((t) => ({ value: t.id, label: `${t.name} (${t.watch_count})` })),
  ];

  return (
    <>
      <PageHeader
        title="Watches"
        description={list.data ? `${total} ${total === 1 ? "watch" : "watches"}` : undefined}
        actions={
          <>
            {canEdit ? (
              <Button
                onClick={() => {
                  setManageTagsOpen(true);
                }}
              >
                Manage tags
              </Button>
            ) : null}
            <Link to="/import-export" variant="button">
              Import / Export
            </Link>
            <Link to="/watches/new" variant="button" className="btn-primary">
              Add watch
            </Link>
          </>
        }
      />

      {tags.length > 0 || activeTag ? (
        <div className="filter-bar">
          <Select
            label="Filter by tag"
            value={activeTag ?? ALL_TAGS}
            options={tagOptions}
            onChange={(e) => {
              const v = e.target.value;
              updateParams(0, v === ALL_TAGS ? null : v);
            }}
          />
        </div>
      ) : null}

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
        activeTag ? (
          <EmptyState
            title="No watches with this tag"
            action={
              <Button
                onClick={() => {
                  updateParams(0, null);
                }}
              >
                Show all watches
              </Button>
            }
          >
            No watches are tagged with the selected tag.
          </EmptyState>
        ) : (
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
        )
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
                  updateParams(Math.max(0, offset - WATCH_PAGE_SIZE), activeTag);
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
                  updateParams(offset + WATCH_PAGE_SIZE, activeTag);
                }}
              >
                Next
              </Button>
            </nav>
          ) : null}
        </div>
      )}

      <TagManagerDialog
        open={manageTagsOpen}
        onClose={() => {
          setManageTagsOpen(false);
        }}
      />
    </>
  );
}
