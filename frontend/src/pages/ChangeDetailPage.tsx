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
import { SelectorSuggestions } from "../features/changes/SelectorSuggestions";
import { useChange, useSetReviewed } from "../features/changes/hooks";
import { SignalList } from "../features/changes/SignalList";
import { SnapshotPreview } from "../features/changes/SnapshotPreview";
import { VisualDiffViewer } from "../features/changes/VisualDiffViewer";
import { DiffViewer } from "../features/diff/DiffViewer";
import { firstChangedLine } from "../features/diff/parse";
import { useSetBaseline, useUpdateWatch, useWatch } from "../features/watches/hooks";
import { t } from "../i18n";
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
  useDocumentTitle(t("changeDetail.title"));

  if (change.isPending) return <Skeleton rows={10} label={t("changeDetail.loading")} />;
  if (change.isError) {
    if (isApiError(change.error) && change.error.status === 404) return <NotFoundPage />;
    return (
      <ErrorState
        title={t("changeDetail.errorTitle")}
        error={change.error}
        onRetry={() => void change.refetch()}
        retrying={change.isFetching}
      />
    );
  }

  const c = change.data;
  const reviewed = Boolean(c.reviewed_at);
  const watchName = c.watch_name.trim() || c.watch_url || t("changeDetail.watchFallback");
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
            message: t("changeDetail.allowHostAdded", { host }),
          });
        },
        onError: (e) => {
          toast.push({
            tone: "error",
            message: t("changeDetail.allowHostFailed", { host, message: e.message }),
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
        back={
          <Link to={`/watches/${c.watch_id}`}>{t("changeDetail.backTo", { name: watchName })}</Link>
        }
        title={
          <>
            {t("changeDetail.title")} <Time value={c.created_at} />
          </>
        }
        description={
          <span className="row">
            <SeverityBadge severity={c.severity} />
            {reviewed ? (
              <Badge tone="neutral">{t("changeTable.reviewed")}</Badge>
            ) : (
              <Badge tone="warning">{t("changeTable.needsReview")}</Badge>
            )}
            {isCurrentBaseline ? (
              <Badge tone="info">{t("watchDetail.trustedBaselineBadge")}</Badge>
            ) : null}
          </span>
        }
        actions={
          <>
            {c.prev_id ? (
              <Link to={`/changes/${c.prev_id}`} variant="button">
                {t("changeDetail.older")}
              </Link>
            ) : null}
            {c.next_id ? (
              <Link to={`/changes/${c.next_id}`} variant="button">
                {t("changeDetail.newer")}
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
                        message: t("watchDetail.baselineSetToast"),
                      });
                    },
                    onError: (e) => {
                      toast.push({
                        tone: "error",
                        message: t("watchDetail.baselineSetFailed", { message: e.message }),
                      });
                    },
                  });
                }}
              >
                {isCurrentBaseline
                  ? t("watchDetail.trustedBaselineButton")
                  : t("watchDetail.setBaselineButton")}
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
                        message: reviewed
                          ? t("changeDetail.markedNotReviewed")
                          : t("changeDetail.markedReviewed"),
                      });
                    },
                    onError: (e) => {
                      toast.push({
                        tone: "error",
                        message: t("changeDetail.reviewUpdateFailed", { message: e.message }),
                      });
                    },
                  },
                );
              }}
            >
              {reviewed ? t("changeDetail.markNotReviewed") : t("changeDetail.markReviewed")}
            </Button>
          </>
        }
      />
      <div className="stack">
        <section className="card" aria-labelledby="meta-h">
          <h2 id="meta-h" className="visually-hidden">
            {t("changeDetail.metaHeading")}
          </h2>
          <dl className="dl">
            <dt>{t("changeDetail.detected")}</dt>
            <dd>
              <Time value={c.created_at} mode="absolute" />
            </dd>
            <dt>{t("changeDetail.previousSnapshot")}</dt>
            <dd>
              <Time value={c.from_fetched_at} mode="absolute" empty={t("common.unknown")} />
            </dd>
            <dt>{t("changeDetail.thisSnapshot")}</dt>
            <dd>
              <Time value={c.to_fetched_at} mode="absolute" empty={t("common.unknown")} />
            </dd>
            <dt>{t("changeDetail.reviewed")}</dt>
            <dd>
              <Time value={c.reviewed_at} mode="absolute" empty={t("common.notYet")} />
            </dd>
          </dl>
        </section>

        <section className="stack-sm" aria-labelledby="signals-h">
          <h2 id="signals-h" className="section-title">
            {t("changeDetail.signalsHeading")}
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

        <SelectorSuggestions
          watchId={c.watch_id}
          changeId={c.id}
          watch={watch.data}
          canEdit={canEdit}
        />

        <VisualDiffViewer change={c} />

        <section className="stack-sm" aria-labelledby="diff-h">
          <h2 id="diff-h" className="section-title">
            {t("changeDetail.diffHeading")}
          </h2>
          <DiffViewer diff={c.diff} label={t("changeDetail.diffLabel")} />
        </section>

        <SnapshotPreview change={c} />

        <DeliveryLog changeId={c.id} />
      </div>
    </>
  );
}
