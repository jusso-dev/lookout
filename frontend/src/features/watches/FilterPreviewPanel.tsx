import { useMutation } from "@tanstack/react-query";
import { useEffect, useRef, useState } from "react";
import { isAbortError, isApiError } from "../../api/client";
import { useApi } from "../../api/context";
import type { FilterPreview, FilterPreviewInput } from "../../api/types";
import { Button } from "../../components/Button";
import { ErrorState } from "../../components/ErrorState";
import { Spinner } from "../../components/Spinner";

/** Characters of preview text drawn at once; the API caps at 100,000. */
export const PREVIEW_TEXT_CHARS = 20_000;

const KINDS = [
  { key: "include_selectors", label: "Include" },
  { key: "exclude_selectors", label: "Exclude" },
  { key: "ignore_selectors", label: "Ignore" },
] as const;

export interface FilterPreviewPanelProps {
  input: FilterPreviewInput;
  /** Client-side check run before calling the API; return a message to block. */
  validate?: () => string | null;
  /** Heading level inside the host page. */
  headingLevel?: 2 | 3;
  buttonLabel?: string;
}

/**
 * Fetch the page once through the API and show what a watch with these
 * selectors would compare: the text, per-selector match counts and
 * warnings. Text is rendered as text, never HTML.
 */
export function FilterPreviewPanel({
  input,
  validate,
  headingLevel = 3,
  buttonLabel = "Preview filters",
}: FilterPreviewPanelProps) {
  const api = useApi();
  const controller = useRef<AbortController | null>(null);
  const [clientError, setClientError] = useState<string | null>(null);
  const [showAll, setShowAll] = useState(false);
  const [ran, setRan] = useState<FilterPreviewInput | null>(null);
  const preview = useMutation({
    mutationFn: (body: FilterPreviewInput) => {
      controller.current?.abort();
      const c = new AbortController();
      controller.current = c;
      return api.previewFilters(body, c.signal);
    },
  });

  useEffect(
    () => () => {
      controller.current?.abort();
    },
    [],
  );

  const H = headingLevel === 2 ? "h2" : "h3";
  const stale = ran !== null && JSON.stringify(ran) !== JSON.stringify(input);

  function run() {
    const msg = validate?.() ?? null;
    setClientError(msg);
    if (msg) return;
    setShowAll(false);
    setRan(input);
    preview.mutate(input);
  }

  return (
    <section className="card stack-sm filter-preview" aria-labelledby="filter-preview-h">
      <div className="row section-head">
        <H id="filter-preview-h" className="section-title">
          Filter preview
        </H>
        <Button size="sm" loading={preview.isPending} onClick={run}>
          {preview.isSuccess || preview.isError ? "Run preview again" : buttonLabel}
        </Button>
      </div>
      <div aria-live="polite" className="stack-sm">
        {clientError ? (
          <p className="field-error" role="alert">
            {clientError}
          </p>
        ) : preview.isIdle ? (
          <p className="muted">
            Fetches the page once and shows the text this watch would compare, so you can check the
            selectors before saving.
          </p>
        ) : preview.isPending ? (
          <p className="row">
            <Spinner size="sm" decorative /> Fetching the page...
          </p>
        ) : preview.isError ? (
          isAbortError(preview.error) ? null : (
            <PreviewError error={preview.error} onRetry={run} />
          )
        ) : (
          <PreviewResult
            data={preview.data}
            input={ran ?? input}
            stale={stale}
            showAll={showAll}
            onShowAll={() => {
              setShowAll(true);
            }}
          />
        )}
      </div>
    </section>
  );
}

function PreviewError({ error, onRetry }: { error: unknown; onRetry: () => void }) {
  const fields = isApiError(error) ? error.fieldErrors() : {};
  const entries = Object.entries(fields);
  if (entries.length > 0) {
    return (
      <div role="alert" className="error-state">
        <p className="error-title">The preview request is not valid</p>
        <ul>
          {entries.map(([k, v]) => (
            <li key={k}>
              <code>{k}</code>: {v}
            </li>
          ))}
        </ul>
      </div>
    );
  }
  const title =
    isApiError(error) && error.status === 429
      ? "Too many previews are running"
      : "The preview failed";
  return <ErrorState title={title} error={error} onRetry={onRetry} />;
}

function PreviewResult({
  data,
  input,
  stale,
  showAll,
  onShowAll,
}: {
  data: FilterPreview;
  input: FilterPreviewInput;
  stale: boolean;
  showAll: boolean;
  onShowAll: () => void;
}) {
  const text = data.text;
  const cut = !showAll && text.length > PREVIEW_TEXT_CHARS;
  const counts = KINDS.flatMap(({ key, label }) =>
    (input[key] ?? []).map((selector, i) => ({
      key: `${key}-${i}`,
      label,
      selector,
      count: data.matches[key][i],
    })),
  );
  return (
    <>
      {stale ? (
        <p className="banner banner-warning">
          <strong>The selectors changed since this preview.</strong> Run it again to update.
        </p>
      ) : null}
      <p className="muted">
        {data.status_code ? <span className="mono">HTTP {data.status_code}</span> : null}
        {data.final_url && data.final_url !== input.url ? (
          <>
            {" "}
            from <span className="mono truncate-url">{data.final_url}</span>
          </>
        ) : null}{" "}
        {text.length.toLocaleString()} characters compared.
      </p>
      {data.warnings.length > 0 ? (
        <ul className="preview-warnings">
          {data.warnings.map((w, i) => (
            <li key={i}>
              <span className="badge badge-warning">warning</span> {w}
            </li>
          ))}
        </ul>
      ) : null}
      {counts.length > 0 ? (
        <table className="table preview-matches">
          <caption className="visually-hidden">Matches per selector</caption>
          <thead>
            <tr>
              <th scope="col">Kind</th>
              <th scope="col">Selector</th>
              <th scope="col" className="num">
                Matches
              </th>
            </tr>
          </thead>
          <tbody>
            {counts.map((c) => (
              <tr key={c.key}>
                <td>{c.label}</td>
                <th scope="row">
                  <code>{c.selector}</code>
                </th>
                <td className="num">
                  {c.count === undefined ? "-" : c.count === 0 ? "0 (none)" : c.count}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
      {text ? (
        <>
          {/* eslint-disable-next-line jsx-a11y/no-noninteractive-tabindex -- scrollable region */}
          <pre className="snapshot-text" tabIndex={0} aria-label="Text the watch would compare">
            {cut ? text.slice(0, PREVIEW_TEXT_CHARS) : text}
          </pre>
          {cut ? (
            <div>
              <Button size="sm" onClick={onShowAll}>
                Show all {text.length.toLocaleString()} characters
              </Button>
            </div>
          ) : null}
        </>
      ) : (
        <p className="muted">
          <strong>No text.</strong> The include selectors may match nothing, or the page is empty.
        </p>
      )}
    </>
  );
}
