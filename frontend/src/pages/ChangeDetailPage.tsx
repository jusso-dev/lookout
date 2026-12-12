import { useContext, useState } from "react";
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
import { SessionContext } from "../features/auth/session-context";
import { AddIgnoreSelector } from "../features/changes/AddIgnoreSelector";
import { AiPanel } from "../features/changes/AiPanel";
import { DeliveryLog } from "../features/changes/DeliveryLog";
import { useChange, useSetReviewed } from "../features/changes/hooks";
import { SignalList } from "../features/changes/SignalList";
import { SnapshotPreview } from "../features/changes/SnapshotPreview";
import { DiffViewer } from "../features/diff/DiffViewer";
import { firstChangedLine } from "../features/diff/parse";
import { useSetBaseline, useUpdateWatch, useWatch } from "../features/watches/hooks";
import { useDocumentTitle } from "../lib/useDocumentTitle";
import { NotFoundPage } from "./NotFoundPage";

export function ChangeDetailPage() {
  const { id = "" } = useParams();
  const change = useChange(id);
  const watchId = change.data?.watch_id ?? "";
  const watch = useWatch(watchId, Boolean(watchId));
  const setBaseline = useSetBaseline(watchId);
  const updateWatch = useUpdateWatch(watchId);
  const setReviewed = useSetReviewed();
  const session = useContext(SessionContext);
  const toast = useToast();
  const [allowingHost, setAllowingHost] = useState<string | null>(null);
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
  const watchName = c.watch_name.trim() || c.watch_url || "watch";
  const canEdit = session?.role !== "viewer";
  const isCurrentBaseline = Boolean(
    c.to_snapshot_id && watch.data?.baseline_snapshot_id === c.to_snapshot_id,
  );
  const allowlist = watch.data?.script_allowlist ?? [];

  function handleAllowHost(host: string) {
    if (!watch.data) return;
    const next = Array.from(new Set([...allowlist, host]));
    setAllowingHost(host);
    updateWatch.mutate(
      { script_allowlist: next },
      {
        onSuccess: () => {
          toast.push({
            tone: "success",
            message: `Added ${host} to this watch's script allowlist.`,
          });
        },
        onError: (e) => {
          toast.push({
            tone: "error",
            message: `Could not allow ${host}: ${e.message}`,
          });
        },
        onSettled: () => {
          setAllowingHost(null);
        },
      },
    );
  }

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
            {isCurrentBaseline ? <Badge tone="info">trusted baseline</Badge> : null}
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
            {c.to_snapshot_id && canEdit ? (
              <Button
                disabled={isCurrentBaseline}
                loading={setBaseline.isPending}
                onClick={() => {
                  const snapId = c.to_snapshot_id;
                  if (!snapId) return;
                  setBaseline.mutate(snapId, {
                    onSuccess: () => {
                      toast.push({
                        tone: "success",
                        message: "Snapshot set as trusted baseline.",
                      });
                    },
                    onError: (e) => {
                      toast.push({
                        tone: "error",
                        message: `Could not set trusted baseline: ${e.message}`,
                      });
                    },
                  });
                }}
              >
                {isCurrentBaseline ? "Trusted baseline" : "Set as trusted baseline"}
              </Button>
            ) : null}
            <AddIgnoreSelector watchId={c.watch_id} hint={firstChangedLine(c.diff)} />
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
          <SignalList
            signals={c.signals}
            allowlist={allowlist}
            canEditAllowlist={canEdit && Boolean(watch.data)}
            onAllowHost={handleAllowHost}
            allowingHost={allowingHost}
          />
        </section>

        <AiPanel change={c} />

        <section className="stack-sm" aria-labelledby="diff-h">
          <h2 id="diff-h" className="section-title">
            Diff
          </h2>
          <DiffViewer diff={c.diff} label="Text diff" />
        </section>

        <SnapshotPreview change={c} />

        <DeliveryLog changeId={c.id} />
      </div>
    </>
  );
}
