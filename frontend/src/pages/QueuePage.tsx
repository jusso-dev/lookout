import { useSearchParams } from "react-router";
import { Button } from "../components/Button";
import { EmptyState } from "../components/EmptyState";
import { ErrorState } from "../components/ErrorState";
import { Link } from "../components/Link";
import { PageHeader } from "../components/PageHeader";
import { Select } from "../components/Select";
import { Skeleton } from "../components/Skeleton";
import { ChangeTable } from "../features/changes/ChangeTable";
import { useChangeQueue } from "../features/changes/hooks";
import { t } from "../i18n";
import { useDocumentTitle } from "../lib/useDocumentTitle";

const FILTERS = [
  { value: "unreviewed", label: t("queue.filterUnreviewed") },
  { value: "reviewed", label: t("queue.filterReviewed") },
  { value: "all", label: t("queue.filterAll") },
] as const;

type Filter = (typeof FILTERS)[number]["value"];

function parseFilter(v: string | null): Filter {
  return v === "reviewed" || v === "all" ? v : "unreviewed";
}

/** Cross-watch review queue: the landing page for an operator. */
export function QueuePage() {
  useDocumentTitle(t("queue.title"));
  const [params, setParams] = useSearchParams();
  const filter = parseFilter(params.get("show"));
  const reviewed = filter === "all" ? undefined : filter === "reviewed";
  const queue = useChangeQueue(reviewed);
  const items = queue.data?.pages.flatMap((p) => p.items) ?? [];

  return (
    <>
      <PageHeader
        title={t("queue.title")}
        description={t("queue.description")}
        actions={
          <Select
            label={t("queue.showLabel")}
            className="select-compact"
            value={filter}
            options={FILTERS}
            onChange={(e) => {
              const next = parseFilter(e.target.value);
              setParams(next === "unreviewed" ? {} : { show: next });
            }}
          />
        }
      />
      {queue.isPending ? (
        <Skeleton rows={6} label={t("queue.loading")} />
      ) : queue.isError ? (
        <ErrorState
          title={t("queue.errorTitle")}
          error={queue.error}
          onRetry={() => void queue.refetch()}
          retrying={queue.isFetching}
        />
      ) : items.length === 0 ? (
        filter === "unreviewed" ? (
          <EmptyState
            title={t("queue.emptyTitle")}
            action={<Link to="/watches">{t("queue.emptyAction")}</Link>}
          >
            {t("queue.emptyBody")}
          </EmptyState>
        ) : (
          <EmptyState title={t("queue.emptyFilteredTitle")}>
            {t("queue.emptyFilteredBody")}
          </EmptyState>
        )
      ) : (
        <div className="stack">
          <ChangeTable caption={t("queue.title")} changes={items} showWatch />
          {queue.hasNextPage ? (
            <div>
              <Button
                size="sm"
                loading={queue.isFetchingNextPage}
                onClick={() => void queue.fetchNextPage()}
              >
                {t("queue.loadMore")}
              </Button>
            </div>
          ) : null}
        </div>
      )}
    </>
  );
}
