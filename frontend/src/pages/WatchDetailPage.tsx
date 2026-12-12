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
import { unreviewedFirst } from "../lib/changes";
import { formatBytes, formatInterval } from "../lib/format";
import { useDocumentTitle } from "../lib/useDocumentTitle";
import { watchLabel } from "../lib/watchStatus";
import { NotFoundPage } from "./NotFoundPage";

function SelectorList({ items }: { items: string[] }) {
  if (items.length === 0) return <span className="muted">None</span>;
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
  if (s?.kind === "cron" && s.cron) {
    parts.push(`Cron: ${s.cron}`);
  } else {
    parts.push(formatInterval(watch.interval_secs));
  }
  if (s?.timezone) parts.push(`(${s.timezone})`);
  if (s?.active_hours) {
    parts.push(`active ${s.active_hours.start}–${s.active_hours.end}`);
  }
  return parts.join(" ");
}

function FailingBanner({ watch }: { watch: Watch }) {
  if (watch.consecutive_failures === 0 || !watch.enabled) return null;
  return (
    <div className="banner banner-danger" role="status">
      <p>
        <strong>
          This watch is failing. {watch.consecutive_failures}{" "}
          {watch.consecutive_failures === 1 ? "check has" : "checks have"} failed in a row.
        </strong>
      </p>
      {watch.last_error ? (
        <p>
          Last error: <code>{watch.last_error}</code>
        </p>
      ) : null}
    </div>
  );
}

function SelectorWarningBanner({ watch }: { watch: Watch }) {
  if (!watch.selector_warning) return null;
  const count = watch.include_empty_checks ?? 3;
  return (
    <div className="banner banner-warning" role="status">
      <p>
        <strong>Include selectors matched nothing for {count} checks in a row.</strong> The page
        structure may have changed.{" "}
        <Link to={`/watches/${watch.id}/edit?tab=filters`}>Edit filters</Link>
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
        <strong>Trusted baseline active.</strong>{" "}
        {snap ? (
          <>
            Comparing against snapshot from <Time value={snap.fetched_at} mode="absolute" />.
          </>
        ) : (
          <>
            Snapshot <code>{watch.baseline_snapshot_id.slice(0, 8)}</code>.
          </>
        )}
      </div>
      {canEdit ? (
        <Button size="sm" loading={clearing} onClick={onClear}>
          Clear baseline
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
  const overrides = Object.entries(watch.severity_overrides ?? {});
  const allowlist = watch.script_allowlist ?? [];
  const tags = watch.tags ?? [];
  return (
    <section className="card" aria-labelledby="settings-h">
      <h2 id="settings-h" className="section-title">
        Settings
      </h2>
      <dl className="dl">
        <dt>URL</dt>
        <dd className="truncate-url">
          <ExternalLink href={watch.url}>{watch.url}</ExternalLink>
        </dd>
        <dt>Status</dt>
        <dd>
          <WatchStatusBadge watch={watch} />
        </dd>
        <dt>Schedule</dt>
        <dd>{scheduleSummary(watch)}</dd>
        <dt>Tags</dt>
        <dd>
          {tags.length > 0 ? (
            <span className="tag-list">
              {tags.map((t) => (
                <TagBadge key={t.id} tag={t} />
              ))}
            </span>
          ) : (
            <span className="muted">None</span>
          )}
        </dd>
        <dt>Last checked</dt>
        <dd>
          <Time value={watch.last_checked_at} />
        </dd>
        <dt>Next check</dt>
        <dd>
          {watch.enabled ? <Time value={watch.next_check_at} empty="Not scheduled" /> : "Paused"}
        </dd>
        <dt>Last change</dt>
        <dd>
          <Time value={watch.last_changed_at} empty="None yet" />
        </dd>
        <dt>AI analysis</dt>
        <dd className="stack-sm">
          {canEdit ? (
            <Switch
              id="detail-ai-enabled"
              label="AI analysis for this watch"
              checked={Boolean(watch.ai_enabled)}
              disabled={aiPending}
              onChange={onToggleAi}
            />
          ) : (
            <span>{watch.ai_enabled ? "Enabled" : "Off"}</span>
          )}
          <span className="muted">
            Sends only URL without query string, heuristic signals, and redacted diff.{" "}
            <ExternalLink href={AI_DOCS_URL}>AI data handling</ExternalLink>
          </span>
        </dd>
        <dt>Allowed script hosts</dt>
        <dd>
          <SelectorList items={allowlist} />
        </dd>
        <dt>Severity overrides</dt>
        <dd>
          {overrides.length === 0 ? (
            <span className="muted">Default</span>
          ) : (
            <ul className="selector-list">
              {overrides.map(([rule, sev]) => (
                <li key={rule}>
                  <code>{rule}</code>: {sev}
                </li>
              ))}
            </ul>
          )}
        </dd>
        <dt>Include selectors</dt>
        <dd>
          <SelectorList items={watch.include_selectors} />
        </dd>
        <dt>Exclude selectors</dt>
        <dd>
          <SelectorList items={watch.exclude_selectors} />
        </dd>
        <dt>Ignore selectors</dt>
        <dd>
          <SelectorList items={watch.ignore_selectors} />
        </dd>
        <dt>Created</dt>
        <dd>
          <Time value={watch.created_at} mode="absolute" />
        </dd>
      </dl>
    </section>
  );
}

function WatchTagsSection({ watch, canEdit }: { watch: Watch; canEdit: boolean }) {
  const currentIds = (watch.tags ?? []).map((t) => t.id);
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
          Tags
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
                toast.push({ tone: "success", message: "Watch tags saved." });
              },
              onError: (e) => {
                toast.push({ tone: "error", message: `Could not save tags: ${e.message}` });
              },
            });
          }}
        >
          Save tags
        </Button>
      </div>
      <TagPicker selectedIds={selected} onChange={setDraft} label="Assign tags" />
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
          Retention &amp; storage
        </h2>
        <Link to={`/watches/${watchId}/edit?tab=defacement`}>Override retention</Link>
      </div>
      {retention.isPending ? (
        <Skeleton rows={2} label="Loading retention policy" />
      ) : retention.isError ? (
        <ErrorState
          title="Could not load retention policy"
          error={retention.error}
          onRetry={() => void retention.refetch()}
        />
      ) : (
        <p>{retention.data.summary}</p>
      )}
      {storage.isPending ? (
        <Skeleton rows={2} label="Loading storage usage" />
      ) : storage.isError ? (
        <ErrorState
          title="Could not load storage usage"
          error={storage.error}
          onRetry={() => void storage.refetch()}
        />
      ) : (
        <dl className="dl">
          <dt>Total stored</dt>
          <dd className="mono">{formatBytes(storage.data.total_bytes)}</dd>
          <dt>Snapshots</dt>
          <dd>
            {storage.data.snapshots.toLocaleString()} ({formatBytes(storage.data.snapshot_bytes)})
          </dd>
          <dt>Changes</dt>
          <dd>
            {storage.data.changes.toLocaleString()} ({formatBytes(storage.data.change_bytes)})
          </dd>
          <dt>Alert deliveries</dt>
          <dd>{storage.data.deliveries.toLocaleString()}</dd>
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
        Recent snapshots
      </h2>
      {isPending ? (
        <Skeleton rows={3} label="Loading snapshots" />
      ) : isError ? (
        <ErrorState title="Could not load snapshots" error={error} onRetry={onRetry} />
      ) : successful.length === 0 ? (
        <p className="muted">No successful snapshots captured yet.</p>
      ) : (
        <ul className="snapshot-list">
          {successful.map((snap) => {
            const isBaseline = watch.baseline_snapshot_id === snap.id;
            return (
              <li key={snap.id} className="row section-head snapshot-row">
                <span className="row">
                  <Time value={snap.fetched_at} mode="absolute" />
                  {snap.status_code ? <span className="mono">HTTP {snap.status_code}</span> : null}
                  {isBaseline ? <Badge tone="info">trusted baseline</Badge> : null}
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
                    {isBaseline ? "Trusted baseline" : "Set as trusted baseline"}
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
          Change history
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
                      message: `Marked ${unreviewed.length} ${unreviewed.length === 1 ? "change" : "changes"} reviewed.`,
                    });
                  },
                  onError: (e) => {
                    toast.push({
                      tone: "error",
                      message: `Could not mark all reviewed: ${e.message}`,
                    });
                  },
                },
              );
            }}
          >
            Mark all reviewed ({unreviewed.length}
            {changes.hasNextPage ? " loaded" : ""})
          </Button>
        ) : null}
      </div>
      {changes.isPending ? (
        <Skeleton rows={4} label="Loading changes" />
      ) : changes.isError ? (
        <ErrorState
          title="Could not load changes"
          error={changes.error}
          onRetry={() => void changes.refetch()}
          retrying={changes.isFetching}
        />
      ) : items.length === 0 ? (
        <EmptyState title="No changes yet" headingLevel={3}>
          The first successful check stores a baseline. Changes appear here when later checks find
          different content.
        </EmptyState>
      ) : (
        <>
          <ChangeTable caption="Change history" changes={unreviewedFirst(items)} />
          {changes.hasNextPage ? (
            <div>
              <Button
                size="sm"
                loading={changes.isFetchingNextPage}
                onClick={() => void changes.fetchNextPage()}
              >
                Load older changes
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
        Recent fetch errors
      </h2>
      {errors.isPending ? (
        <Skeleton rows={2} label="Loading fetch errors" />
      ) : errors.isError ? (
        <ErrorState
          title="Could not load fetch errors"
          error={errors.error}
          onRetry={() => void errors.refetch()}
          retrying={errors.isFetching}
        />
      ) : errors.data.length === 0 ? (
        <p className="muted">No fetch errors in recent checks.</p>
      ) : (
        <>
          <p className="muted">Up to {RECENT_ERROR_LIMIT} most recent.</p>
          <ul className="error-list">
            {errors.data.map((s) => (
              <li key={s.id}>
                <Time value={s.fetched_at} />
                {s.status_code ? <span className="mono"> HTTP {s.status_code}</span> : null}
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
  useDocumentTitle(watch.data ? watchLabel(watch.data) : "Watch");

  if (watch.isPending) return <Skeleton rows={8} label="Loading watch" />;
  if (watch.isError) {
    if (isApiError(watch.error) && watch.error.status === 404) return <NotFoundPage />;
    return (
      <ErrorState
        title="Could not load this watch"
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
        back={<Link to="/watches">All watches</Link>}
        title={label}
        description={w.name ? <span className="truncate-url">{w.url}</span> : undefined}
        actions={
          <>
            <Button
              loading={checkNow.isPending}
              disabled={!w.enabled}
              title={w.enabled ? undefined : "Resume the watch to check it"}
              onClick={() => {
                checkNow.mutate(undefined, {
                  onSuccess: () => {
                    toast.push({ tone: "success", message: "Check queued." });
                  },
                  onError: (e) => {
                    toast.push({ tone: "error", message: `Could not queue a check: ${e.message}` });
                  },
                });
              }}
            >
              Check now
            </Button>
            <Button
              loading={setEnabled.isPending}
              onClick={() => {
                const next = !w.enabled;
                setEnabled.mutate(next, {
                  onSuccess: () => {
                    toast.push({
                      tone: "success",
                      message: next ? "Watch resumed." : "Watch paused.",
                    });
                  },
                  onError: (e) => {
                    toast.push({
                      tone: "error",
                      message: `Could not ${next ? "resume" : "pause"} the watch: ${e.message}`,
                    });
                  },
                });
              }}
            >
              {w.enabled ? "Pause" : "Resume"}
            </Button>
            <Link to={`/watches/${id}/edit`} variant="button">
              Edit
            </Link>
            <Button
              variant="danger"
              onClick={() => {
                setConfirmDelete(true);
              }}
            >
              Delete
            </Button>
          </>
        }
      />
      <div className="stack">
        <FailingBanner watch={w} />
        <SelectorWarningBanner watch={w} />
        <BaselineBanner
          watch={w}
          snapshots={allSnapshots}
          canEdit={canEdit}
          clearing={clearBaseline.isPending}
          onClear={() => {
            clearBaseline.mutate(undefined, {
              onSuccess: () => {
                toast.push({ tone: "success", message: "Trusted baseline cleared." });
              },
              onError: (e) => {
                toast.push({
                  tone: "error",
                  message: `Could not clear baseline: ${e.message}`,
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
                      ? "AI analysis enabled for this watch."
                      : "AI analysis turned off for this watch.",
                  });
                },
                onError: (e) => {
                  toast.push({
                    tone: "error",
                    message: `Could not update AI setting: ${e.message}`,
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
                toast.push({ tone: "success", message: "Snapshot set as trusted baseline." });
              },
              onError: (e) => {
                toast.push({
                  tone: "error",
                  message: `Could not set trusted baseline: ${e.message}`,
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
        title={`Delete ${label}?`}
        description={
          <p>
            This permanently deletes the watch and all of its history: snapshots, changes, and alert
            history. It cannot be undone.
          </p>
        }
        confirmLabel="Delete watch"
        pending={del.isPending}
        onCancel={() => {
          setConfirmDelete(false);
        }}
        onConfirm={() => {
          del.mutate(undefined, {
            onSuccess: () => {
              setConfirmDelete(false);
              toast.push({ tone: "success", message: `Deleted ${label}.` });
              void navigate("/watches");
            },
            onError: (e) => {
              setConfirmDelete(false);
              toast.push({ tone: "error", message: `Could not delete the watch: ${e.message}` });
            },
          });
        }}
      />
    </>
  );
}
