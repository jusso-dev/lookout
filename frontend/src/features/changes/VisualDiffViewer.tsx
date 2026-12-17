import { useState, type PointerEvent } from "react";
import { useApi } from "../../api/context";
import type { ChangeDetail } from "../../api/types";
import { Badge } from "../../components/Badge";
import { Checkbox } from "../../components/Checkbox";
import { EmptyState } from "../../components/EmptyState";
import { Skeleton } from "../../components/Skeleton";
import { Time } from "../../components/Time";
import "./visual.css";

type VisualMode = "slider" | "side-by-side" | "diff";

export interface VisualDiffViewerProps {
  change: ChangeDetail;
}

/**
 * Visual screenshot comparison panel for a change (#102, #103):
 * - Plain-fetch empty state ("No screenshot, this watch uses plain fetch.")
 * - Degraded fallback state ("Browser unavailable, used plain fetch")
 * - Loading skeleton until screenshots finish loading
 * - Keyboard-accessible before/after slider, side-by-side view, and diff overlay toggle
 * - Always accompanies (never replaces) the text diff.
 */
export function VisualDiffViewer({ change }: VisualDiffViewerProps) {
  const api = useApi();
  const [mode, setMode] = useState<VisualMode>("slider");
  const [split, setSplit] = useState(50);
  const [showOverlay, setShowOverlay] = useState(false);
  const [beforeLoaded, setBeforeLoaded] = useState(false);
  const [afterLoaded, setAfterLoaded] = useState(false);
  const [loadError, setLoadError] = useState(false);

  const hasBothScreenshots = change.from_has_screenshot && change.to_has_screenshot;
  const hasAnyScreenshot = change.from_has_screenshot || change.to_has_screenshot;
  const isDegraded = Boolean(change.to_render_fallback_reason);
  const isPlainFetch = change.watch_render_mode !== "browser" && !hasAnyScreenshot && !isDegraded;

  const beforeUrl = api.snapshotScreenshotUrl(change.from_snapshot_id);
  const afterUrl = api.snapshotScreenshotUrl(change.to_snapshot_id);
  const diffUrl = api.changeVisualDiffUrl(change.id);

  const beforeAlt = `Before screenshot of ${change.watch_name || change.watch_url} captured at ${change.from_fetched_at}`;
  const afterAlt = `After screenshot of ${change.watch_name || change.watch_url} captured at ${change.to_fetched_at}`;
  const diffAlt =
    change.visual_change_pct != null
      ? `Highlighted visual diff showing ${change.visual_change_pct.toFixed(2)}% changed pixels`
      : "Highlighted visual diff image";

  const stillLoading =
    hasAnyScreenshot &&
    !loadError &&
    ((change.from_has_screenshot && !beforeLoaded) || (change.to_has_screenshot && !afterLoaded));

  function updateSplitFromPointer(e: PointerEvent<HTMLDivElement>) {
    if (e.buttons !== 1 && e.type === "pointermove") return;
    const rect = e.currentTarget.getBoundingClientRect();
    if (rect.width <= 0) return;
    const pct = Math.round(((e.clientX - rect.left) / rect.width) * 100);
    setSplit(Math.max(0, Math.min(100, pct)));
  }

  return (
    <section className="card stack-sm" aria-labelledby="visual-diff-h">
      <div className="visual-diff-toolbar">
        <div className="row">
          <h2 id="visual-diff-h" className="section-title">
            Visual comparison
          </h2>
          {change.visual_change_pct != null ? (
            <Badge tone={change.visual_change_pct > 0 ? "warning" : "neutral"}>
              {change.visual_change_pct.toFixed(2)}% visual change
            </Badge>
          ) : null}
        </div>

        {hasAnyScreenshot ? (
          <div className="visual-diff-controls">
            {hasBothScreenshots ? (
              <div
                className="visual-diff-mode-group"
                role="group"
                aria-label="Visual diff view mode"
              >
                <button
                  type="button"
                  className="visual-diff-mode-btn"
                  aria-pressed={mode === "slider"}
                  onClick={() => {
                    setMode("slider");
                  }}
                >
                  Slider
                </button>
                <button
                  type="button"
                  className="visual-diff-mode-btn"
                  aria-pressed={mode === "side-by-side"}
                  onClick={() => {
                    setMode("side-by-side");
                  }}
                >
                  Side by side
                </button>
                {change.has_visual_diff ? (
                  <button
                    type="button"
                    className="visual-diff-mode-btn"
                    aria-pressed={mode === "diff"}
                    onClick={() => {
                      setMode("diff");
                    }}
                  >
                    Diff image
                  </button>
                ) : null}
              </div>
            ) : null}

            {change.has_visual_diff && mode !== "diff" ? (
              <Checkbox
                label="Show diff overlay"
                checked={showOverlay}
                onChange={(e) => {
                  setShowOverlay(e.target.checked);
                }}
              />
            ) : null}
          </div>
        ) : null}
      </div>

      {isDegraded ? (
        <div className="banner banner-warning" role="status">
          <p>
            <strong>Browser unavailable, used plain fetch.</strong>
          </p>
          <p>{change.to_render_fallback_reason}</p>
        </div>
      ) : null}

      {isPlainFetch ? (
        <EmptyState title="No screenshot, this watch uses plain fetch" headingLevel={3}>
          Enable browser rendering in the watch&apos;s Visual settings to capture and compare
          screenshots alongside the text diff.
        </EmptyState>
      ) : !hasAnyScreenshot && !isDegraded ? (
        <EmptyState title="No screenshots captured for this change" headingLevel={3}>
          Screenshots will appear once both the previous and current snapshots have been rendered
          with the browser sidecar.
        </EmptyState>
      ) : hasAnyScreenshot ? (
        <>
          {stillLoading ? <Skeleton rows={6} label="Loading screenshots" /> : null}

          {loadError ? (
            <div className="banner banner-danger" role="alert">
              Could not load screenshot image. The text diff below remains available.
            </div>
          ) : null}

          {hasBothScreenshots && mode === "slider" ? (
            <div className="stack-sm">
              <div
                className="visual-diff-slider-stage"
                onPointerDown={updateSplitFromPointer}
                onPointerMove={updateSplitFromPointer}
              >
                <img
                  src={afterUrl}
                  alt={afterAlt}
                  className={stillLoading ? "visual-diff-hidden-img" : "visual-diff-layer"}
                  onLoad={() => {
                    setAfterLoaded(true);
                  }}
                  onError={() => {
                    setLoadError(true);
                  }}
                />
                <img
                  src={beforeUrl}
                  alt={beforeAlt}
                  className={stillLoading ? "visual-diff-hidden-img" : "visual-diff-before-layer"}
                  style={{ clipPath: `inset(0 ${100 - split}% 0 0)` }}
                  onLoad={() => {
                    setBeforeLoaded(true);
                  }}
                  onError={() => {
                    setLoadError(true);
                  }}
                />
                {showOverlay && change.has_visual_diff && !stillLoading ? (
                  <img src={diffUrl} alt={diffAlt} className="visual-diff-overlay-layer" />
                ) : null}
                {!stillLoading ? (
                  <div
                    className="visual-diff-divider"
                    style={{ left: `${split}%` }}
                    aria-hidden="true"
                  />
                ) : null}
              </div>

              <div className="visual-diff-slider-bar">
                <div className="visual-diff-slider-labels">
                  <span>
                    Before (<Time value={change.from_fetched_at} mode="absolute" />)
                  </span>
                  <span>
                    After (<Time value={change.to_fetched_at} mode="absolute" />)
                  </span>
                </div>
                <input
                  id="visual-diff-slider"
                  type="range"
                  min={0}
                  max={100}
                  step={1}
                  value={split}
                  aria-label="Before and after comparison slider"
                  aria-valuemin={0}
                  aria-valuemax={100}
                  aria-valuenow={split}
                  aria-valuetext={`${split}% before, ${100 - split}% after`}
                  className="visual-diff-range"
                  onChange={(e) => {
                    setSplit(Number(e.target.value));
                  }}
                />
              </div>
            </div>
          ) : null}

          {mode === "side-by-side" || !hasBothScreenshots ? (
            <div className="visual-diff-side-by-side">
              {change.from_has_screenshot ? (
                <figure className="visual-diff-figure">
                  <figcaption className="visual-diff-caption">
                    Before (<Time value={change.from_fetched_at} mode="absolute" />)
                  </figcaption>
                  <div className="visual-diff-figure-frame">
                    <img
                      src={beforeUrl}
                      alt={beforeAlt}
                      className={stillLoading ? "visual-diff-hidden-img" : "visual-diff-layer"}
                      onLoad={() => {
                        setBeforeLoaded(true);
                      }}
                      onError={() => {
                        setLoadError(true);
                      }}
                    />
                  </div>
                </figure>
              ) : null}
              {change.to_has_screenshot ? (
                <figure className="visual-diff-figure">
                  <figcaption className="visual-diff-caption">
                    After (<Time value={change.to_fetched_at} mode="absolute" />)
                  </figcaption>
                  <div className="visual-diff-figure-frame">
                    <img
                      src={afterUrl}
                      alt={afterAlt}
                      className={stillLoading ? "visual-diff-hidden-img" : "visual-diff-layer"}
                      onLoad={() => {
                        setAfterLoaded(true);
                      }}
                      onError={() => {
                        setLoadError(true);
                      }}
                    />
                    {showOverlay && change.has_visual_diff && !stillLoading ? (
                      <img src={diffUrl} alt={diffAlt} className="visual-diff-overlay-layer" />
                    ) : null}
                  </div>
                </figure>
              ) : null}
            </div>
          ) : null}

          {hasBothScreenshots && mode === "diff" && change.has_visual_diff ? (
            <figure className="visual-diff-figure">
              <figcaption className="visual-diff-caption">
                Highlighted visual diff
                {change.visual_change_pct != null
                  ? ` (${change.visual_change_pct.toFixed(2)}% changed)`
                  : ""}
              </figcaption>
              <div className="visual-diff-figure-frame">
                <img src={diffUrl} alt={diffAlt} className="visual-diff-layer" />
              </div>
            </figure>
          ) : null}
        </>
      ) : null}
    </section>
  );
}
