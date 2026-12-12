import { useId } from "react";
import type { ChangeDetail } from "../../api/types";
import { Badge } from "../../components/Badge";
import { Button } from "../../components/Button";
import { ExternalLink } from "../../components/Link";
import { Spinner } from "../../components/Spinner";
import { useToast } from "../../components/toast-context";
import { useConfig } from "../../config";
import { aiState, formatConfidence, verdictInfo } from "../../lib/ai";
import { useAnalyseChange } from "./hooks";

export const AI_DOCS_URL = "https://github.com/jusso-dev/lookout/blob/main/docs/ai.md";

/**
 * AI summary, verdict, confidence and reasons for a change. Every value is
 * untrusted model output rendered as text, labelled "AI-generated", and
 * advisory: heuristic severity above is never changed by it.
 */
export function AiPanel({ change }: { change: ChangeDetail }) {
  const config = useConfig();
  const state = aiState(change);
  const analyse = useAnalyseChange(change.id);
  const toast = useToast();
  const headingId = useId();

  // Turning AI off hides stored results too (Epic 5).
  if (!config.aiEnabled) {
    return (
      <section className="stack-sm" aria-labelledby={headingId}>
        <h2 id={headingId} className="section-title">
          AI analysis
        </h2>
        <p className="muted">
          AI analysis is off for this instance.{" "}
          <ExternalLink href={AI_DOCS_URL}>How to turn it on</ExternalLink>
        </p>
      </section>
    );
  }

  const rerun = (
    <Button
      size="sm"
      loading={analyse.isPending}
      onClick={() => {
        analyse.mutate(undefined, {
          onSuccess: () => {
            toast.push({ tone: "success", message: "Analysis queued." });
          },
          onError: (e) => {
            toast.push({ tone: "error", message: `Could not start analysis: ${e.message}` });
          },
        });
      }}
    >
      {state === "failed" ? "Try again" : "Analyse again"}
    </Button>
  );

  let body;
  switch (state) {
    case "pending":
      body = (
        <p className="row" role="status">
          <Spinner size="sm" decorative /> Analysing this change...
        </p>
      );
      break;
    case "failed":
      body = (
        <div className="stack-sm" role="alert">
          <p>
            <strong>The AI provider failed.</strong> Heuristic signals and alerts are unaffected.
          </p>
          {change.ai_error ? (
            <p>
              <code className="ai-error">{change.ai_error}</code>
            </p>
          ) : null}
          <div>{rerun}</div>
        </div>
      );
      break;
    case "budget_exhausted":
      body = (
        <p>
          <Badge tone="warning">budget used</Badge> The daily AI budget is used up, so this change
          was not analysed. It resets at 00:00 UTC.
        </p>
      );
      break;
    case "skipped":
      body = <p className="muted">AI analysis is off for this watch.</p>;
      break;
    case "none":
      body = <p className="muted">No AI analysis for this change.</p>;
      break;
    case "done":
      body = <AiResult change={change} />;
      break;
  }

  return (
    <section className="card stack-sm ai-panel" aria-labelledby={headingId}>
      <div className="row section-head">
        <h2 id={headingId} className="section-title">
          AI analysis{" "}
          <Badge tone="info" srPrefix="Source:">
            AI-generated
          </Badge>
        </h2>
        {state === "done" ? rerun : null}
      </div>
      {body}
      <p className="muted ai-note">
        Advisory only. AI output never lowers heuristic severity or stops an alert.
      </p>
    </section>
  );
}

function AiResult({ change }: { change: ChangeDetail }) {
  const confidence = formatConfidence(change.ai_confidence);
  const reasons = (change.ai_reasons ?? []).filter((r) => typeof r === "string" && r.trim());
  const verdict = change.ai_verdict ? verdictInfo(change.ai_verdict) : null;
  return (
    <div className="stack-sm">
      {verdict ? (
        <p className="row">
          <span className="muted">Verdict</span>
          <Badge tone={verdict.tone} srPrefix="AI verdict:">
            {verdict.label}
          </Badge>
          {confidence ? <span className="mono">{confidence} confidence</span> : null}
        </p>
      ) : null}
      {change.ai_summary ? <p className="ai-summary">{change.ai_summary}</p> : null}
      {reasons.length > 0 ? (
        <div>
          <h3 className="ai-subtitle">Reasons</h3>
          <ul className="ai-reasons">
            {reasons.map((r, i) => (
              <li key={i}>{r}</li>
            ))}
          </ul>
        </div>
      ) : null}
      {change.ai_model ? <p className="muted ai-note">Model: {change.ai_model}</p> : null}
    </div>
  );
}
