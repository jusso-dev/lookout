import { useContext, useState } from "react";
import { useNavigate, useParams } from "react-router";
import { isApiError } from "../api/client";
import type { Snapshot, Watch } from "../api/types";
import { Badge } from "../components/Badge";
import { Button } from "../components/Button";
import { ConfirmDialog } from "../components/ConfirmDialog";
import { EmptyState } from "../components/EmptyState";
import { ErrorState } from "../components/ErrorState";
import { ExternalLink, Link } from "../components/Link";
import { PageHeader } from "../components/PageHeader";
import { Skeleton } from "../components/Skeleton";
import { Switch } from "../components/Switch";
import { Time } from "../components/Time";
import { useToast } from "../components/toast-context";
import { WatchStatusBadge } from "../components/WatchStatusBadge";
import { SessionContext } from "../features/auth/session-context";
import { AI_DOCS_URL } from "../features/changes/AiPanel";
import { ChangeTable } from "../features/changes/ChangeTable";
import { useSetReviewed } from "../features/changes/hooks";
import { WatchChannels } from "../features/channels/WatchChannels";
import { TagBadge } from "../features/tags/TagBadge";
import { TagPicker } from "../features/tags/TagPicker";
import {
  RECENT_ERROR_LIMIT,
  useCheckNow,
  useClearBaseline,
  useDeleteWatch,
  useRecentErrors,
  useSetBaseline,
  useSetEnabled,
  useSetWatchTags,
  useUpdateWatch,
  useWatch,
  useWatchChanges,
  useWatchRetention,
  useWatchSnapshots,
  useWatchStorage,
} from "../features/watches/hooks";
import { formatNumber, plural, severityLabel, t } from "../i18n";
import { unreviewedFirst } from "../lib/changes";
import { formatBytes, formatInterval } from "../lib/format";
import { useDocumentTitle } from "../lib/useDocumentTitle";
import { watchLabel } from "../lib/watchStatus";
import { NotFoundPage } from "./NotFoundPage";

function SelectorList({ items }: { items: string[] }) {
  if (items.length === 0) return <span className="muted">{t("common.none")}</span>;
  return (
    <ul className="selector-list">
      {items.map((s) => (
        <li key={s}>
          <code>{s}</code>
        </li>
      ))}
    </ul>
  );
}

function scheduleSummary(watch: Watch): string {
  const s = watch.schedule;
  const parts: string[] = [];
  if (s.kind === "cron" && s.cron) {
    parts.push(t("watchDetail.cronSummary", { cron: s.cron }));
  } else {
    parts.push(formatInterval(watch.interval_secs));
  }
  if (s.timezone) parts.push(`(${s.timezone})`);
  if (s.active_hours) {
    parts.push(
      t("watchDetail.activeHoursSummary", {
        start: s.active_hours.start,
        end: s.active_hours.end,
      }),
    );
  }
  return parts.join(" ");
}

function FailingBanner({ watch }: { watch: Watch }) {
  if (watch.consecutive_failures === 0 || !watch.enabled) return null;
  return (
    <div className="banner banner-danger" role="status">
      <p>
        <strong>
          {plural(
            watch.consecutive_failures,
            "watchDetail.failingSingular",
            "watchDetail.failingPlural",
          )}
        </strong>
      </p>
      {watch.last_error ? (
        <p>
          {t("watchDetail.lastError")} <code>{watch.last_error}</code>
        </p>
      ) : null}
    </div>
  );
}

function SelectorWarningBanner({ watch }: { watch: Watch }) {
  if (!watch.selector_warning) return null;
  const count = watch.include_empty_checks;
  return (
    <div className="banner banner-warning" role="status">
      <p>
        <strong>{t("watchDetail.selectorWarningLead", { count: formatNumber(count) })}</strong>{" "}
        {t("watchDetail.selectorWarningBody")}{" "}
        <Link to={`/watches/${watch.id}/edit?tab=filters`}>{t("watchDetail.editFilters")}</Link>
      </p>
    </div>
  );
}

function RenderDegradedBanner({ watch }: { watch: Watch }) {
  if (watch.render_mode !== "browser" || !watch.last_render_fallback_reason) return null;
  return (
    <div className="banner banner-warning" role="status">
      <p>
        <strong>Browser unavailable, used plain fetch.</strong>{" "}
        <code>{watch.last_render_fallback_reason}</code>{" "}
        <Link to={`/watches/${watch.id}/edit?tab=visual`}>Visual settings</Link>
      </p>
    </div>
  );
}

function BaselineBanner({
  watch,
  snapshots,
  canEdit,
  onClear,
  clearing,
}: {
  watch: Watch;
  snapshots: Snapshot[];
  canEdit: boolean;
  onClear: () => void;
  clearing: boolean;
}) {
  if (!watch.baseline_snapshot_id) return null;
  const snap = snapshots.find((s) => s.id === watch.baseline_snapshot_id);
  return (
    <div className="banner banner-info row section-head" role="status">
      <div>
        <strong>{t("watchDetail.baselineActive")}</strong>{" "}
        {snap ? (
          <>
            {t("watchDetail.baselineComparingFrom")}{" "}
            <Time value={snap.fetched_at} mode="absolute" />.
          </>
        ) : (
          <>
            {t("watchDetail.baselineSnapshotId")}{" "}
            <code>{watch.baseline_snapshot_id.slice(0, 8)}</code>.
          </>
        )}
      </div>
      {canEdit ? (
        <Button size="sm" loading={clearing} onClick={onClear}>
          {t("watchDetail.clearBaseline")}
        </Button>
      ) : null}
    </div>
  );
}

function Settings({
  watch,
  canEdit,
  onToggleAi,
  aiPending,
}: {
  watch: Watch;
  canEdit: boolean;
  onToggleAi: (enabled: boolean) => void;
  aiPending: boolean;
}) {
  const overrides = Object.entries(watch.severity_overrides);
  const allowlist = watch.script_allowlist;
  const tags = watch.tags;
  return (
    <section className="card" aria-labelledby="settings-h">
      <h2 id="settings-h" className="section-title">
        {t("watchDetail.settingsHeading")}
      </h2>
      <dl className="dl">
        <dt>{t("watchDetail.url")}</dt>
        <dd className="truncate-url">
          <ExternalLink href={watch.url}>{watch.url}</ExternalLink>
        </dd>
        <dt>{t("common.status")}</dt>
        <dd>
          <WatchStatusBadge watch={watch} />
        </dd>
        <dt>{t("watchDetail.schedule")}</dt>
        <dd>{scheduleSummary(watch)}</dd>
        <dt>Render mode</dt>
        <dd>
          {watch.render_mode === "browser" ? (
            <span className="row">
              <span>
                Browser ({watch.viewport_width}×{watch.viewport_height}, {watch.wait_until},{" "}
                {watch.visual_threshold_pct}% threshold)
              </span>
              {watch.last_render_fallback_reason ? <Badge tone="warning">degraded</Badge> : null}
            </span>
          ) : (
            "Plain HTTP fetch"
          )}
        </dd>
        {watch.render_mode === "browser" ? (
          <>
            <dt>Mask selectors</dt>
            <dd>
              <SelectorList items={watch.mask_selectors} />
            </dd>
          </>
        ) : null}
        <dt>{t("watchDetail.tags")}</dt>
        <dd>
          {tags.length > 0 ? (
            <span className="tag-list">
              {tags.map((tag) => (
                <TagBadge key={tag.id} tag={tag} />
              ))}
            </span>
          ) : (
            <span className="muted">{t("common.none")}</span>
          )}
        </dd>
        <dt>{t("watches.colLastChecked")}</dt>
        <dd>
          <Time value={watch.last_checked_at} />
        </dd>
        <dt>{t("watchDetail.nextCheck")}</dt>
        <dd>
          {watch.enabled ? (
            <Time value={watch.next_check_at} empty={t("watchDetail.notScheduled")} />
          ) : (
            t("watchDetail.paused")
          )}
        </dd>
        <dt>{t("watches.colLastChange")}</dt>
        <dd>
          <Time value={watch.last_changed_at} empty={t("common.noneYet")} />
        </dd>
        <dt>{t("watchDetail.aiAnalysis")}</dt>
        <dd className="stack-sm">
          {canEdit ? (
            <Switch
              id="detail-ai-enabled"
              label={t("watchDetail.aiSwitchLabel")}
              checked={watch.ai_enabled}
              disabled={aiPending}
              onChange={onToggleAi}
            />
          ) : (
            <span>{watch.ai_enabled ? t("common.enabled") : t("common.off")}</span>
          )}
          <span className="muted">
            {t("watchDetail.aiDataNotice")}{" "}
            <ExternalLink href={AI_DOCS_URL}>{t("watchDetail.aiDataHandling")}</ExternalLink>
          </span>
        </dd>
        <dt>{t("watchDetail.allowedScriptHosts")}</dt>
        <dd>
          <SelectorList items={allowlist} />
        </dd>
        <dt>{t("watchDetail.severityOverrides")}</dt>
        <dd>
          {overrides.length === 0 ? (
            <span className="muted">{t("common.default")}</span>
          ) : (
            <ul className="selector-list">
              {overrides.map(([rule, sev]) => (
                <li key={rule}>
                  <code>{rule}</code>: {severityLabel(sev)}
                </li>
              ))}
            </ul>
          )}
        </dd>
        <dt>{t("watchDetail.includeSelectors")}</dt>
        <dd>
          <SelectorList items={watch.include_selectors} />
        </dd>
        <dt>{t("watchDetail.excludeSelectors")}</dt>
        <dd>
          <SelectorList items={watch.exclude_selectors} />
        </dd>
        <dt>{t("watchDetail.ignoreSelectors")}</dt>
        <dd>
          <SelectorList items={watch.ignore_selectors} />
        </dd>
        <dt>{t("watchDetail.created")}</dt>
        <dd>
          <Time value={watch.created_at} mode="absolute" />
        </dd>
      </dl>
    </section>
  );
}

function WatchTagsSection({ watch, canEdit }: { watch: Watch; canEdit: boolean }) {
  const currentIds = watch.tags.map((tag) => tag.id);
  const [draft, setDraft] = useState<string[] | null>(null);
  const setTags = useSetWatchTags(watch.id);
  const toast = useToast();
  const selected = draft ?? currentIds;
  const dirty =
    draft !== null &&
    (draft.length !== currentIds.length || draft.some((id) => !currentIds.includes(id)));

  if (!canEdit) return null;

  return (
    <section className="card stack-sm" aria-labelledby="watch-tags-h">
      <div className="row section-head">
        <h2 id="watch-tags-h" className="section-title">
          {t("watchDetail.tags")}
        </h2>
        <Button
          size="sm"
          variant="primary"
          disabled={!dirty}
          loading={setTags.isPending}
          onClick={() => {
            setTags.mutate(selected, {
              onSuccess: () => {
                setDraft(null);
                toast.push({ tone: "success", message: t("watchDetail.tagsSaved") });
              },
              onError: (e) => {
                toast.push({
                  tone: "error",
                  message: t("watchDetail.tagsSaveFailed", { message: e.message }),
                });
              },
            });
          }}
        >
          {t("watchDetail.saveTags")}
        </Button>
      </div>
      <TagPicker selectedIds={selected} onChange={setDraft} label={t("watchDetail.assignTags")} />
    </section>
  );
}

function RetentionAndStorage({ watchId }: { watchId: string }) {
  const retention = useWatchRetention(watchId);
  const storage = useWatchStorage(watchId);

  return (
    <section className="card stack-sm" aria-labelledby="retention-storage-h">
      <div className="row section-head">
        <h2 id="retention-storage-h" className="section-title">
          {t("watchDetail.retentionStorageHeading")}
        </h2>
        <Link to={`/watches/${watchId}/edit?tab=defacement`}>
          {t("watchDetail.overrideRetention")}
        </Link>
      </div>
      {retention.isPending ? (
        <Skeleton rows={2} label={t("watchDetail.loadingRetention")} />
      ) : retention.isError ? (
        <ErrorState
          title={t("watchDetail.retentionErrorTitle")}
          error={retention.error}
          onRetry={() => void retention.refetch()}
        />
      ) : (
        <p>{retention.data.summary}</p>
      )}
      {storage.isPending ? (
        <Skeleton rows={2} label={t("watchDetail.loadingStorage")} />
      ) : storage.isError ? (
        <ErrorState
          title={t("watchDetail.storageErrorTitle")}
          error={storage.error}
          onRetry={() => void storage.refetch()}
        />
      ) : (
        <dl className="dl">
          <dt>{t("watchDetail.totalStored")}</dt>
          <dd className="mono">{formatBytes(storage.data.total_bytes)}</dd>
          <dt>{t("watchDetail.snapshots")}</dt>
          <dd>
            {t("watchDetail.countWithBytes", {
              count: formatNumber(storage.data.snapshots),
              bytes: formatBytes(storage.data.snapshot_bytes),
            })}
          </dd>
          <dt>{t("watchDetail.changes")}</dt>
          <dd>
            {t("watchDetail.countWithBytes", {
              count: formatNumber(storage.data.changes),
              bytes: formatBytes(storage.data.change_bytes),
            })}
          </dd>
          <dt>{t("watchDetail.alertDeliveries")}</dt>
          <dd>{formatNumber(storage.data.deliveries)}</dd>
        </dl>
      )}
    </section>
  );
}

function RecentSnapshots({
  watch,
  snapshots,
  isPending,
  isError,
  error,
  onRetry,
  canEdit,
  onSetBaseline,
  settingId,
}: {
  watch: Watch;
  snapshots: Snapshot[];
  isPending: boolean;
  isError: boolean;
  error: unknown;
  onRetry: () => void;
  canEdit: boolean;
  onSetBaseline: (snapshotId: string) => void;
  settingId: string | null;
}) {
  const successful = snapshots.filter((s) => !s.error).slice(0, 5);
  return (
    <section className="card stack-sm" aria-labelledby="snapshots-h">
      <h2 id="snapshots-h" className="section-title">
        {t("watchDetail.recentSnapshotsHeading")}
      </h2>
      {isPending ? (
        <Skeleton rows={3} label={t("watchDetail.loadingSnapshots")} />
      ) : isError ? (
        <ErrorState title={t("watchDetail.snapshotsErrorTitle")} error={error} onRetry={onRetry} />
      ) : successful.length === 0 ? (
        <p className="muted">{t("watchDetail.noSnapshotsYet")}</p>
      ) : (
        <ul className="snapshot-list">
          {successful.map((snap) => {
            const isBaseline = watch.baseline_snapshot_id === snap.id;
            return (
              <li key={snap.id} className="row section-head snapshot-row">
                <span className="row">
                  <Time value={snap.fetched_at} mode="absolute" />
                  {snap.status_code ? (
                    <span className="mono">
                      {t("common.httpStatus", { code: snap.status_code })}
                    </span>
                  ) : null}
                  {isBaseline ? (
                    <Badge tone="info">{t("watchDetail.trustedBaselineBadge")}</Badge>
                  ) : null}
                </span>
                {canEdit ? (
                  <Button
                    size="sm"
                    disabled={isBaseline || Boolean(settingId)}
                    loading={settingId === snap.id}
                    onClick={() => {
                      onSetBaseline(snap.id);
                    }}
                  >
                    {isBaseline
                      ? t("watchDetail.trustedBaselineButton")
                      : t("watchDetail.setBaselineButton")}
                  </Button>
                ) : null}
              </li>
            );
          })}
        </ul>
      )}
    </section>
  );
}

function ChangeHistory({ watchId }: { watchId: string }) {
  const changes = useWatchChanges(watchId);
  const setReviewed = useSetReviewed();
  const toast = useToast();

  const items = changes.data?.pages.flatMap((p) => p.items) ?? [];
  const unreviewed = items.filter((c) => !c.reviewed_at);

  return (
    <section className="stack-sm" aria-labelledby="history-h">
      <div className="row section-head">
        <h2 id="history-h" className="section-title">
          {t("watchDetail.changeHistoryHeading")}
        </h2>
        {unreviewed.length > 0 ? (
          <Button
            size="sm"
            loading={setReviewed.isPending}
            onClick={() => {
              setReviewed.mutate(
                { ids: unreviewed.map((c) => c.id), reviewed: true },
                {
                  onSuccess: () => {
                    toast.push({
                      tone: "success",
                      message: plural(
                        unreviewed.length,
                        "watchDetail.markedReviewedSingular",
                        "watchDetail.markedReviewedPlural",
                      ),
                    });
                  },
                  onError: (e) => {
                    toast.push({
                      tone: "error",
                      message: t("watchDetail.markAllFailed", { message: e.message }),
                    });
                  },
                },
              );
            }}
          >
            {changes.hasNextPage
              ? t("watchDetail.markAllReviewedLoaded", { count: formatNumber(unreviewed.length) })
              : t("watchDetail.markAllReviewed", { count: formatNumber(unreviewed.length) })}
          </Button>
        ) : null}
      </div>
      {changes.isPending ? (
        <Skeleton rows={4} label={t("queue.loading")} />
      ) : changes.isError ? (
        <ErrorState
          title={t("queue.errorTitle")}
          error={changes.error}
          onRetry={() => void changes.refetch()}
          retrying={changes.isFetching}
        />
      ) : items.length === 0 ? (
        <EmptyState title={t("watchDetail.noChangesYetTitle")} headingLevel={3}>
          {t("watchDetail.noChangesYetBody")}
        </EmptyState>
      ) : (
        <>
          <ChangeTable
            caption={t("watchDetail.changeHistoryHeading")}
            changes={unreviewedFirst(items)}
          />
          {changes.hasNextPage ? (
            <div>
              <Button
                size="sm"
                loading={changes.isFetchingNextPage}
                onClick={() => void changes.fetchNextPage()}
              >
                {t("watchDetail.loadOlderChanges")}
              </Button>
            </div>
          ) : null}
        </>
      )}
    </section>
  );
}

function RecentErrors({ watchId }: { watchId: string }) {
  const errors = useRecentErrors(watchId);
  return (
    <section className="stack-sm" aria-labelledby="errors-h">
      <h2 id="errors-h" className="section-title">
        {t("watchDetail.recentErrorsHeading")}
      </h2>
      {errors.isPending ? (
        <Skeleton rows={2} label={t("watchDetail.loadingErrors")} />
      ) : errors.isError ? (
        <ErrorState
          title={t("watchDetail.errorsErrorTitle")}
          error={errors.error}
          onRetry={() => void errors.refetch()}
          retrying={errors.isFetching}
        />
      ) : errors.data.length === 0 ? (
        <p className="muted">{t("watchDetail.noRecentErrors")}</p>
      ) : (
        <>
          <p className="muted">
            {t("watchDetail.recentErrorsLimit", { limit: formatNumber(RECENT_ERROR_LIMIT) })}
          </p>
          <ul className="error-list">
            {errors.data.map((s) => (
              <li key={s.id}>
                <Time value={s.fetched_at} />
                {s.status_code ? (
                  <span className="mono"> {t("common.httpStatus", { code: s.status_code })}</span>
                ) : null}
                <div>
                  <code>{s.error}</code>
                </div>
              </li>
            ))}
          </ul>
        </>
      )}
    </section>
  );
}

export function WatchDetailPage() {
  const { id = "" } = useParams();
  const navigate = useNavigate();
  const toast = useToast();
  const session = useContext(SessionContext);
  const watch = useWatch(id);
  const snapshotsQuery = useWatchSnapshots(id);
  const setEnabled = useSetEnabled(id);
  const updateWatch = useUpdateWatch(id);
  const setBaseline = useSetBaseline(id);
  const clearBaseline = useClearBaseline(id);
  const checkNow = useCheckNow(id);
  const del = useDeleteWatch(id);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [settingBaselineId, setSettingBaselineId] = useState<string | null>(null);
  useDocumentTitle(watch.data ? watchLabel(watch.data) : t("watchDetail.titleFallback"));

  if (watch.isPending) return <Skeleton rows={8} label={t("watchDetail.loading")} />;
  if (watch.isError) {
    if (isApiError(watch.error) && watch.error.status === 404) return <NotFoundPage />;
    return (
      <ErrorState
        title={t("watchDetail.errorTitle")}
        error={watch.error}
        onRetry={() => void watch.refetch()}
        retrying={watch.isFetching}
      />
    );
  }

  const w = watch.data;
  const label = watchLabel(w);
  const canEdit = session?.role !== "viewer";
  const allSnapshots = snapshotsQuery.data?.items ?? [];

  return (
    <>
      <PageHeader
        back={<Link to="/watches">{t("watchDetail.allWatches")}</Link>}
        title={label}
        description={w.name ? <span className="truncate-url">{w.url}</span> : undefined}
        actions={
          <>
            <Button
              loading={checkNow.isPending}
              disabled={!w.enabled}
              title={w.enabled ? undefined : t("watchDetail.resumeToCheck")}
              onClick={() => {
                checkNow.mutate(undefined, {
                  onSuccess: () => {
                    toast.push({ tone: "success", message: t("watchDetail.checkQueued") });
                  },
                  onError: (e) => {
                    toast.push({
                      tone: "error",
                      message: t("watchDetail.checkQueueFailed", { message: e.message }),
                    });
                  },
                });
              }}
            >
              {t("watchDetail.checkNow")}
            </Button>
            <Button
              loading={setEnabled.isPending}
              onClick={() => {
                const next = !w.enabled;
                setEnabled.mutate(next, {
                  onSuccess: () => {
                    toast.push({
                      tone: "success",
                      message: next ? t("watchDetail.watchResumed") : t("watchDetail.watchPaused"),
                    });
                  },
                  onError: (e) => {
                    toast.push({
                      tone: "error",
                      message: next
                        ? t("watchDetail.resumeFailed", { message: e.message })
                        : t("watchDetail.pauseFailed", { message: e.message }),
                    });
                  },
                });
              }}
            >
              {w.enabled ? t("watchDetail.pause") : t("watchDetail.resume")}
            </Button>
            <Link to={`/watches/${id}/edit`} variant="button">
              {t("common.edit")}
            </Link>
            <Button
              variant="danger"
              onClick={() => {
                setConfirmDelete(true);
              }}
            >
              {t("common.delete")}
            </Button>
          </>
        }
      />
      <div className="stack">
        <FailingBanner watch={w} />
        <RenderDegradedBanner watch={w} />
        <SelectorWarningBanner watch={w} />
        <BaselineBanner
          watch={w}
          snapshots={allSnapshots}
          canEdit={canEdit}
          clearing={clearBaseline.isPending}
          onClear={() => {
            clearBaseline.mutate(undefined, {
              onSuccess: () => {
                toast.push({ tone: "success", message: t("watchDetail.baselineCleared") });
              },
              onError: (e) => {
                toast.push({
                  tone: "error",
                  message: t("watchDetail.baselineClearFailed", { message: e.message }),
                });
              },
            });
          }}
        />
        <Settings
          watch={w}
          canEdit={canEdit}
          aiPending={updateWatch.isPending}
          onToggleAi={(ai_enabled) => {
            updateWatch.mutate(
              { ai_enabled },
              {
                onSuccess: () => {
                  toast.push({
                    tone: "success",
                    message: ai_enabled
                      ? t("watchDetail.aiEnabledToast")
                      : t("watchDetail.aiDisabledToast"),
                  });
                },
                onError: (e) => {
                  toast.push({
                    tone: "error",
                    message: t("watchDetail.aiUpdateFailed", { message: e.message }),
                  });
                },
              },
            );
          }}
        />
        <WatchTagsSection watch={w} canEdit={canEdit} />
        <ChangeHistory watchId={id} />
        <RecentSnapshots
          watch={w}
          snapshots={allSnapshots}
          isPending={snapshotsQuery.isPending}
          isError={snapshotsQuery.isError}
          error={snapshotsQuery.error}
          onRetry={() => void snapshotsQuery.refetch()}
          canEdit={canEdit}
          settingId={settingBaselineId}
          onSetBaseline={(snapshotId) => {
            setSettingBaselineId(snapshotId);
            setBaseline.mutate(snapshotId, {
              onSuccess: () => {
                toast.push({ tone: "success", message: t("watchDetail.baselineSetToast") });
              },
              onError: (e) => {
                toast.push({
                  tone: "error",
                  message: t("watchDetail.baselineSetFailed", { message: e.message }),
                });
              },
              onSettled: () => {
                setSettingBaselineId(null);
              },
            });
          }}
        />
        <RetentionAndStorage watchId={id} />
        <WatchChannels watchId={id} />
        <RecentErrors watchId={id} />
      </div>
      <ConfirmDialog
        open={confirmDelete}
        destructive
        title={t("watchDetail.deleteTitle", { label })}
        description={<p>{t("watchDetail.deleteDescription")}</p>}
        confirmLabel={t("watchDetail.deleteConfirm")}
        pending={del.isPending}
        onCancel={() => {
          setConfirmDelete(false);
        }}
        onConfirm={() => {
          del.mutate(undefined, {
            onSuccess: () => {
              setConfirmDelete(false);
              toast.push({ tone: "success", message: t("watchDetail.deletedToast", { label }) });
              void navigate("/watches");
            },
            onError: (e) => {
              setConfirmDelete(false);
              toast.push({
                tone: "error",
                message: t("watchDetail.deleteFailed", { message: e.message }),
              });
            },
          });
        }}
      />
    </>
  );
}
