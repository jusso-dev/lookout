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
import { INTERVAL_PRESETS } from "../lib/interval";
import { useDocumentTitle } from "../lib/useDocumentTitle";

type WizardSource = "lookout" | "changedetection" | "bulk";
type WizardStep = 1 | 2 | 3 | 4 | 5;
type StatusFilter = "all" | ImportItemStatus;

const SECTION_LABELS: Record<ExportSection, { label: string; hint: string }> = {
  watches: {
    label: "Watches",
    hint: "Watch URLs, filters, schedules, and non-secret request options.",
  },
  channels: { label: "Alert channels", hint: "Webhook channels without signing secrets." },
  tags: { label: "Tags", hint: "Tag names and palette colours." },
  settings: { label: "Retention settings", hint: "Instance retention overrides (admins only)." },
  history: {
    label: "Change history",
    hint: "Change metadata and diffs for archival (never re-imported).",
  },
};

const CONFLICT_OPTIONS: { value: ConflictPolicy; label: string }[] = [
  { value: "skip", label: "Skip existing watches (default)" },
  { value: "rename", label: 'Create duplicate as "(imported)"' },
  { value: "overwrite", label: "Overwrite existing watch configuration" },
];

const BULK_FORMAT_OPTIONS: { value: BulkFormat; label: string }[] = [
  { value: "list", label: "URL list (one per line)" },
  { value: "csv", label: "CSV (url, name, interval, tags)" },
  { value: "opml", label: "OPML outline file" },
];

const STATUS_FILTER_OPTIONS: { value: StatusFilter; label: string }[] = [
  { value: "all", label: "All items" },
  { value: "mapped", label: "Mapped" },
  { value: "mapped_with_changes", label: "Mapped with changes" },
  { value: "skipped", label: "Skipped" },
];

const STEP_LABELS: { step: WizardStep; label: string }[] = [
  { step: 1, label: "1. Source" },
  { step: 2, label: "2. Upload / Input" },
  { step: 3, label: "3. Preview" },
  { step: 4, label: "4. Confirm" },
  { step: 5, label: "5. Results" },
];

function statusTone(status: string): BadgeTone {
  if (status === "mapped") return "success";
  if (status === "mapped_with_changes") return "warning";
  return "neutral";
}

function formatImportError(err: unknown): string {
  if (!isApiError(err)) return "The import request failed.";
  if (err.status === 413) {
    return `File is too large: ${err.message}`;
  }
  if (err.status === 422) {
    return `Invalid import file: ${err.message}`;
  }
  const fields = err.fieldErrors();
  const fieldMsgs = Object.entries(fields).map(([k, v]) => `${k}: ${v}`);
  if (fieldMsgs.length > 0) return fieldMsgs.join("; ");
  return err.message;
}

function ReportTable({ report }: { report: ImportReport }) {
  const [filter, setFilter] = useState<StatusFilter>("all");
  const items = report.report.items;
  const visible = filter === "all" ? items : items.filter((i) => i.status === filter);

  const columns: Column<ImportReportItem>[] = [
    {
      key: "kind",
      label: "Kind",
      header: "Kind",
      cell: (item) => <code>{item.kind}</code>,
    },
    {
      key: "name",
      label: "Item",
      header: "Item",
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
      label: "Status",
      header: "Status",
      cell: (item) => (
        <Badge tone={statusTone(item.status)} srPrefix="Status:">
          {item.status.replaceAll("_", " ")}
        </Badge>
      ),
    },
    {
      key: "action",
      label: "Action",
      header: "Action",
      cell: (item) => item.action,
    },
    {
      key: "reasons",
      label: "Notes / reasons",
      header: "Notes / reasons",
      cell: (item) =>
        item.reasons.length > 0 ? (
          <ul className="reason-list">
            {item.reasons.map((r, i) => (
              <li key={i}>{r}</li>
            ))}
          </ul>
        ) : (
          <span className="muted">-</span>
        ),
    },
  ];

  return (
    <div className="stack-sm">
      <div className="row summary-chips">
        <Badge tone="neutral">Total: {report.summary.total}</Badge>
        <Badge tone="success">Mapped: {report.summary.mapped}</Badge>
        <Badge tone="warning">Changed: {report.summary.mapped_with_changes}</Badge>
        <Badge tone="neutral">Skipped: {report.summary.skipped}</Badge>
        <Badge tone="info">Created: {report.summary.created}</Badge>
        {report.summary.overwritten > 0 ? (
          <Badge tone="info">Overwritten: {report.summary.overwritten}</Badge>
        ) : null}
      </div>

      {report.report.warnings.length > 0 ? (
        <div className="banner banner-warning stack-sm" role="status">
          <strong>Warnings</strong>
          <ul className="reason-list">
            {report.report.warnings.map((w, i) => (
              <li key={i}>{w}</li>
            ))}
          </ul>
        </div>
      ) : null}

      {items.length === 0 ? (
        <EmptyState title="Nothing to import" headingLevel={3}>
          The uploaded input contained no watches, channels, tags, or settings to import.
        </EmptyState>
      ) : (
        <>
          <div className="filter-bar">
            <Select
              label="Filter items by status"
              value={filter}
              options={STATUS_FILTER_OPTIONS}
              onChange={(e) => {
                setFilter(e.target.value as StatusFilter);
              }}
            />
          </div>
          {visible.length === 0 ? (
            <p className="muted">No items match the selected filter.</p>
          ) : (
            <Table
              caption="Import items"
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
        Export workspace
      </h2>
      <p className="muted">
        Download a <code>lookout-export</code> JSON file. Secrets (channel signing keys, request
        header values, request bodies, passwords, and API tokens) are never exported.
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
                toast.push({ tone: "success", message: `Export downloaded (${filename}).` });
              },
              onError: (err) => {
                toast.push({
                  tone: "error",
                  message: `Could not export workspace: ${err.message}`,
                });
              },
            });
          }}
        >
          Download export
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
    { value: ALL_WATCHES, label: "All watches" },
    ...(watchesQuery.data?.items ?? []).map((w) => ({
      value: w.id,
      label: w.name,
    })),
  ];

  const formatOptions = CHANGE_EXPORT_FORMATS.map((f) => ({
    value: f,
    label: f === "csv" ? "CSV (spreadsheet-safe)" : "JSON",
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
            message: `Change history downloaded (${filename}).`,
          });
        },
        onError: (err) => {
          toast.push({
            tone: "error",
            message: `Could not export change history: ${err.message}`,
          });
        },
      },
    );
  }

  return (
    <section className="card stack-sm" aria-labelledby="change-export-h">
      <h2 id="change-export-h" className="section-title">
        Export change history
      </h2>
      <p className="muted">
        Stream detected changes as CSV or JSON for auditing and reporting. CSV cells are protected
        against spreadsheet formula injection.
      </p>
      <div className="row">
        <Select
          id="change-export-watch"
          label="Watch"
          value={watchId}
          options={watchOptions}
          onChange={(e) => {
            setWatchId(e.target.value);
          }}
        />
        <Select
          id="change-export-format"
          label="Format"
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
          label="From date (UTC)"
          type="date"
          value={sinceDate}
          onChange={(e) => {
            setSinceDate(e.target.value);
          }}
        />
        <Input
          id="change-export-until"
          label="To date (UTC)"
          type="date"
          value={untilDate}
          error={dateRangeInvalid ? "End date must be on or after start date" : undefined}
          onChange={(e) => {
            setUntilDate(e.target.value);
          }}
        />
      </div>
      <Checkbox
        label="Include unified diffs"
        hint="Uncheck for a compact metadata-only audit log."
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
          Download change history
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
        source === "bulk"
          ? "Paste URLs, CSV rows, or OPML content before previewing."
          : "Choose a file or paste export JSON before previewing.",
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
            message: `Import finished: ${report.summary.created} created, ${report.summary.overwritten} overwritten, ${report.summary.skipped} skipped.`,
          });
        },
        onError: (err) => {
          setInputError(formatImportError(err));
          toast.push({ tone: "error", message: `Import failed: ${formatImportError(err)}` });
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
        Import wizard
      </h2>

      <ol className="stepper" aria-label="Import steps">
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
            <legend className="field-label">Choose an import source</legend>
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
                <strong>Lookout export JSON</strong> — restore watches, channels, tags, and
                retention settings from a <code>lookout-export</code> file.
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
                <strong>changedetection.io</strong> — import <code>url-watches.json</code> or a
                changedetection.io backup <code>.zip</code>.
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
                <strong>Bulk URLs</strong> — add many watches at once from a plain URL list, CSV, or
                OPML file.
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
              Continue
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
                label="Bulk format"
                value={bulkFormat}
                options={BULK_FORMAT_OPTIONS}
                onChange={(e) => {
                  setBulkFormat(e.target.value as BulkFormat);
                }}
              />
              <Select
                label="Default check interval"
                value={bulkInterval}
                options={INTERVAL_PRESETS.map((p) => ({ value: p.value, label: p.label }))}
                onChange={(e) => {
                  setBulkInterval(e.target.value);
                }}
              />
              <Input
                label="Default tags (comma-separated)"
                hint="Optional. Created automatically if they do not exist yet."
                placeholder="Production, Imported"
                value={bulkTags}
                onChange={(e) => {
                  setBulkTags(e.target.value);
                }}
              />
              <Field
                id="bulk-content"
                label="URLs / CSV / OPML content"
                required
                hint="Paste your list, CSV, or OPML document below, or upload a file."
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
              <Field id="bulk-file" label="Or load from file">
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
                label="Conflict policy"
                hint="Controls what happens when a watch with the same URL already exists."
                value={conflictPolicy}
                options={CONFLICT_OPTIONS}
                onChange={(e) => {
                  setConflictPolicy(e.target.value as ConflictPolicy);
                }}
              />
              <Field
                id="import-file"
                label={
                  source === "lookout"
                    ? "Lookout export file (.json)"
                    : "changedetection.io file (url-watches.json or backup .zip)"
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
                label="Or paste JSON directly"
                hint="Optional if you selected a file above."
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
              Back
            </Button>
            <Button variant="primary" loading={runImport.isPending} onClick={runPreview}>
              Preview import (dry run)
            </Button>
          </div>
        </div>
      ) : null}

      {step === 3 && previewReport ? (
        <div className="stack-sm">
          <p className="muted">
            Dry run complete. Nothing has been created or modified yet. Review the planned actions
            below before confirming.
          </p>
          <ReportTable report={previewReport} />
          <div className="row">
            <Button
              onClick={() => {
                setStep(2);
              }}
            >
              Back
            </Button>
            <Button
              variant="primary"
              disabled={previewReport.summary.created + previewReport.summary.overwritten === 0}
              onClick={() => {
                setInputError(null);
                setStep(4);
              }}
            >
              Proceed to confirm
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
            <strong>Confirm import</strong>
            <p>
              This will create {previewReport.summary.created} item(s) and overwrite{" "}
              {previewReport.summary.overwritten} item(s) ({previewReport.summary.skipped} skipped)
              using conflict policy <code>{previewReport.conflict_policy}</code>. Imported alert
              channels start disabled until you set their signing secret.
            </p>
          </div>
          <div className="row">
            <Button
              disabled={runImport.isPending}
              onClick={() => {
                setStep(3);
              }}
            >
              Back to preview
            </Button>
            <Button variant="primary" loading={runImport.isPending} onClick={runRealImport}>
              Run import
            </Button>
          </div>
        </div>
      ) : null}

      {step === 5 && finalReport ? (
        <div className="stack-sm">
          <div className="banner banner-info" role="status">
            <strong>Import complete.</strong> Job ID: <code>{finalReport.id}</code>.
          </div>
          <ReportTable report={finalReport} />
          <div className="row">
            <Button loading={downloadReport.isPending} onClick={handleDownloadFinal}>
              Download report
            </Button>
            <Link to="/watches" variant="button" className="btn-primary">
              Go to watches
            </Link>
            <Button onClick={resetWizard}>Start another import</Button>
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
      label: "Date",
      header: "Date",
      rowHeader: true,
      cell: (j) => <Time value={j.created_at} mode="absolute" />,
    },
    {
      key: "source",
      label: "Source",
      header: "Source",
      cell: (j) => (
        <span className="row">
          <code>{j.source}</code>
          {j.dry_run ? <Badge tone="neutral">dry run</Badge> : <Badge tone="info">applied</Badge>}
        </span>
      ),
    },
    {
      key: "summary",
      label: "Summary",
      header: "Summary",
      cell: (j) =>
        `${j.summary.created} created, ${j.summary.overwritten} overwritten, ${j.summary.skipped} skipped`,
    },
    {
      key: "actions",
      label: "Actions",
      header: "Actions",
      cell: (j) => (
        <span className="row">
          <Button
            size="sm"
            onClick={() => {
              setSelectedJobId(j.id);
            }}
          >
            View report
          </Button>
          <Button
            size="sm"
            loading={downloadReport.isPending}
            onClick={() => {
              downloadReport.mutate(j.id, {
                onError: (err) => {
                  toast.push({
                    tone: "error",
                    message: `Could not download report: ${err.message}`,
                  });
                },
              });
            }}
          >
            Download
          </Button>
        </span>
      ),
    },
  ];

  return (
    <section className="card stack-sm" aria-labelledby="jobs-h">
      <h2 id="jobs-h" className="section-title">
        Recent import jobs
      </h2>
      {jobsQuery.isPending ? (
        <Skeleton rows={3} label="Loading import jobs" />
      ) : jobsQuery.isError ? (
        <ErrorState
          title="Could not load import jobs"
          error={jobsQuery.error}
          onRetry={() => void jobsQuery.refetch()}
        />
      ) : jobsQuery.data.length === 0 ? (
        <p className="muted">No import runs recorded yet.</p>
      ) : (
        <Table
          caption="Recent import jobs"
          captionHidden
          columns={columns}
          rows={jobsQuery.data}
          rowKey={(j) => j.id}
        />
      )}

      <Dialog
        open={Boolean(selectedJobId)}
        title="Import job report"
        onClose={() => {
          setSelectedJobId(null);
        }}
        footer={
          <Button
            onClick={() => {
              setSelectedJobId(null);
            }}
          >
            Close
          </Button>
        }
      >
        {jobDetail.isPending ? (
          <Skeleton rows={4} label="Loading import report" />
        ) : jobDetail.isError ? (
          <ErrorState
            title="Could not load import report"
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
  useDocumentTitle("Import & export");
  const session = useContext(SessionContext);
  const canEdit = session?.role !== "viewer";

  return (
    <>
      <PageHeader
        title="Import & export"
        description="Back up your workspace or import watches from Lookout, changedetection.io, CSV, or OPML."
      />
      <div className="stack">
        <ExportPanel />
        <ChangeHistoryExportPanel />
        {canEdit ? (
          <ImportWizard />
        ) : (
          <section className="card" aria-labelledby="import-ro-h">
            <h2 id="import-ro-h" className="section-title">
              Import
            </h2>
            <p className="muted">Only workspace editors and owners can import configuration.</p>
          </section>
        )}
        <RecentImportJobs />
      </div>
    </>
  );
}
