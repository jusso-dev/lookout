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
import { formatNumber, t, type MessageKey } from "../i18n";
import { formatBytes } from "../lib/format";
import { useDocumentTitle } from "../lib/useDocumentTitle";
import { useTheme, type ThemePreference } from "../theme/theme-context";

const THEME_OPTIONS = [
  { value: "system", label: t("settings.themeMatchSystem") },
  { value: "light", label: t("app.themeLight") },
  { value: "dark", label: t("app.themeDark") },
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
  labelKey: MessageKey;
  max: number;
  unitKey: MessageKey;
}[] = [
  {
    key: "days",
    labelKey: "settings.retention.daysLabel",
    max: 36500,
    unitKey: "settings.retention.unitDays",
  },
  {
    key: "snapshots",
    labelKey: "settings.retention.snapshotsLabel",
    max: 1000000,
    unitKey: "settings.retention.unitSnapshots",
  },
  {
    key: "errors_days",
    labelKey: "settings.retention.errorsDaysLabel",
    max: 36500,
    unitKey: "settings.retention.unitDays",
  },
  {
    key: "deliveries_days",
    labelKey: "settings.retention.deliveriesDaysLabel",
    max: 36500,
    unitKey: "settings.retention.unitDays",
  },
  {
    key: "audit_days",
    labelKey: "settings.retention.auditDaysLabel",
    max: 36500,
    unitKey: "settings.retention.unitDays",
  },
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
  const fmtDays = (n: number) =>
    n === 0
      ? t("settings.retention.forever")
      : t("settings.retention.forDays", { count: formatNumber(n) });
  return t("settings.retention.policySentence", {
    days: fmtDays(days),
    snapshots:
      snaps === 0
        ? t("settings.retention.noCountCap")
        : t("settings.retention.maxSnapshots", { count: formatNumber(snaps) }),
    errors: fmtDays(errors),
    deliveries: fmtDays(deliveries),
    audit: fmtDays(audit),
  });
}

function AiStatusSection() {
  const ai = useAiStatus();
  return (
    <section className="card stack-sm" aria-labelledby="ai-status-h">
      <div className="row section-head">
        <h2 id="ai-status-h" className="section-title">
          {t("settings.aiHeading")}
        </h2>
        <ExternalLink href={AI_DOCS_URL}>{t("settings.aiDocsLink")}</ExternalLink>
      </div>
      {ai.isPending ? (
        <Skeleton rows={3} label={t("settings.loadingAi")} />
      ) : ai.isError ? (
        <ErrorState
          title={t("settings.aiErrorTitle")}
          error={ai.error}
          onRetry={() => void ai.refetch()}
        />
      ) : (
        <>
          {ai.data.enabled && (ai.data.budget_exhausted || ai.data.budget_remaining === 0) ? (
            <div className="banner banner-warning" role="status">
              <strong>{t("settings.aiBudgetExhaustedLead")}</strong>{" "}
              {t("settings.aiBudgetExhaustedBody")}
            </div>
          ) : null}
          <dl className="dl">
            <dt>{t("common.status")}</dt>
            <dd>
              {ai.data.enabled ? (
                <Badge tone="success">{t("common.enabledLower")}</Badge>
              ) : (
                <Badge tone="neutral">{t("common.disabledLower")}</Badge>
              )}
            </dd>
            <dt>{t("settings.aiProvider")}</dt>
            <dd className="mono">{ai.data.provider}</dd>
            {ai.data.model ? (
              <>
                <dt>{t("settings.aiModel")}</dt>
                <dd className="mono">{ai.data.model}</dd>
              </>
            ) : null}
            <dt>{t("settings.aiDailyBudget")}</dt>
            <dd>
              <span className="mono">
                {t("settings.aiBudgetUsage", {
                  used: formatNumber(ai.data.calls_today),
                  total: formatNumber(ai.data.daily_call_budget),
                })}
              </span>{" "}
              {t("settings.aiBudgetRemaining", {
                remaining: formatNumber(ai.data.budget_remaining),
              })}
            </dd>
            <dt>{t("settings.aiNextReset")}</dt>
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
  const params = {
    snapshots: formatNumber(report.snapshots),
    errors: formatNumber(report.error_snapshots),
    changes: formatNumber(report.changes),
    deliveries: formatNumber(report.deliveries),
    audit: formatNumber(report.audit_entries),
    bytes: formatBytes(report.bytes),
  };
  return (
    <div className="banner banner-info stack-sm" role="status">
      <p>
        <strong>{title}</strong>
      </p>
      <p>
        {report.dry_run
          ? t("settings.retention.pruneSummaryWould", params)
          : t("settings.retention.pruneSummaryRemoved", params)}
      </p>
      <p className="muted">
        {t("settings.retention.pruneRanPrefix")} <Time value={report.started_at} mode="absolute" />{" "}
        {t("settings.retention.pruneDurationSuffix", {
          durationMs: formatNumber(report.duration_ms),
        })}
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
          {t("settings.retentionHeading")}
        </h2>
        <Skeleton rows={4} label={t("settings.loadingRetention")} />
      </section>
    );
  }
  if (retention.isError) {
    return (
      <section className="card stack-sm" aria-labelledby="retention-h">
        <h2 id="retention-h" className="section-title">
          {t("settings.retentionHeading")}
        </h2>
        <ErrorState
          title={t("settings.retentionErrorTitle")}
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
        errs[f.key] = t("settings.retention.fieldRangeError", { max: formatNumber(f.max) });
      } else {
        body[f.key] = Number(raw);
      }
    }
    setFieldErrors(errs);
    if (Object.keys(errs).length > 0) return;

    saveRetention.mutate(body, {
      onSuccess: () => {
        setDraft(null);
        toast.push({ tone: "success", message: t("settings.retention.savedToast") });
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
          message: t("settings.retention.saveFailed", { message: err.message }),
        });
      },
    });
  }

  return (
    <section className="card stack-sm" aria-labelledby="retention-h">
      <div className="row section-head">
        <h2 id="retention-h" className="section-title">
          {t("settings.retentionHeading")}
        </h2>
        <Link to="/storage">{t("settings.viewStorageUsage")}</Link>
      </div>

      <p>{previewPolicySentence(activeDraft, data.defaults)}</p>

      {data.last_prune ? (
        <PruneSummary report={data.last_prune} title={t("settings.retention.lastPruneTitle")} />
      ) : (
        <div className="banner banner-warning" role="status">
          <strong>{t("settings.retention.noPruneLead")}</strong>{" "}
          {t("settings.retention.noPruneBody")}
        </div>
      )}

      <form className="stack-sm" noValidate onSubmit={handleSave}>
        <div className="retention-grid">
          {RETENTION_FIELDS.map((f) => (
            <Input
              key={f.key}
              label={t(f.labelKey)}
              hint={t("settings.retention.fieldHint", {
                value: formatNumber(data.defaults[f.key]),
                unit: t(f.unitKey),
              })}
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
              {t("settings.retention.saveButton")}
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
                      message: t("settings.retention.dryRunFailed", { message: err.message }),
                    });
                  },
                });
              }}
            >
              {t("settings.retention.previewPrune")}
            </Button>
            <Button
              variant="danger"
              onClick={() => {
                setConfirmPrune(true);
              }}
            >
              {t("settings.retention.pruneNow")}
            </Button>
          </div>
        ) : null}
      </form>

      {dryRunReport ? (
        <PruneSummary report={dryRunReport} title={t("settings.retention.dryRunTitle")} />
      ) : null}

      <ConfirmDialog
        open={confirmPrune}
        destructive
        title={t("settings.retention.pruneConfirmTitle")}
        description={<p>{t("settings.retention.pruneConfirmBody")}</p>}
        confirmLabel={t("settings.retention.pruneNow")}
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
                message: t("settings.retention.pruneCompleteToast", {
                  bytes: formatBytes(report.bytes),
                }),
              });
            },
            onError: (err) => {
              setConfirmPrune(false);
              toast.push({
                tone: "error",
                message: t("settings.retention.pruneFailed", { message: err.message }),
              });
            },
          });
        }}
      />
    </section>
  );
}

export function SettingsPage() {
  useDocumentTitle(t("settings.title"));
  const config = useConfig();
  const session = useContext(SessionContext);
  const { preference, setPreference } = useTheme();
  const [manageTagsOpen, setManageTagsOpen] = useState(false);
  const canEdit = session?.role !== "viewer";

  return (
    <>
      <PageHeader title={t("settings.title")} />
      <div className="stack">
        <section className="card stack-sm" aria-labelledby="appearance-h">
          <h2 id="appearance-h" className="section-title">
            {t("settings.appearanceHeading")}
          </h2>
          <Select
            label={t("app.themeLabel")}
            hint={t("settings.themeHint")}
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
            {t("settings.toolsHeading")}
          </h2>
          <div className="row">
            <Link to="/storage" variant="button">
              {t("settings.storageUsageLink")}
            </Link>
            <Link to="/import-export" variant="button">
              {t("settings.importExportLink")}
            </Link>
            {canEdit ? (
              <Button
                onClick={() => {
                  setManageTagsOpen(true);
                }}
              >
                {t("watches.manageTags")}
              </Button>
            ) : null}
          </div>
        </section>

        <section className="card" aria-labelledby="runtime-h">
          <h2 id="runtime-h" className="section-title">
            {t("settings.runtimeHeading")}
          </h2>
          <dl className="dl">
            <dt>{t("settings.apiBase")}</dt>
            <dd className="mono">{config.apiBaseUrl}</dd>
            <dt>{t("settings.authentication")}</dt>
            <dd>{session?.auth_mode ?? config.authMode}</dd>
            <dt>{t("watchDetail.aiAnalysis")}</dt>
            <dd>{config.aiEnabled ? t("common.enabled") : t("common.disabled")}</dd>
            <dt>{t("settings.uiVersion")}</dt>
            <dd className="mono">
              {__APP_VERSION__} ({__BUILD_ID__})
            </dd>
          </dl>
        </section>

        <section className="card stack-sm" aria-labelledby="dev-h">
          <h2 id="dev-h" className="section-title">
            {t("settings.contributorsHeading")}
          </h2>
          <p>
            <Link to="/catalogue">{t("settings.catalogueLink")}</Link>
            {t("settings.catalogueSuffix")}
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
