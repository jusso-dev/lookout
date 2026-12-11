import { useState } from "react";
import { useNavigate, useParams } from "react-router";
import { isApiError } from "../api/client";
import type { Watch } from "../api/types";
import { Button } from "../components/Button";
import { ConfirmDialog } from "../components/ConfirmDialog";
import { EmptyState } from "../components/EmptyState";
import { ErrorState } from "../components/ErrorState";
import { ExternalLink, Link } from "../components/Link";
import { PageHeader } from "../components/PageHeader";
import { Skeleton } from "../components/Skeleton";
import { Time } from "../components/Time";
import { useToast } from "../components/toast-context";
import { WatchStatusBadge } from "../components/WatchStatusBadge";
import { WatchChannels } from "../features/channels/WatchChannels";
import { ChangeTable } from "../features/changes/ChangeTable";
import { unreviewedFirst } from "../lib/changes";
import { useSetReviewed } from "../features/changes/hooks";
import {
  RECENT_ERROR_LIMIT,
  useCheckNow,
  useDeleteWatch,
  useRecentErrors,
  useSetEnabled,
  useWatch,
  useWatchChanges,
} from "../features/watches/hooks";
import { formatInterval } from "../lib/format";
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

function Settings({ watch }: { watch: Watch }) {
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
        <dt>Interval</dt>
        <dd>{formatInterval(watch.interval_secs)}</dd>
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
  const watch = useWatch(id);
  const setEnabled = useSetEnabled(id);
  const checkNow = useCheckNow(id);
  const del = useDeleteWatch(id);
  const [confirmDelete, setConfirmDelete] = useState(false);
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
        <Settings watch={w} />
        <ChangeHistory watchId={id} />
        <WatchChannels watchId={id} />
        <RecentErrors watchId={id} />
      </div>
      <ConfirmDialog
        open={confirmDelete}
        destructive
        title={`Delete ${label}?`}
        description={
          <p>
            This deletes the watch and all of its history: snapshots, changes and review state. It
            cannot be undone.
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
