import { useId, useState } from "react";
import { isApiError } from "../../api/client";
import type { Watch } from "../../api/types";
import { Badge } from "../../components/Badge";
import { Button } from "../../components/Button";
import { Spinner } from "../../components/Spinner";
import { useToast } from "../../components/toast-context";
import { useConfig } from "../../config";
import { useUpdateWatch } from "../watches/hooks";
import { useSuggestIgnoreSelectors } from "./hooks";

export interface SelectorSuggestionsProps {
  watchId: string;
  changeId: string;
  watch?: Watch;
  canEdit: boolean;
}

/**
 * On-demand AI ignore-selector suggestions for a change (Issue #68).
 * Every suggestion returned by the API has already been validated against the
 * stored HTML snapshot; accepting adds the selector to the watch's ignore list.
 */
export function SelectorSuggestions({
  watchId,
  changeId,
  watch,
  canEdit,
}: SelectorSuggestionsProps) {
  const config = useConfig();
  const suggest = useSuggestIgnoreSelectors(watchId);
  const updateWatch = useUpdateWatch(watchId);
  const toast = useToast();
  const headingId = useId();
  const [dismissed, setDismissed] = useState<string[]>([]);
  const [accepting, setAccepting] = useState<string | null>(null);

  if (!config.aiEnabled) return null;

  const ignoreSelectors = watch?.ignore_selectors ?? [];
  const watchAiEnabled = watch?.ai_enabled ?? false;
  const visible = (suggest.data?.suggestions ?? []).filter((s) => !dismissed.includes(s.selector));
  const dropped = suggest.data?.dropped ?? 0;

  function requestSuggestions() {
    setDismissed([]);
    suggest.mutate(changeId);
  }

  function handleAccept(selector: string) {
    if (!watch) return;
    const next = Array.from(new Set([...ignoreSelectors, selector]));
    setAccepting(selector);
    updateWatch.mutate(
      { ignore_selectors: next },
      {
        onSuccess: () => {
          toast.push({
            tone: "success",
            message: `Added ignore selector ${selector}. It applies from the next check.`,
          });
        },
        onError: (e) => {
          toast.push({
            tone: "error",
            message: `Could not add ignore selector ${selector}: ${e.message}`,
          });
        },
        onSettled: () => {
          setAccepting(null);
        },
      },
    );
  }

  const budgetExhausted =
    suggest.isError && isApiError(suggest.error) && suggest.error.code === "ai_budget_exhausted";

  return (
    <section className="card stack-sm" aria-labelledby={headingId}>
      <div className="row section-head">
        <h2 id={headingId} className="section-title">
          Suggested ignore selectors{" "}
          <Badge tone="info" srPrefix="Source:">
            AI-generated
          </Badge>
        </h2>
        {canEdit && watchAiEnabled ? (
          <Button size="sm" loading={suggest.isPending} onClick={requestSuggestions}>
            {suggest.isSuccess ? "Suggest again" : "Suggest ignore selectors"}
          </Button>
        ) : null}
      </div>

      {!watch ? (
        <p className="muted">Loading watch settings...</p>
      ) : !watchAiEnabled ? (
        <p className="muted">
          Turn on AI analysis for this watch to request ignore selector suggestions.
        </p>
      ) : !canEdit ? (
        <p className="muted">Editor access is needed to request and apply ignore selectors.</p>
      ) : suggest.isPending ? (
        <p className="row" role="status">
          <Spinner size="sm" decorative /> Analysing changed regions for noisy selectors...
        </p>
      ) : budgetExhausted ? (
        <p role="alert">
          <Badge tone="warning">budget used</Badge> The daily AI budget is used up. It resets at
          00:00 UTC.
        </p>
      ) : suggest.isError ? (
        <div className="stack-sm" role="alert">
          <p>
            <strong>Could not generate selector suggestions.</strong> {suggest.error.message}
          </p>
          <div>
            <Button size="sm" onClick={requestSuggestions}>
              Try again
            </Button>
          </div>
        </div>
      ) : suggest.isSuccess ? (
        visible.length === 0 ? (
          <div className="stack-sm">
            <p className="muted">
              No narrow ignore selectors are available for this change.
              {dropped > 0
                ? ` ${dropped} invalid or overly broad ${dropped === 1 ? "suggestion was" : "suggestions were"} dropped by validation.`
                : ""}
            </p>
          </div>
        ) : (
          <div className="stack-sm">
            {dropped > 0 ? (
              <p className="muted">
                {dropped} invalid or overly broad{" "}
                {dropped === 1 ? "suggestion was" : "suggestions were"} dropped by validation.
              </p>
            ) : null}
            <ul className="stack-sm">
              {visible.map((s) => {
                const alreadyAdded = ignoreSelectors.includes(s.selector);
                return (
                  <li key={s.selector} className="row section-head">
                    <div className="stack-sm">
                      <div className="row">
                        <code>{s.selector}</code>
                        <span className="muted">
                          Matches {s.match_count} {s.match_count === 1 ? "element" : "elements"}
                        </span>
                      </div>
                      <p>{s.reason}</p>
                      {s.preview ? (
                        <p className="muted">
                          Preview: <code>{s.preview}</code>
                        </p>
                      ) : null}
                    </div>
                    <div className="row">
                      {alreadyAdded ? (
                        <Badge tone="success">Added</Badge>
                      ) : (
                        <>
                          <Button
                            size="sm"
                            variant="primary"
                            loading={accepting === s.selector}
                            disabled={Boolean(accepting)}
                            aria-label={`Accept selector ${s.selector}`}
                            onClick={() => {
                              handleAccept(s.selector);
                            }}
                          >
                            Accept
                          </Button>
                          <Button
                            size="sm"
                            variant="ghost"
                            disabled={accepting === s.selector}
                            aria-label={`Dismiss selector ${s.selector}`}
                            onClick={() => {
                              setDismissed((prev) => [...prev, s.selector]);
                            }}
                          >
                            Dismiss
                          </Button>
                        </>
                      )}
                    </div>
                  </li>
                );
              })}
            </ul>
          </div>
        )
      ) : (
        <p className="muted">
          Ask AI to inspect a trimmed DOM outline of the changed regions and suggest narrow CSS
          selectors to ignore. Every suggestion is checked against the snapshot before display.
        </p>
      )}
    </section>
  );
}
