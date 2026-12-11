import { useParams } from "react-router";
import { isApiError } from "../api/client";
import { Badge } from "../components/Badge";
import { Button } from "../components/Button";
import { ErrorState } from "../components/ErrorState";
import { Link } from "../components/Link";
import { PageHeader } from "../components/PageHeader";
import { SeverityBadge } from "../components/SeverityBadge";
import { Skeleton } from "../components/Skeleton";
import { Time } from "../components/Time";
import { useToast } from "../components/toast-context";
import { useConfig } from "../config";
import { DiffViewer } from "../features/diff/DiffViewer";
import { useChange, useSetReviewed } from "../features/changes/hooks";
import { SignalList } from "../features/changes/SignalList";
import { useDocumentTitle } from "../lib/useDocumentTitle";
import { NotFoundPage } from "./NotFoundPage";

export function ChangeDetailPage() {
  const { id = "" } = useParams();
  const change = useChange(id);
  const setReviewed = useSetReviewed();
  const toast = useToast();
  const config = useConfig();
  useDocumentTitle("Change");

  if (change.isPending) return <Skeleton rows={10} label="Loading change" />;
  if (change.isError) {
    if (isApiError(change.error) && change.error.status === 404) return <NotFoundPage />;
    return (
      <ErrorState
        title="Could not load this change"
        error={change.error}
        onRetry={() => void change.refetch()}
        retrying={change.isFetching}
      />
    );
  }

  const c = change.data;
  const reviewed = Boolean(c.reviewed_at);
  const watchName = c.watch_name ?? c.watch_url ?? "watch";
  const showAi = config.aiEnabled && (c.ai_summary || c.ai_verdict);

  return (
    <>
      <PageHeader
        back={<Link to={`/watches/${c.watch_id}`}>Back to {watchName}</Link>}
        title={
          <>
            Change <Time value={c.created_at} />
          </>
        }
        description={
          <span className="row">
            <SeverityBadge severity={c.severity} />
            {reviewed ? (
              <Badge tone="neutral">reviewed</Badge>
            ) : (
              <Badge tone="warning">needs review</Badge>
            )}
          </span>
        }
        actions={
          <>
            {c.prev_id ? (
              <Link to={`/changes/${c.prev_id}`} variant="button">
                Older
              </Link>
            ) : null}
            {c.next_id ? (
              <Link to={`/changes/${c.next_id}`} variant="button">
                Newer
              </Link>
            ) : null}
            <Button
              variant={reviewed ? "secondary" : "primary"}
              loading={setReviewed.isPending}
              onClick={() => {
                setReviewed.mutate(
                  { ids: [c.id], reviewed: !reviewed },
                  {
                    onSuccess: () => {
                      toast.push({
                        tone: "success",
                        message: reviewed ? "Marked as not reviewed." : "Marked as reviewed.",
                      });
                    },
                    onError: (e) => {
                      toast.push({
                        tone: "error",
                        message: `Could not update review state: ${e.message}`,
                      });
                    },
                  },
                );
              }}
            >
              {reviewed ? "Mark not reviewed" : "Mark reviewed"}
            </Button>
          </>
        }
      />
      <div className="stack">
        <section className="card" aria-labelledby="meta-h">
          <h2 id="meta-h" className="visually-hidden">
            Change details
          </h2>
          <dl className="dl">
            <dt>Detected</dt>
            <dd>
              <Time value={c.created_at} mode="absolute" />
            </dd>
            <dt>Previous snapshot</dt>
            <dd>
              <Time value={c.from_fetched_at} mode="absolute" empty="Unknown" />
            </dd>
            <dt>This snapshot</dt>
            <dd>
              <Time value={c.to_fetched_at} mode="absolute" empty="Unknown" />
            </dd>
            <dt>Reviewed</dt>
            <dd>
              <Time value={c.reviewed_at} mode="absolute" empty="Not yet" />
            </dd>
          </dl>
        </section>

        <section className="stack-sm" aria-labelledby="signals-h">
          <h2 id="signals-h" className="section-title">
            Signals
          </h2>
          <SignalList signals={c.signals} />
        </section>

        {showAi ? (
          <section className="card stack-sm" aria-labelledby="ai-h">
            <h2 id="ai-h" className="section-title">
              AI analysis <span className="muted">(advisory)</span>
            </h2>
            {c.ai_verdict ? (
              <p>
                Verdict: <strong>{c.ai_verdict}</strong>
              </p>
            ) : null}
            {c.ai_summary ? <p className="ai-summary">{c.ai_summary}</p> : null}
          </section>
        ) : null}

        <section className="stack-sm" aria-labelledby="diff-h">
          <h2 id="diff-h" className="section-title">
            Diff
          </h2>
          <DiffViewer diff={c.diff} label="Text diff" />
        </section>
      </div>
    </>
  );
}
