import type { Signal } from "../../api/types";
import { Badge } from "../../components/Badge";
import { Button } from "../../components/Button";
import { SeverityBadge } from "../../components/SeverityBadge";
import { t } from "../../i18n";
import { SEVERITY_RANK } from "../../lib/severity";

function detailRecord(details: Signal["details"]): Record<string, unknown> | null {
  if (typeof details !== "object" || details === null || Array.isArray(details)) return null;
  return details as Record<string, unknown>;
}

function detailText(details: Signal["details"]): string | null {
  const rec = detailRecord(details);
  if (!rec || Object.keys(rec).length === 0) return null;
  try {
    return JSON.stringify(rec, null, 2);
  } catch {
    return null;
  }
}

/** Extract valid script hosts from `new_script_src` signal details. */
function scriptHostsFromSignal(signal: Signal): string[] {
  if (signal.rule_id !== "new_script_src") return [];
  const raw = detailRecord(signal.details)?.hosts;
  if (!Array.isArray(raw)) return [];
  return raw
    .filter((h): h is string => typeof h === "string" && h.trim().length > 0 && !h.endsWith(":"))
    .map((h) => h.trim().toLowerCase());
}

/** Whether `host` is covered by the watch's script allowlist (exact or subdomain). */
function isHostAllowed(host: string, allowlist: readonly string[]): boolean {
  const lower = host.trim().toLowerCase().replace(/\.$/, "");
  return allowlist.some((entry) => {
    const allowed = entry.trim().toLowerCase().replace(/\.$/, "");
    const base = allowed.startsWith("www.") ? allowed.slice(4) : allowed;
    return lower === allowed || lower === base || lower.endsWith(`.${base}`);
  });
}

export interface SignalListProps {
  signals: Signal[];
  /** Watch's current script allowlist, used to mark already-allowed hosts. */
  allowlist?: readonly string[];
  /** Whether the user may edit the watch's allowlist (hidden for viewers). */
  canEditAllowlist?: boolean;
  /** Called when the user clicks "Allow this host" for a `new_script_src` host. */
  onAllowHost?: (host: string) => void;
  /** Host currently being saved, if any. */
  allowingHost?: string | null;
}

/** Heuristic signals, most severe first. Details are shown as escaped JSON text. */
export function SignalList({
  signals,
  allowlist = [],
  canEditAllowlist = false,
  onAllowHost,
  allowingHost = null,
}: SignalListProps) {
  if (signals.length === 0) {
    return <p className="muted">{t("signals.empty")}</p>;
  }
  const sorted = [...signals].sort((a, b) => SEVERITY_RANK[b.severity] - SEVERITY_RANK[a.severity]);
  return (
    <ul className="signal-list">
      {sorted.map((s, i) => {
        const details = detailText(s.details);
        const hosts = canEditAllowlist && onAllowHost ? scriptHostsFromSignal(s) : [];
        return (
          <li key={`${s.rule_id}-${i}`} className="signal">
            <div className="row">
              <SeverityBadge severity={s.severity} />
              <code className="signal-rule">{s.rule_id}</code>
              <Badge
                tone={s.compared_to === "baseline" ? "info" : "neutral"}
                srPrefix={t("signals.comparedPrefix")}
              >
                {s.compared_to === "baseline" ? t("signals.vsBaseline") : t("signals.vsPrevious")}
              </Badge>
            </div>
            <p>{s.message}</p>
            {hosts.length > 0 ? (
              <div className="row signal-actions">
                {hosts.map((host) => {
                  const allowed = isHostAllowed(host, allowlist);
                  const pending = allowingHost === host;
                  return (
                    <Button
                      key={host}
                      size="sm"
                      disabled={allowed || Boolean(allowingHost)}
                      loading={pending}
                      onClick={() => {
                        onAllowHost?.(host);
                      }}
                    >
                      {allowed
                        ? t("signals.allowedHost", { host })
                        : hosts.length === 1
                          ? t("signals.allowThisHost")
                          : t("signals.allowHost", { host })}
                    </Button>
                  );
                })}
              </div>
            ) : null}
            {details ? (
              <details>
                <summary>{t("signals.details")}</summary>
                <pre className="signal-details">{details}</pre>
              </details>
            ) : null}
          </li>
        );
      })}
    </ul>
  );
}
