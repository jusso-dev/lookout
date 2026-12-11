import { useState } from "react";
import type { ChangeDetail } from "../../api/types";
import { Button } from "../../components/Button";
import { ErrorState } from "../../components/ErrorState";
import { Skeleton } from "../../components/Skeleton";
import { Tabs } from "../../components/Tabs";
import { Time } from "../../components/Time";
import { useSnapshotBody } from "./hooks";
import { previewDocument } from "./preview";

/** Characters shown in the text view before asking to show more. */
export const TEXT_PREVIEW_CHARS = 200_000;

type Side = "after" | "before";
type View = "text" | "rendered";

function SnapshotBody({ id, view, label }: { id: string; view: View; label: string }) {
  const body = useSnapshotBody(id, true);
  const [showAll, setShowAll] = useState(false);
  if (body.isPending) return <Skeleton rows={4} label={`Loading ${label}`} />;
  if (body.isError) {
    return (
      <ErrorState
        title="Could not load the snapshot"
        error={body.error}
        onRetry={() => void body.refetch()}
        retrying={body.isFetching}
      />
    );
  }
  const text = body.data;
  if (!text) return <p className="muted">This snapshot is empty.</p>;
  if (view === "rendered") {
    return (
      <iframe
        className="snapshot-frame"
        title={`${label}, rendered without scripts`}
        sandbox=""
        referrerPolicy="no-referrer"
        srcDoc={previewDocument(text)}
      />
    );
  }
  const cut = !showAll && text.length > TEXT_PREVIEW_CHARS;
  return (
    <div className="stack-sm">
      {/* eslint-disable-next-line jsx-a11y/no-noninteractive-tabindex -- scrollable region */}
      <pre className="snapshot-text" tabIndex={0} aria-label={label}>
        {cut ? text.slice(0, TEXT_PREVIEW_CHARS) : text}
      </pre>
      {cut ? (
        <div>
          <Button
            size="sm"
            onClick={() => {
              setShowAll(true);
            }}
          >
            Show all {text.length.toLocaleString()} characters
          </Button>
        </div>
      ) : null}
    </div>
  );
}

/**
 * Stored snapshot text for both sides of a change. Loaded on request only.
 * Text view is the default; the rendered view is a fully sandboxed frame.
 */
export function SnapshotPreview({ change }: { change: ChangeDetail }) {
  const [open, setOpen] = useState(false);
  const [side, setSide] = useState<Side>("after");
  const [view, setView] = useState<View>("text");
  const before = change.from_snapshot_id;
  const after = change.to_snapshot_id;

  return (
    <section className="stack-sm" aria-labelledby="snapshots-h">
      <div className="row section-head">
        <h2 id="snapshots-h" className="section-title">
          Snapshots
        </h2>
        {!open && (before || after) ? (
          <Button
            size="sm"
            onClick={() => {
              setOpen(true);
            }}
          >
            Show snapshots
          </Button>
        ) : null}
      </div>
      {!before && !after ? (
        <p className="muted">No snapshot ids for this change.</p>
      ) : !open ? (
        <p className="muted">
          The text Lookout compared, after filters. Shown as plain text, or rendered in a sandboxed
          frame with no scripts or network access.
        </p>
      ) : (
        <>
          <fieldset className="segmented">
            <legend className="visually-hidden">Snapshot view</legend>
            {(["text", "rendered"] as const).map((v) => (
              <label key={v} className="segmented-option">
                <input
                  type="radio"
                  name="snapshot-view"
                  value={v}
                  checked={view === v}
                  onChange={() => {
                    setView(v);
                  }}
                />
                <span>{v === "text" ? "Text" : "Rendered (no scripts)"}</span>
              </label>
            ))}
          </fieldset>
          <Tabs
            label="Snapshot"
            value={side}
            onChange={(v) => {
              setSide(v as Side);
            }}
            items={[
              {
                id: "after",
                label: (
                  <>
                    After <Time value={change.to_fetched_at} empty="" />
                  </>
                ),
                disabled: !after,
                panel: after ? (
                  <SnapshotBody id={after} view={view} label="Snapshot after the change" />
                ) : null,
              },
              {
                id: "before",
                label: (
                  <>
                    Before <Time value={change.from_fetched_at} empty="" />
                  </>
                ),
                disabled: !before,
                panel: before ? (
                  <SnapshotBody id={before} view={view} label="Snapshot before the change" />
                ) : null,
              },
            ]}
          />
        </>
      )}
    </section>
  );
}
