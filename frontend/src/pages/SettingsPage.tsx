import { useContext, useState, type SubmitEvent } from "react";
import { isApiError } from "../api/client";
import type {
  PruneReport,
  RetentionOverrides,
  RetentionPolicy,
  RetentionSettings,
} from "../api/types";
import { Badge } from "../components/Badge";
import { Button } from "../components/Button";
import { ConfirmDialog } from "../components/ConfirmDialog";
import { ErrorState } from "../components/ErrorState";
import { Input } from "../components/Input";
import { ExternalLink, Link } from "../components/Link";
import { PageHeader } from "../components/PageHeader";
import { Select } from "../components/Select";
import { Skeleton } from "../components/Skeleton";
import { Time } from "../components/Time";
import { useToast } from "../components/toast-context";
import { useConfig } from "../config";
import { SessionContext } from "../features/auth/session-context";
import { AI_DOCS_URL } from "../features/changes/AiPanel";
import {
  useAiStatus,
  usePrune,
  useRetentionSettings,
  useUpdateRetentionSettings,
} from "../features/retention/hooks";
import { TagManagerDialog } from "../features/tags/TagManagerDialog";
import { formatBytes } from "../lib/format";
import { useDocumentTitle } from "../lib/useDocumentTitle";
import { useTheme, type ThemePreference } from "../theme/theme-context";

const THEME_OPTIONS = [
  { value: "system", label: "Match system" },
  { value: "light", label: "Light" },
  { value: "dark", label: "Dark" },
] as const;

type RetentionField = keyof RetentionPolicy;

interface RetentionDraft {
  days: string;
  snapshots: string;
  errors_days: string;
  deliveries_days: string;
  audit_days: string;
}

const RETENTION_FIELDS: {
  key: RetentionField;
  label: string;
  max: number;
  unit: string;
}[] = [
  { key: "days", label: "Successful snapshots (days)", max: 36500, unit: "days" },
  {
    key: "snapshots",
    label: "Successful snapshots per watch (count)",
    max: 1000000,
    unit: "snapshots",
  },
  { key: "errors_days", label: "Failed checks (days)", max: 36500, unit: "days" },
  { key: "deliveries_days", label: "Alert deliveries (days)", max: 36500, unit: "days" },
  { key: "audit_days", label: "Audit entries (days)", max: 36500, unit: "days" },
];

function draftFromSettings(s: RetentionSettings): RetentionDraft {
  return {
    days: s.overrides.days != null ? String(s.overrides.days) : "",
    snapshots: s.overrides.snapshots != null ? String(s.overrides.snapshots) : "",
    errors_days: s.overrides.errors_days != null ? String(s.overrides.errors_days) : "",
    deliveries_days: s.overrides.deliveries_days != null ? String(s.overrides.deliveries_days) : "",
    audit_days: s.overrides.audit_days != null ? String(s.overrides.audit_days) : "",
  };
}

function previewPolicySentence(draft: RetentionDraft, defaults: RetentionPolicy): string {
  const resolve = (k: RetentionField) => {
    const raw = draft[k].trim();
    if (raw === "") return defaults[k];
    const n = Number(raw);
    return Number.isInteger(n) && n >= 0 ? n : defaults[k];
  };
  const days = resolve("days");
  const snaps = resolve("snapshots");
  const errors = resolve("errors_days");
  const deliveries = resolve("deliveries_days");
  const audit = resolve("audit_days");
  const dText = days === 0 ? "forever" : `for ${days} days`;
  const sText = snaps === 0 ? "with no count cap" : `and at most ${snaps} snapshots per watch`;
  const eText = errors === 0 ? "forever" : `for ${errors} days`;
  const delText = deliveries === 0 ? "forever" : `for ${deliveries} days`;
  const aText = audit === 0 ? "forever" : `for ${audit} days`;
  return `Keeps successful snapshots ${dText} ${sText}; failed checks ${eText}; alert deliveries ${delText}; audit entries ${aText}.`;
}

function AiStatusSection() {
  const ai = useAiStatus();
  return (
    <section className="card stack-sm" aria-labelledby="ai-status-h">
      <div className="row section-head">
        <h2 id="ai-status-h" className="section-title">
          AI change analysis
        </h2>
        <ExternalLink href={AI_DOCS_URL}>AI data handling docs</ExternalLink>
      </div>
      {ai.isPending ? (
        <Skeleton rows={3} label="Loading AI status" />
      ) : ai.isError ? (
        <ErrorState
          title="Could not load AI status"
          error={ai.error}
          onRetry={() => void ai.refetch()}
        />
      ) : (
        <>
          {ai.data.enabled && (ai.data.budget_exhausted || ai.data.budget_remaining === 0) ? (
            <div className="banner banner-warning" role="status">
              <strong>Daily AI call budget exhausted.</strong> New changes will not be analysed
              until the budget resets at 00:00 UTC. Heuristic severity and alerts are unaffected.
            </div>
          ) : null}
          <dl className="dl">
            <dt>Status</dt>
            <dd>
              {ai.data.enabled ? (
                <Badge tone="success">enabled</Badge>
              ) : (
                <Badge tone="neutral">disabled</Badge>
              )}
            </dd>
            <dt>Provider</dt>
            <dd className="mono">{ai.data.provider}</dd>
            {ai.data.model ? (
              <>
                <dt>Model</dt>
                <dd className="mono">{ai.data.model}</dd>
              </>
            ) : null}
            <dt>Daily call budget</dt>
            <dd>
              <span className="mono">
                {ai.data.calls_today} / {ai.data.daily_call_budget}
              </span>{" "}
              ({ai.data.budget_remaining} remaining; resets at 00:00 UTC)
            </dd>
            <dt>Next reset</dt>
            <dd>
              <Time value={ai.data.resets_at} mode="absolute" />
            </dd>
          </dl>
        </>
      )}
    </section>
  );
}

function PruneSummary({ report, title }: { report: PruneReport; title: string }) {
  return (
    <div className="banner banner-info stack-sm" role="status">
      <p>
        <strong>{title}</strong>
      </p>
      <p>
        {report.dry_run ? "Would remove" : "Removed"} {report.snapshots} snapshots,{" "}
        {report.error_snapshots} failed checks, {report.changes} changes, {report.deliveries}{" "}
        deliveries, and {report.audit_entries} audit entries ({formatBytes(report.bytes)}).
      </p>
      <p className="muted">
        Ran <Time value={report.started_at} mode="absolute" /> ({report.duration_ms} ms).
      </p>
    </div>
  );
}

function RetentionSection({ canEdit }: { canEdit: boolean }) {
  const retention = useRetentionSettings();
  const saveRetention = useUpdateRetentionSettings();
  const prune = usePrune();
  const toast = useToast();

  const [draft, setDraft] = useState<RetentionDraft | null>(null);
  const [fieldErrors, setFieldErrors] = useState<Partial<Record<RetentionField, string>>>({});
  const [dryRunReport, setDryRunReport] = useState<PruneReport | null>(null);
  const [confirmPrune, setConfirmPrune] = useState(false);

  if (retention.isPending) {
    return (
      <section className="card stack-sm" aria-labelledby="retention-h">
        <h2 id="retention-h" className="section-title">
          Retention &amp; pruning
        </h2>
        <Skeleton rows={4} label="Loading retention settings" />
      </section>
    );
  }
  if (retention.isError) {
    return (
      <section className="card stack-sm" aria-labelledby="retention-h">
        <h2 id="retention-h" className="section-title">
          Retention &amp; pruning
        </h2>
        <ErrorState
          title="Could not load retention settings"
          error={retention.error}
          onRetry={() => void retention.refetch()}
        />
      </section>
    );
  }

  const data = retention.data;
  const activeDraft = draft ?? draftFromSettings(data);

  function updateField(key: RetentionField, val: string) {
    setDraft({ ...activeDraft, [key]: val });
    setFieldErrors((prev) => ({ ...prev, [key]: undefined }));
  }

  function handleSave(e: SubmitEvent<HTMLFormElement>) {
    e.preventDefault();
    const errs: Partial<Record<RetentionField, string>> = {};
    const body: RetentionOverrides = {};
    for (const f of RETENTION_FIELDS) {
      const raw = activeDraft[f.key].trim();
      if (raw === "") {
        body[f.key] = null;
      } else if (!/^\d+$/.test(raw) || Number(raw) > f.max) {
        errs[f.key] = `Must be a whole number from 0 to ${f.max}`;
      } else {
        body[f.key] = Number(raw);
      }
    }
    setFieldErrors(errs);
    if (Object.keys(errs).length > 0) return;

    saveRetention.mutate(body, {
      onSuccess: () => {
        setDraft(null);
        toast.push({ tone: "success", message: "Retention settings saved." });
      },
      onError: (err) => {
        if (isApiError(err)) {
          const serverFields = err.fieldErrors();
          if (Object.keys(serverFields).length > 0) {
            setFieldErrors(serverFields);
            return;
          }
        }
        toast.push({
          tone: "error",
          message: `Could not save retention settings: ${err.message}`,
        });
      },
    });
  }

  return (
    <section className="card stack-sm" aria-labelledby="retention-h">
      <div className="row section-head">
        <h2 id="retention-h" className="section-title">
          Retention &amp; pruning
        </h2>
        <Link to="/storage">View storage usage</Link>
      </div>

      <p>{previewPolicySentence(activeDraft, data.defaults)}</p>

      {data.last_prune ? (
        <PruneSummary report={data.last_prune} title="Last prune run" />
      ) : (
        <div className="banner banner-warning" role="status">
          <strong>No prune run recorded yet.</strong> Run a dry run below to preview what the
          retention policy would free, or wait for the worker&apos;s scheduled prune.
        </div>
      )}

      <form className="stack-sm" noValidate onSubmit={handleSave}>
        <div className="retention-grid">
          {RETENTION_FIELDS.map((f) => (
            <Input
              key={f.key}
              label={f.label}
              hint={`Env default: ${data.defaults[f.key]} ${f.unit}. Blank inherits default; 0 means no limit.`}
              inputMode="numeric"
              placeholder={String(data.defaults[f.key])}
              disabled={!canEdit}
              error={fieldErrors[f.key]}
              value={activeDraft[f.key]}
              onChange={(e) => {
                updateField(f.key, e.target.value);
              }}
            />
          ))}
        </div>
        {canEdit ? (
          <div className="row">
            <Button type="submit" variant="primary" loading={saveRetention.isPending}>
              Save retention settings
            </Button>
            <Button
              loading={prune.isPending && !confirmPrune}
              onClick={() => {
                prune.mutate(true, {
                  onSuccess: (report) => {
                    setDryRunReport(report);
                  },
                  onError: (err) => {
                    toast.push({
                      tone: "error",
                      message: `Dry run failed: ${err.message}`,
                    });
                  },
                });
              }}
            >
              Preview prune (dry run)
            </Button>
            <Button
              variant="danger"
              onClick={() => {
                setConfirmPrune(true);
              }}
            >
              Prune now
            </Button>
          </div>
        ) : null}
      </form>

      {dryRunReport ? <PruneSummary report={dryRunReport} title="Dry run preview" /> : null}

      <ConfirmDialog
        open={confirmPrune}
        destructive
        title="Run prune now?"
        description={
          <p>
            This permanently deletes snapshots, reviewed changes, failed checks, alert deliveries,
            and audit entries outside the effective retention policy. The latest snapshot, trusted
            baselines, and unreviewed changes are always kept.
          </p>
        }
        confirmLabel="Prune now"
        pending={prune.isPending}
        onCancel={() => {
          setConfirmPrune(false);
        }}
        onConfirm={() => {
          prune.mutate(false, {
            onSuccess: (report) => {
              setConfirmPrune(false);
              setDryRunReport(null);
              toast.push({
                tone: "success",
                message: `Prune complete: freed ${formatBytes(report.bytes)}.`,
              });
            },
            onError: (err) => {
              setConfirmPrune(false);
              toast.push({ tone: "error", message: `Prune failed: ${err.message}` });
            },
          });
        }}
      />
    </section>
  );
}

export function SettingsPage() {
  useDocumentTitle("Settings");
  const config = useConfig();
  const session = useContext(SessionContext);
  const { preference, setPreference } = useTheme();
  const [manageTagsOpen, setManageTagsOpen] = useState(false);
  const canEdit = session?.role !== "viewer";

  return (
    <>
      <PageHeader title="Settings" />
      <div className="stack">
        <section className="card stack-sm" aria-labelledby="appearance-h">
          <h2 id="appearance-h" className="section-title">
            Appearance
          </h2>
          <Select
            label="Theme"
            hint="Stored in this browser only."
            value={preference}
            options={THEME_OPTIONS}
            onChange={(e) => {
              setPreference(e.target.value as ThemePreference);
            }}
          />
        </section>

        <AiStatusSection />

        <RetentionSection canEdit={canEdit} />

        <section className="card stack-sm" aria-labelledby="tools-h">
          <h2 id="tools-h" className="section-title">
            Workspace tools
          </h2>
          <div className="row">
            <Link to="/storage" variant="button">
              Storage usage
            </Link>
            <Link to="/import-export" variant="button">
              Import &amp; export
            </Link>
            {canEdit ? (
              <Button
                onClick={() => {
                  setManageTagsOpen(true);
                }}
              >
                Manage tags
              </Button>
            ) : null}
          </div>
        </section>

        <section className="card" aria-labelledby="runtime-h">
          <h2 id="runtime-h" className="section-title">
            Runtime configuration
          </h2>
          <dl className="dl">
            <dt>API base</dt>
            <dd className="mono">{config.apiBaseUrl}</dd>
            <dt>Authentication</dt>
            <dd>{session?.auth_mode ?? config.authMode}</dd>
            <dt>AI analysis</dt>
            <dd>{config.aiEnabled ? "Enabled" : "Disabled"}</dd>
            <dt>UI version</dt>
            <dd className="mono">
              {__APP_VERSION__} ({__BUILD_ID__})
            </dd>
          </dl>
        </section>

        <section className="card stack-sm" aria-labelledby="dev-h">
          <h2 id="dev-h" className="section-title">
            For contributors
          </h2>
          <p>
            <Link to="/catalogue">Component catalogue</Link>: every shared component and state.
          </p>
        </section>
      </div>

      <TagManagerDialog
        open={manageTagsOpen}
        onClose={() => {
          setManageTagsOpen(false);
        }}
      />
    </>
  );
}
