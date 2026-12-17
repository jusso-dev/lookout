import { useSearchParams } from "react-router";
import { Button } from "../components/Button";
import { EmptyState } from "../components/EmptyState";
import { ErrorState } from "../components/ErrorState";
import { Link } from "../components/Link";
import { PageHeader } from "../components/PageHeader";
import { Select } from "../components/Select";
import { Skeleton } from "../components/Skeleton";
import { useToast } from "../components/toast-context";
import { ChangeTable } from "../features/changes/ChangeTable";
import { useChangeQueue } from "../features/changes/hooks";
import { useExportChangeHistory } from "../features/transfer/hooks";
import { useDocumentTitle } from "../lib/useDocumentTitle";

const FILTERS = [
  { value: "unreviewed", label: "Needs review" },
  { value: "reviewed", label: "Reviewed" },
  { value: "all", label: "All changes" },
] as const;

type Filter = (typeof FILTERS)[number]["value"];

function parseFilter(v: string | null): Filter {
  return v === "reviewed" || v === "all" ? v : "unreviewed";
}

/** Cross-watch review queue: the landing page for an operator. */
export function QueuePage() {
  useDocumentTitle("Review queue");
  const [params, setParams] = useSearchParams();
  const filter = parseFilter(params.get("show"));
  const reviewed = filter === "all" ? undefined : filter === "reviewed";
  const queue = useChangeQueue(reviewed);
  const exportHistory = useExportChangeHistory();
  const toast = useToast();
  const items = queue.data?.pages.flatMap((p) => p.items) ?? [];

  function triggerExport(format: "csv" | "json") {
    exportHistory.mutate(
      { format, reviewed },
      {
        onSuccess: (filename) => {
          toast.push({ tone: "success", message: `Change history downloaded (${filename}).` });
        },
        onError: (err) => {
          toast.push({
            tone: "error",
            message: `Could not export change history: ${err.message}`,
          });
        },
      },
    );
  }

  return (
    <>
      <PageHeader
        title="Review queue"
        description="Changes across all watches, newest first."
        actions={
          <div className="row">
            <Select
              label="Show"
              className="select-compact"
              value={filter}
              options={FILTERS}
              onChange={(e) => {
                const next = parseFilter(e.target.value);
                setParams(next === "unreviewed" ? {} : { show: next });
              }}
            />
            <Button
              size="sm"
              loading={exportHistory.isPending}
              onClick={() => {
                triggerExport("csv");
              }}
            >
              Export CSV
            </Button>
          </div>
        }
      />
      {queue.isPending ? (
        <Skeleton rows={6} label="Loading changes" />
      ) : queue.isError ? (
        <ErrorState
          title="Could not load changes"
          error={queue.error}
          onRetry={() => void queue.refetch()}
          retrying={queue.isFetching}
        />
      ) : items.length === 0 ? (
        filter === "unreviewed" ? (
          <EmptyState title="Nothing to review" action={<Link to="/watches">Go to watches</Link>}>
            Every detected change has been reviewed. New changes appear here as watches run.
          </EmptyState>
        ) : (
          <EmptyState title="No changes">No changes match this filter.</EmptyState>
        )
      ) : (
        <div className="stack">
          <ChangeTable caption="Review queue" changes={items} showWatch />
          {queue.hasNextPage ? (
            <div>
              <Button
                size="sm"
                loading={queue.isFetchingNextPage}
                onClick={() => void queue.fetchNextPage()}
              >
                Load more
              </Button>
            </div>
          ) : null}
        </div>
      )}
    </>
  );
}
