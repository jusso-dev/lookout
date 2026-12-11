import { useState } from "react";
import { Button } from "../../components/Button";
import { Checkbox } from "../../components/Checkbox";
import { ErrorState } from "../../components/ErrorState";
import { Link } from "../../components/Link";
import { Skeleton } from "../../components/Skeleton";
import { useToast } from "../../components/toast-context";
import { useChannels, useSetWatchChannels, useWatchChannels } from "./hooks";

/** Per-watch channel picker: which channels alert for this watch. */
export function WatchChannels({ watchId }: { watchId: string }) {
  const channels = useChannels();
  const mapped = useWatchChannels(watchId);
  const save = useSetWatchChannels(watchId);
  const toast = useToast();
  const [draft, setDraft] = useState<string[] | null>(null);

  const loading = channels.isPending || mapped.isPending;
  const error = channels.error ?? mapped.error;
  const current = mapped.data ?? [];
  const selected = draft ?? current;
  const dirty =
    draft !== null &&
    (draft.length !== current.length || draft.some((id) => !current.includes(id)));

  return (
    <section className="card stack-sm" aria-labelledby="watch-channels-h">
      <h2 id="watch-channels-h" className="section-title">
        Alert channels
      </h2>
      {loading ? (
        <Skeleton rows={2} label="Loading channels" />
      ) : error ? (
        <ErrorState
          title="Could not load channels"
          error={error}
          onRetry={() => {
            void channels.refetch();
            void mapped.refetch();
          }}
        />
      ) : channels.data?.items.length === 0 ? (
        <p className="muted">
          No channels yet. <Link to="/channels">Add a channel</Link> to get alerts for this watch.
        </p>
      ) : (
        <form
          className="stack-sm"
          onSubmit={(e) => {
            e.preventDefault();
            save.mutate(selected, {
              onSuccess: () => {
                setDraft(null);
                toast.push({ tone: "success", message: "Alert channels saved." });
              },
              onError: (err) => {
                toast.push({ tone: "error", message: `Could not save channels: ${err.message}` });
              },
            });
          }}
        >
          <fieldset className="form-section channel-picks">
            <legend className="visually-hidden">Channels that alert for this watch</legend>
            {channels.data?.items.map((c) => (
              <Checkbox
                key={c.id}
                label={c.name}
                hint={[
                  c.enabled ? null : "disabled",
                  c.min_severity === "none" ? "every change" : `${c.min_severity} and above`,
                ]
                  .filter(Boolean)
                  .join(", ")}
                checked={selected.includes(c.id)}
                onChange={(e) => {
                  const next = e.target.checked
                    ? [...selected, c.id]
                    : selected.filter((id) => id !== c.id);
                  setDraft(next);
                }}
              />
            ))}
          </fieldset>
          <div className="form-actions">
            <Button
              type="submit"
              size="sm"
              variant="primary"
              disabled={!dirty}
              loading={save.isPending}
            >
              Save channels
            </Button>
            {dirty ? (
              <Button
                size="sm"
                onClick={() => {
                  setDraft(null);
                }}
              >
                Undo
              </Button>
            ) : null}
          </div>
        </form>
      )}
    </section>
  );
}
