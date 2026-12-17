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
import { useTags } from "../features/tags/hooks";
import { TagBadge } from "../features/tags/TagBadge";
import { TagManagerDialog } from "../features/tags/TagManagerDialog";
import { useWatchList, WATCH_PAGE_SIZE } from "../features/watches/hooks";
import { formatNumber, plural, t } from "../i18n";
import { formatInterval } from "../lib/format";
import { useDocumentTitle } from "../lib/useDocumentTitle";
import { watchLabel } from "../lib/watchStatus";

const ALL_TAGS = "all";

function unreviewedCell(w: Watch) {
  const n = w.unreviewed_count;
  if (n === 0) return <span className="muted">{formatNumber(0)}</span>;
  return (
    <Badge tone="warning">
      {formatNumber(n)}
      <span className="visually-hidden"> {t("watches.unreviewedSr")}</span>
    </Badge>
  );
}

export function WatchesPage() {
  useDocumentTitle(t("watches.title"));
  const session = useContext(SessionContext);
  const [params, setParams] = useSearchParams();
  const offset = Math.max(0, Number(params.get("offset") ?? 0) || 0);
  const activeTag = params.get("tag") || null;
  const [manageTagsOpen, setManageTagsOpen] = useState(false);

  const list = useWatchList(offset, activeTag);
  const tagsQuery = useTags();
  const tags = tagsQuery.data?.items ?? [];
  const canEdit = session?.role !== "viewer";

  const columns: Column<Watch>[] = [
    {
      key: "name",
      label: t("watches.colWatch"),
      header: t("watches.colWatch"),
      rowHeader: true,
      cell: (w) => (
        <div className="watch-cell">
          <div className="row">
            <Link to={`/watches/${w.id}`} className="watch-link">
              {watchLabel(w)}
            </Link>
            {w.selector_warning ? (
              <Badge tone="warning" srPrefix={t("common.warningPrefix")}>
                {t("watches.selectorEmpty")}
              </Badge>
            ) : null}
          </div>
          {w.name ? <span className="truncate-url muted">{w.url}</span> : null}
          {w.tags.length > 0 ? (
            <div className="tag-list" aria-label={t("watches.tagsAria")}>
              {w.tags.map((tItem) => (
                <TagBadge key={tItem.id} tag={tItem} />
              ))}
            </div>
          ) : null}
        </div>
      ),
    },
    {
      key: "status",
      label: t("common.status"),
      header: t("common.status"),
      cell: (w) => <WatchStatusBadge watch={w} />,
    },
    {
      key: "interval",
      label: t("watches.colInterval"),
      header: t("watches.colInterval"),
      cell: (w) =>
        w.schedule.kind === "cron" && w.schedule.cron
          ? w.schedule.cron
          : formatInterval(w.interval_secs),
    },
    {
      key: "checked",
      label: t("watches.colLastChecked"),
      header: t("watches.colLastChecked"),
      cell: (w) => <Time value={w.last_checked_at} />,
    },
    {
      key: "changed",
      label: t("watches.colLastChange"),
      header: t("watches.colLastChange"),
      cell: (w) => <Time value={w.last_changed_at} empty={t("common.noneYet")} />,
    },
    {
      key: "unreviewed",
      label: t("watches.colUnreviewed"),
      header: t("watches.colUnreviewed"),
      className: "num",
      cell: (w) => unreviewedCell(w),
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
    { value: ALL_TAGS, label: t("watches.allTags") },
    ...tags.map((tag) => ({
      value: tag.id,
      label: t("watches.tagOption", { name: tag.name, count: formatNumber(tag.watch_count) }),
    })),
  ];

  return (
    <>
      <PageHeader
        title={t("watches.title")}
        description={
          list.data ? plural(total, "watches.countSingular", "watches.countPlural") : undefined
        }
        actions={
          <>
            {canEdit ? (
              <Button
                onClick={() => {
                  setManageTagsOpen(true);
                }}
              >
                {t("watches.manageTags")}
              </Button>
            ) : null}
            <Link to="/import-export" variant="button">
              {t("nav.importExport")}
            </Link>
            <Link to="/watches/new" variant="button" className="btn-primary">
              {t("watches.addWatch")}
            </Link>
          </>
        }
      />

      {tags.length > 0 || activeTag ? (
        <div className="filter-bar">
          <Select
            label={t("watches.filterByTag")}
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
        <Skeleton rows={6} label={t("watches.loading")} />
      ) : list.isError ? (
        <ErrorState
          title={t("watches.errorTitle")}
          error={list.error}
          onRetry={() => void list.refetch()}
          retrying={list.isFetching}
        />
      ) : list.data.items.length === 0 && offset === 0 ? (
        activeTag ? (
          <EmptyState
            title={t("watches.emptyTagTitle")}
            action={
              <Button
                onClick={() => {
                  updateParams(0, null);
                }}
              >
                {t("watches.showAllWatches")}
              </Button>
            }
          >
            {t("watches.emptyTagBody")}
          </EmptyState>
        ) : (
          <EmptyState
            title={t("watches.emptyTitle")}
            action={
              <Link to="/watches/new" variant="button" className="btn-primary">
                {t("watches.addFirstWatch")}
              </Link>
            }
          >
            {t("watches.emptyBody")}
          </EmptyState>
        )
      ) : (
        <div className="stack">
          <Table
            caption={t("watches.title")}
            captionHidden
            columns={columns}
            rows={list.data.items}
            rowKey={(w) => w.id}
          />
          {pages > 1 ? (
            <nav aria-label={t("watches.paginationAria")} className="row">
              <Button
                size="sm"
                disabled={offset === 0}
                onClick={() => {
                  updateParams(Math.max(0, offset - WATCH_PAGE_SIZE), activeTag);
                }}
              >
                {t("common.previous")}
              </Button>
              <span aria-live="polite">
                {t("watches.pageOf", { page: formatNumber(page), pages: formatNumber(pages) })}
              </span>
              <Button
                size="sm"
                disabled={offset + WATCH_PAGE_SIZE >= total}
                onClick={() => {
                  updateParams(offset + WATCH_PAGE_SIZE, activeTag);
                }}
              >
                {t("common.next")}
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
