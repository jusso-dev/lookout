import type { Signal } from "../../api/types";
import { SeverityBadge } from "../../components/SeverityBadge";
import { SEVERITY_RANK } from "../../lib/severity";

function detailText(details: Signal["details"]): string | null {
  if (!details || Object.keys(details).length === 0) return null;
  try {
    return JSON.stringify(details, null, 2);
  } catch {
    return null;
  }
}

/** Heuristic signals, most severe first. Details are shown as escaped JSON text. */
export function SignalList({ signals }: { signals: Signal[] }) {
  if (signals.length === 0) {
    return <p className="muted">No heuristic signals fired for this change.</p>;
  }
  const sorted = [...signals].sort((a, b) => SEVERITY_RANK[b.severity] - SEVERITY_RANK[a.severity]);
  return (
    <ul className="signal-list">
      {sorted.map((s, i) => {
        const details = detailText(s.details);
        return (
          <li key={`${s.rule_id}-${i}`} className="signal">
            <div className="row">
              <SeverityBadge severity={s.severity} />
              <code className="signal-rule">{s.rule_id}</code>
            </div>
            <p>{s.message}</p>
            {details ? (
              <details>
                <summary>Details</summary>
                <pre className="signal-details">{details}</pre>
              </details>
            ) : null}
          </li>
        );
      })}
    </ul>
  );
}
