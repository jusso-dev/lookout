import { useContext, useState } from "react";
import { isApiError } from "../api/client";
import { triggerBrowserDownload } from "../api/transfer";
import {
  CHANGE_EXPORT_FORMATS,
  EXPORT_SECTIONS,
  type BulkFormat,
  type ChangeExportFormat,
  type ConflictPolicy,
  type ExportSection,
  type ImportItemStatus,
  type ImportJobSummary,
  type ImportReport,
  type ImportReportItem,
} from "../api/types";
import { Badge, type BadgeTone } from "../components/Badge";
import { Button } from "../components/Button";
import { Checkbox } from "../components/Checkbox";
import { Dialog } from "../components/Dialog";
import { EmptyState } from "../components/EmptyState";
import { ErrorState } from "../components/ErrorState";
import { Field } from "../components/Field";
import { Input } from "../components/Input";
import { Link } from "../components/Link";
import { PageHeader } from "../components/PageHeader";
import { Select } from "../components/Select";
import { Skeleton } from "../components/Skeleton";
import { Table, type Column } from "../components/Table";
import { Time } from "../components/Time";
import { useToast } from "../components/toast-context";
import { SessionContext } from "../features/auth/session-context";
import {
  useDownloadImportReport,
  useExportChangeHistory,
  useExportWorkspace,
  useImportJob,
  useImportJobs,
  useRunImport,
} from "../features/transfer/hooks";
import { useWatchList } from "../features/watches/hooks";
import { formatNumber, t, type MessageKey } from "../i18n";
import { INTERVAL_PRESETS } from "../lib/interval";
import { useDocumentTitle } from "../lib/useDocumentTitle";

type WizardSource = "lookout" | "changedetection" | "bulk";
type WizardStep = 1 | 2 | 3 | 4 | 5;
type StatusFilter = "all" | ImportItemStatus;

const SECTION_LABELS: Record<ExportSection, { label: string; hint: string }> = {
  watches: {
    label: t("transfer.section.watches.label"),
    hint: t("transfer.section.watches.hint"),
  },
  channels: {
    label: t("transfer.section.channels.label"),
    hint: t("transfer.section.channels.hint"),
  },
  tags: {
    label: t("transfer.section.tags.label"),
    hint: t("transfer.section.tags.hint"),
  },
  settings: {
    label: t("transfer.section.settings.label"),
    hint: t("transfer.section.settings.hint"),
  },
  history: {
    label: t("transfer.section.history.label"),
    hint: t("transfer.section.history.hint"),
  },
};

const CONFLICT_OPTIONS: { value: ConflictPolicy; label: string }[] = [
  { value: "skip", label: t("transfer.conflict.skip") },
  { value: "rename", label: t("transfer.conflict.rename") },
  { value: "overwrite", label: t("transfer.conflict.overwrite") },
];

const BULK_FORMAT_OPTIONS: { value: BulkFormat; label: string }[] = [
  { value: "list", label: t("transfer.bulkFormat.list") },
  { value: "csv", label: t("transfer.bulkFormat.csv") },
  { value: "opml", label: t("transfer.bulkFormat.opml") },
];

const STATUS_FILTER_OPTIONS: { value: StatusFilter; label: string }[] = [
  { value: "all", label: t("transfer.statusFilter.all") },
  { value: "mapped", label: t("transfer.statusFilter.mapped") },
  { value: "mapped_with_changes", label: t("transfer.statusFilter.mapped_with_changes") },
  { value: "skipped", label: t("transfer.statusFilter.skipped") },
];

const STEP_LABELS: { step: WizardStep; label: string }[] = [
  { step: 1, label: t("transfer.step.1") },
  { step: 2, label: t("transfer.step.2") },
  { step: 3, label: t("transfer.step.3") },
  { step: 4, label: t("transfer.step.4") },
  { step: 5, label: t("transfer.step.5") },
];

function statusTone(status: string): BadgeTone {
  if (status === "mapped") return "success";
  if (status === "mapped_with_changes") return "warning";
  return "neutral";
}

function formatImportError(err: unknown): string {
  if (!isApiError(err)) return t("transfer.errorGeneric");
  if (err.status === 413) {
    return t("transfer.errorTooLarge", { message: err.message });
  }
  if (err.status === 422) {
    return t("transfer.errorInvalid", { message: err.message });
  }
  const fields = err.fieldErrors();
  const fieldMsgs = Object.entries(fields).map(([k, v]) => `${k}: ${v}`);
  if (fieldMsgs.length > 0) return fieldMsgs.join("; ");
  return err.message;
}

const REPORT_STATUS_KEYS: Record<string, MessageKey> = {
  mapped: "transfer.statusFilter.mapped",
  mapped_with_changes: "transfer.statusFilter.mapped_with_changes",
  skipped: "transfer.statusFilter.skipped",
};

const REPORT_ACTION_KEYS: Record<string, MessageKey> = {
  create: "transfer.action.create",
  overwrite: "transfer.action.overwrite",
  none: "transfer.action.none",
};

function reportStatusLabel(status: string): string {
  const key = REPORT_STATUS_KEYS[status];
  return key ? t(key) : status.replaceAll("_", " ");
}

function reportActionLabel(action: string): string {
  const key = REPORT_ACTION_KEYS[action];
  return key ? t(key) : action;
}

function ReportTable({ report }: { report: ImportReport }) {
  const [filter, setFilter] = useState<StatusFilter>("all");
  const items = report.report.items;
  const visible = filter === "all" ? items : items.filter((i) => i.status === filter);

  const columns: Column<ImportReportItem>[] = [
    {
      key: "kind",
      label: t("channels.colKind"),
      header: t("channels.colKind"),
      cell: (item) => <code>{item.kind}</code>,
    },
    {
      key: "name",
      label: t("transfer.colItem"),
      header: t("transfer.colItem"),
      rowHeader: true,
      cell: (item) => (
        <div className="watch-cell">
          <span>{item.name}</span>
          {item.url && item.url !== item.name ? (
            <span className="truncate-url muted">{item.url}</span>
          ) : null}
        </div>
      ),
    },
    {
      key: "status",
      label: t("common.status"),
      header: t("common.status"),
      cell: (item) => (
        <Badge tone={statusTone(item.status)} srPrefix={t("common.statusPrefix")}>
          {reportStatusLabel(item.status)}
        </Badge>
      ),
    },
    {
      key: "action",
      label: t("transfer.colAction"),
      header: t("transfer.colAction"),
      cell: (item) => reportActionLabel(item.action),
    },
    {
      key: "reasons",
      label: t("transfer.colReasons"),
      header: t("transfer.colReasons"),
      cell: (item) =>
        item.reasons.length > 0 ? (
          <ul className="reason-list">
            {item.reasons.map((r, i) => (
              <li key={i}>{r}</li>
            ))}
          </ul>
        ) : (
          <span className="muted">{t("common.dash")}</span>
        ),
    },
  ];

  return (
    <div className="stack-sm">
      <div className="row summary-chips">
        <Badge tone="neutral">
          {t("transfer.chipTotal", { count: formatNumber(report.summary.total) })}
        </Badge>
        <Badge tone="success">
          {t("transfer.chipMapped", { count: formatNumber(report.summary.mapped) })}
        </Badge>
        <Badge tone="warning">
          {t("transfer.chipChanged", { count: formatNumber(report.summary.mapped_with_changes) })}
        </Badge>
        <Badge tone="neutral">
          {t("transfer.chipSkipped", { count: formatNumber(report.summary.skipped) })}
        </Badge>
        <Badge tone="info">
          {t("transfer.chipCreated", { count: formatNumber(report.summary.created) })}
        </Badge>
        {report.summary.overwritten > 0 ? (
          <Badge tone="info">
            {t("transfer.chipOverwritten", { count: formatNumber(report.summary.overwritten) })}
          </Badge>
        ) : null}
      </div>

      {report.report.warnings.length > 0 ? (
        <div className="banner banner-warning stack-sm" role="status">
          <strong>{t("transfer.warningsHeading")}</strong>
          <ul className="reason-list">
            {report.report.warnings.map((w, i) => (
              <li key={i}>{w}</li>
            ))}
          </ul>
        </div>
      ) : null}

      {items.length === 0 ? (
        <EmptyState title={t("transfer.nothingToImportTitle")} headingLevel={3}>
          {t("transfer.nothingToImportBody")}
        </EmptyState>
      ) : (
        <>
          <div className="filter-bar">
            <Select
              label={t("transfer.filterByStatus")}
              value={filter}
              options={STATUS_FILTER_OPTIONS}
              onChange={(e) => {
                setFilter(e.target.value as StatusFilter);
              }}
            />
          </div>
          {visible.length === 0 ? (
            <p className="muted">{t("transfer.noMatchingItems")}</p>
          ) : (
            <Table
              caption={t("transfer.importItemsCaption")}
              captionHidden
              columns={columns}
              rows={visible}
              rowKey={(item) => `${item.kind}-${item.index}-${item.name}`}
            />
          )}
        </>
      )}
    </div>
  );
}

function ExportPanel() {
  const [sections, setSections] = useState<ExportSection[]>([
    "watches",
    "channels",
    "tags",
    "settings",
  ]);
  const exportMut = useExportWorkspace();
  const toast = useToast();

  function toggleSection(sec: ExportSection, checked: boolean) {
    setSections((prev) =>
      checked ? Array.from(new Set([...prev, sec])) : prev.filter((s) => s !== sec),
    );
  }

  return (
    <section className="card stack-sm" aria-labelledby="export-h">
      <h2 id="export-h" className="section-title">
        {t("transfer.exportHeading")}
      </h2>
      <p className="muted">
        {t("transfer.exportIntroPrefix")} <code>lookout-export</code>{" "}
        {t("transfer.exportIntroSuffix")}
      </p>
      <div className="stack-sm">
        {EXPORT_SECTIONS.map((sec) => (
          <Checkbox
            key={sec}
            label={SECTION_LABELS[sec].label}
            hint={SECTION_LABELS[sec].hint}
            checked={sections.includes(sec)}
            onChange={(e) => {
              toggleSection(sec, e.target.checked);
            }}
          />
        ))}
      </div>
      <div>
        <Button
          variant="primary"
          disabled={sections.length === 0}
          loading={exportMut.isPending}
          onClick={() => {
            exportMut.mutate(sections, {
              onSuccess: (filename) => {
                toast.push({
                  tone: "success",
                  message: t("transfer.exportSuccess", { filename }),
                });
              },
              onError: (err) => {
                toast.push({
                  tone: "error",
                  message: t("transfer.exportFailed", { message: err.message }),
                });
              },
            });
          }}
        >
          {t("transfer.downloadExport")}
        </Button>
      </div>
    </section>
  );
}

const ALL_WATCHES = "__all__";

function ChangeHistoryExportPanel() {
  const watchesQuery = useWatchList(0);
  const exportMut = useExportChangeHistory();
  const toast = useToast();

  const [format, setFormat] = useState<ChangeExportFormat>("csv");
  const [watchId, setWatchId] = useState(ALL_WATCHES);
  const [sinceDate, setSinceDate] = useState("");
  const [untilDate, setUntilDate] = useState("");
  const [includeDiff, setIncludeDiff] = useState(true);

  const watchOptions = [
    { value: ALL_WATCHES, label: t("transfer.historyExport.allWatches") },
    ...(watchesQuery.data?.items ?? []).map((w) => ({
      value: w.id,
      label: w.name,
    })),
  ];

  const formatOptions = CHANGE_EXPORT_FORMATS.map((f) => ({
    value: f,
    label:
      f === "csv" ? t("transfer.historyExport.formatCsv") : t("transfer.historyExport.formatJson"),
  }));

  const dateRangeInvalid = Boolean(sinceDate && untilDate && sinceDate > untilDate);

  function handleExport() {
    if (dateRangeInvalid) return;
    exportMut.mutate(
      {
        format,
        watchId: watchId === ALL_WATCHES ? undefined : watchId,
        since: sinceDate ? `${sinceDate}T00:00:00Z` : undefined,
        until: untilDate ? `${untilDate}T23:59:59Z` : undefined,
        includeDiff,
      },
      {
        onSuccess: (filename) => {
          toast.push({
            tone: "success",
            message: t("transfer.historyExport.downloadedToast", { filename }),
          });
        },
        onError: (err) => {
          toast.push({
            tone: "error",
            message: t("transfer.historyExport.failedToast", { message: err.message }),
          });
        },
      },
    );
  }

  return (
    <section className="card stack-sm" aria-labelledby="change-export-h">
      <h2 id="change-export-h" className="section-title">
        {t("transfer.historyExport.heading")}
      </h2>
      <p className="muted">{t("transfer.historyExport.description")}</p>
      <div className="row">
        <Select
          id="change-export-watch"
          label={t("transfer.historyExport.watchLabel")}
          value={watchId}
          options={watchOptions}
          onChange={(e) => {
            setWatchId(e.target.value);
          }}
        />
        <Select
          id="change-export-format"
          label={t("transfer.historyExport.formatLabel")}
          value={format}
          options={formatOptions}
          onChange={(e) => {
            setFormat(e.target.value as ChangeExportFormat);
          }}
        />
      </div>
      <div className="row">
        <Input
          id="change-export-since"
          label={t("transfer.historyExport.sinceLabel")}
          type="date"
          value={sinceDate}
          onChange={(e) => {
            setSinceDate(e.target.value);
          }}
        />
        <Input
          id="change-export-until"
          label={t("transfer.historyExport.untilLabel")}
          type="date"
          value={untilDate}
          error={dateRangeInvalid ? t("transfer.historyExport.dateRangeError") : undefined}
          onChange={(e) => {
            setUntilDate(e.target.value);
          }}
        />
      </div>
      <Checkbox
        label={t("transfer.historyExport.includeDiffLabel")}
        hint={t("transfer.historyExport.includeDiffHint")}
        checked={includeDiff}
        onChange={(e) => {
          setIncludeDiff(e.target.checked);
        }}
      />
      <div>
        <Button
          variant="primary"
          disabled={dateRangeInvalid}
          loading={exportMut.isPending}
          onClick={handleExport}
        >
          {t("transfer.historyExport.download")}
        </Button>
      </div>
    </section>
  );
}

function ImportWizard() {
  const toast = useToast();
  const runImport = useRunImport();
  const downloadReport = useDownloadImportReport();

  const [step, setStep] = useState<WizardStep>(1);
  const [source, setSource] = useState<WizardSource>("lookout");
  const [file, setFile] = useState<File | null>(null);
  const [pastedText, setPastedText] = useState("");
  const [conflictPolicy, setConflictPolicy] = useState<ConflictPolicy>("skip");
  const [bulkFormat, setBulkFormat] = useState<BulkFormat>("list");
  const [bulkInterval, setBulkInterval] = useState("3600");
  const [bulkTags, setBulkTags] = useState("");
  const [inputError, setInputError] = useState<string | null>(null);
  const [previewReport, setPreviewReport] = useState<ImportReport | null>(null);
  const [finalReport, setFinalReport] = useState<ImportReport | null>(null);

  function buildPayload() {
    if (source === "bulk") {
      const tags = bulkTags
        .split(",")
        .map((t) => t.trim())
        .filter(Boolean);
      return {
        source: "bulk" as const,
        input: {
          format: bulkFormat,
          content: pastedText,
          interval_secs: Number(bulkInterval) || 3600,
          tags,
        },
      };
    }
    const payload: Blob | string = file ?? pastedText;
    return {
      source,
      payload,
      conflictPolicy,
    };
  }

  function hasInput(): boolean {
    if (source === "bulk") return pastedText.trim().length > 0;
    return Boolean(file) || pastedText.trim().length > 0;
  }

  function runPreview() {
    if (!hasInput()) {
      setInputError(
        source === "bulk" ? t("transfer.bulkInputRequired") : t("transfer.fileInputRequired"),
      );
      return;
    }
    setInputError(null);
    const req = buildPayload();
    runImport.mutate(
      req.source === "bulk"
        ? { source: "bulk", input: req.input, dryRun: true }
        : {
            source: req.source,
            payload: req.payload,
            conflictPolicy: req.conflictPolicy,
            dryRun: true,
          },
      {
        onSuccess: (report) => {
          setPreviewReport(report);
          setStep(3);
        },
        onError: (err) => {
          setInputError(formatImportError(err));
        },
      },
    );
  }

  function runRealImport() {
    setInputError(null);
    const req = buildPayload();
    runImport.mutate(
      req.source === "bulk"
        ? { source: "bulk", input: req.input, dryRun: false }
        : {
            source: req.source,
            payload: req.payload,
            conflictPolicy: req.conflictPolicy,
            dryRun: false,
          },
      {
        onSuccess: (report) => {
          setFinalReport(report);
          setStep(5);
          toast.push({
            tone: "success",
            message: t("transfer.importFinishedToast", {
              created: formatNumber(report.summary.created),
              overwritten: formatNumber(report.summary.overwritten),
              skipped: formatNumber(report.summary.skipped),
            }),
          });
        },
        onError: (err) => {
          const msg = formatImportError(err);
          setInputError(msg);
          toast.push({ tone: "error", message: t("transfer.importFailedToast", { message: msg }) });
        },
      },
    );
  }

  function resetWizard() {
    setStep(1);
    setFile(null);
    setPastedText("");
    setInputError(null);
    setPreviewReport(null);
    setFinalReport(null);
  }

  function handleDownloadFinal() {
    if (!finalReport) return;
    downloadReport.mutate(finalReport.id, {
      onError: () => {
        // Fallback to client-side JSON download if server job download fails
        const blob = new Blob([JSON.stringify(finalReport, null, 2)], {
          type: "application/json",
        });
        triggerBrowserDownload(blob, `lookout-import-${finalReport.id}.json`);
      },
    });
  }

  return (
    <section className="card stack" aria-labelledby="import-h">
      <h2 id="import-h" className="section-title">
        {t("transfer.wizardHeading")}
      </h2>

      <ol className="stepper" aria-label={t("transfer.stepsAria")}>
        {STEP_LABELS.map((s) => (
          <li
            key={s.step}
            className={
              s.step === step
                ? "stepper-item stepper-active"
                : s.step < step
                  ? "stepper-item stepper-done"
                  : "stepper-item"
            }
            aria-current={s.step === step ? "step" : undefined}
          >
            {s.label}
          </li>
        ))}
      </ol>

      {step === 1 ? (
        <div className="stack-sm">
          <fieldset className="source-fieldset stack-sm">
            <legend className="field-label">{t("transfer.chooseSourceLegend")}</legend>
            <label className="source-option">
              <input
                type="radio"
                name="import-source"
                value="lookout"
                checked={source === "lookout"}
                onChange={() => {
                  setSource("lookout");
                }}
              />
              <span>
                <strong>{t("transfer.sourceLookoutName")}</strong>{" "}
                {t("transfer.sourceLookoutPrefix")} <code>lookout-export</code>{" "}
                {t("transfer.sourceLookoutSuffix")}
              </span>
            </label>
            <label className="source-option">
              <input
                type="radio"
                name="import-source"
                value="changedetection"
                checked={source === "changedetection"}
                onChange={() => {
                  setSource("changedetection");
                }}
              />
              <span>
                <strong>{t("transfer.sourceCdName")}</strong> {t("transfer.sourceCdPrefix")}{" "}
                <code>url-watches.json</code> {t("transfer.sourceCdMiddle")} <code>.zip</code>.
              </span>
            </label>
            <label className="source-option">
              <input
                type="radio"
                name="import-source"
                value="bulk"
                checked={source === "bulk"}
                onChange={() => {
                  setSource("bulk");
                }}
              />
              <span>
                <strong>{t("transfer.sourceBulkName")}</strong> {t("transfer.sourceBulkBody")}
              </span>
            </label>
          </fieldset>
          <div>
            <Button
              variant="primary"
              onClick={() => {
                setInputError(null);
                setStep(2);
              }}
            >
              {t("common.continue")}
            </Button>
          </div>
        </div>
      ) : null}

      {step === 2 ? (
        <div className="stack-sm">
          {inputError ? (
            <div className="banner banner-danger" role="alert">
              {inputError}
            </div>
          ) : null}

          {source === "bulk" ? (
            <>
              <Select
                label={t("transfer.bulkFormatLabel")}
                value={bulkFormat}
                options={BULK_FORMAT_OPTIONS}
                onChange={(e) => {
                  setBulkFormat(e.target.value as BulkFormat);
                }}
              />
              <Select
                label={t("transfer.defaultIntervalLabel")}
                value={bulkInterval}
                options={INTERVAL_PRESETS.map((p) => ({ value: p.value, label: p.label }))}
                onChange={(e) => {
                  setBulkInterval(e.target.value);
                }}
              />
              <Input
                label={t("transfer.defaultTagsLabel")}
                hint={t("transfer.defaultTagsHint")}
                placeholder={t("transfer.defaultTagsPlaceholder")}
                value={bulkTags}
                onChange={(e) => {
                  setBulkTags(e.target.value);
                }}
              />
              <Field
                id="bulk-content"
                label={t("transfer.bulkContentLabel")}
                required
                hint={t("transfer.bulkContentHint")}
              >
                {(props) => (
                  <textarea
                    {...props}
                    className="textarea mono"
                    rows={6}
                    placeholder="https://example.com/"
                    value={pastedText}
                    onChange={(e) => {
                      setPastedText(e.target.value);
                      setInputError(null);
                    }}
                  />
                )}
              </Field>
              <Field id="bulk-file" label={t("transfer.loadFromFile")}>
                {(props) => (
                  <input
                    {...props}
                    type="file"
                    accept=".txt,.csv,.opml,.xml"
                    onChange={(e) => {
                      const f = e.target.files?.[0];
                      if (!f) return;
                      void f.text().then((txt) => {
                        setPastedText(txt);
                        setInputError(null);
                      });
                    }}
                  />
                )}
              </Field>
            </>
          ) : (
            <>
              <Select
                label={t("transfer.conflictPolicyLabel")}
                hint={t("transfer.conflictPolicyHint")}
                value={conflictPolicy}
                options={CONFLICT_OPTIONS}
                onChange={(e) => {
                  setConflictPolicy(e.target.value as ConflictPolicy);
                }}
              />
              <Field
                id="import-file"
                label={
                  source === "lookout" ? t("transfer.lookoutFileLabel") : t("transfer.cdFileLabel")
                }
              >
                {(props) => (
                  <input
                    {...props}
                    type="file"
                    accept={source === "lookout" ? ".json,application/json" : ".json,.zip"}
                    onChange={(e) => {
                      setFile(e.target.files?.[0] ?? null);
                      setInputError(null);
                    }}
                  />
                )}
              </Field>
              <Field
                id="import-paste"
                label={t("transfer.pasteJsonLabel")}
                hint={t("transfer.pasteJsonHint")}
              >
                {(props) => (
                  <textarea
                    {...props}
                    className="textarea mono"
                    rows={5}
                    placeholder='{"format": "lookout-export", "schema_version": 1, "watches": []}'
                    value={pastedText}
                    onChange={(e) => {
                      setPastedText(e.target.value);
                      setInputError(null);
                    }}
                  />
                )}
              </Field>
            </>
          )}

          <div className="row">
            <Button
              onClick={() => {
                setStep(1);
              }}
            >
              {t("common.back")}
            </Button>
            <Button variant="primary" loading={runImport.isPending} onClick={runPreview}>
              {t("transfer.previewButton")}
            </Button>
          </div>
        </div>
      ) : null}

      {step === 3 && previewReport ? (
        <div className="stack-sm">
          <p className="muted">{t("transfer.dryRunCompleteNotice")}</p>
          <ReportTable report={previewReport} />
          <div className="row">
            <Button
              onClick={() => {
                setStep(2);
              }}
            >
              {t("common.back")}
            </Button>
            <Button
              variant="primary"
              disabled={previewReport.summary.created + previewReport.summary.overwritten === 0}
              onClick={() => {
                setInputError(null);
                setStep(4);
              }}
            >
              {t("transfer.proceedToConfirm")}
            </Button>
          </div>
        </div>
      ) : null}

      {step === 4 && previewReport ? (
        <div className="stack-sm">
          {inputError ? (
            <div className="banner banner-danger" role="alert">
              {inputError}
            </div>
          ) : null}
          <div className="banner banner-warning" role="status">
            <strong>{t("transfer.confirmHeading")}</strong>
            <p>
              {t("transfer.confirmBodyPrefix", {
                created: formatNumber(previewReport.summary.created),
                overwritten: formatNumber(previewReport.summary.overwritten),
                skipped: formatNumber(previewReport.summary.skipped),
              })}{" "}
              <code>{previewReport.conflict_policy}</code>
              {t("transfer.confirmBodySuffix")}
            </p>
          </div>
          <div className="row">
            <Button
              disabled={runImport.isPending}
              onClick={() => {
                setStep(3);
              }}
            >
              {t("transfer.backToPreview")}
            </Button>
            <Button variant="primary" loading={runImport.isPending} onClick={runRealImport}>
              {t("transfer.runImport")}
            </Button>
          </div>
        </div>
      ) : null}

      {step === 5 && finalReport ? (
        <div className="stack-sm">
          <div className="banner banner-info" role="status">
            <strong>{t("transfer.completeLead")}</strong> {t("transfer.jobIdLabel")}{" "}
            <code>{finalReport.id}</code>.
          </div>
          <ReportTable report={finalReport} />
          <div className="row">
            <Button loading={downloadReport.isPending} onClick={handleDownloadFinal}>
              {t("transfer.downloadReport")}
            </Button>
            <Link to="/watches" variant="button" className="btn-primary">
              {t("queue.emptyAction")}
            </Link>
            <Button onClick={resetWizard}>{t("transfer.startAnother")}</Button>
          </div>
        </div>
      ) : null}
    </section>
  );
}

function RecentImportJobs() {
  const jobsQuery = useImportJobs();
  const [selectedJobId, setSelectedJobId] = useState<string | null>(null);
  const jobDetail = useImportJob(selectedJobId);
  const downloadReport = useDownloadImportReport();
  const toast = useToast();

  const columns: Column<ImportJobSummary>[] = [
    {
      key: "created_at",
      label: t("transfer.colDate"),
      header: t("transfer.colDate"),
      rowHeader: true,
      cell: (j) => <Time value={j.created_at} mode="absolute" />,
    },
    {
      key: "source",
      label: t("transfer.colSource"),
      header: t("transfer.colSource"),
      cell: (j) => (
        <span className="row">
          <code>{j.source}</code>
          {j.dry_run ? (
            <Badge tone="neutral">{t("transfer.dryRunBadge")}</Badge>
          ) : (
            <Badge tone="info">{t("transfer.appliedBadge")}</Badge>
          )}
        </span>
      ),
    },
    {
      key: "summary",
      label: t("transfer.colSummary"),
      header: t("transfer.colSummary"),
      cell: (j) =>
        t("transfer.jobSummary", {
          created: formatNumber(j.summary.created),
          overwritten: formatNumber(j.summary.overwritten),
          skipped: formatNumber(j.summary.skipped),
        }),
    },
    {
      key: "actions",
      label: t("common.actions"),
      header: t("common.actions"),
      cell: (j) => (
        <span className="row">
          <Button
            size="sm"
            onClick={() => {
              setSelectedJobId(j.id);
            }}
          >
            {t("transfer.viewReport")}
          </Button>
          <Button
            size="sm"
            loading={downloadReport.isPending}
            onClick={() => {
              downloadReport.mutate(j.id, {
                onError: (err) => {
                  toast.push({
                    tone: "error",
                    message: t("transfer.downloadReportFailed", { message: err.message }),
                  });
                },
              });
            }}
          >
            {t("common.download")}
          </Button>
        </span>
      ),
    },
  ];

  return (
    <section className="card stack-sm" aria-labelledby="jobs-h">
      <h2 id="jobs-h" className="section-title">
        {t("transfer.recentJobsHeading")}
      </h2>
      {jobsQuery.isPending ? (
        <Skeleton rows={3} label={t("transfer.loadingJobs")} />
      ) : jobsQuery.isError ? (
        <ErrorState
          title={t("transfer.jobsErrorTitle")}
          error={jobsQuery.error}
          onRetry={() => void jobsQuery.refetch()}
        />
      ) : jobsQuery.data.length === 0 ? (
        <p className="muted">{t("transfer.noJobsYet")}</p>
      ) : (
        <Table
          caption={t("transfer.recentJobsHeading")}
          captionHidden
          columns={columns}
          rows={jobsQuery.data}
          rowKey={(j) => j.id}
        />
      )}

      <Dialog
        open={Boolean(selectedJobId)}
        title={t("transfer.reportDialogTitle")}
        onClose={() => {
          setSelectedJobId(null);
        }}
        footer={
          <Button
            onClick={() => {
              setSelectedJobId(null);
            }}
          >
            {t("common.close")}
          </Button>
        }
      >
        {jobDetail.isPending ? (
          <Skeleton rows={4} label={t("transfer.loadingReport")} />
        ) : jobDetail.isError ? (
          <ErrorState
            title={t("transfer.reportErrorTitle")}
            error={jobDetail.error}
            onRetry={() => void jobDetail.refetch()}
          />
        ) : (
          <ReportTable report={jobDetail.data} />
        )}
      </Dialog>
    </section>
  );
}

export function ImportExportPage() {
  useDocumentTitle(t("transfer.title"));
  const session = useContext(SessionContext);
  const canEdit = session?.role !== "viewer";

  return (
    <>
      <PageHeader title={t("transfer.title")} description={t("transfer.description")} />
      <div className="stack">
        <ExportPanel />
        <ChangeHistoryExportPanel />
        {canEdit ? (
          <ImportWizard />
        ) : (
          <section className="card" aria-labelledby="import-ro-h">
            <h2 id="import-ro-h" className="section-title">
              {t("transfer.importReadOnlyHeading")}
            </h2>
            <p className="muted">{t("transfer.importReadOnlyBody")}</p>
          </section>
        )}
        <RecentImportJobs />
      </div>
    </>
  );
}
