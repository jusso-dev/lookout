import { useState, type ReactNode } from "react";
import { ApiError } from "../api/client";
import { SEVERITIES, type ChangeDetail } from "../api/types";
import { Badge } from "../components/Badge";
import { Button } from "../components/Button";
import { Checkbox } from "../components/Checkbox";
import { ConfirmDialog } from "../components/ConfirmDialog";
import { Dialog } from "../components/Dialog";
import { EmptyState } from "../components/EmptyState";
import { ErrorState } from "../components/ErrorState";
import { ErrorSummary } from "../components/ErrorSummary";
import { Input } from "../components/Input";
import { ExternalLink, Link } from "../components/Link";
import { ListInput } from "../components/ListInput";
import { PageHeader } from "../components/PageHeader";
import { Select } from "../components/Select";
import { SeverityBadge } from "../components/SeverityBadge";
import { Skeleton } from "../components/Skeleton";
import { Spinner } from "../components/Spinner";
import { Switch } from "../components/Switch";
import { Table } from "../components/Table";
import { Tabs } from "../components/Tabs";
import { Time } from "../components/Time";
import { useToast } from "../components/toast-context";
import { WatchStatusBadge } from "../components/WatchStatusBadge";
import { ConfigContext, useConfig } from "../config";
import { AiPanel } from "../features/changes/AiPanel";
import { DeliveryStatusBadge } from "../features/changes/DeliveryLog";
import { SignalList } from "../features/changes/SignalList";
import { DiffViewer } from "../features/diff/DiffViewer";
import { formatNumber, t } from "../i18n";
import { useDocumentTitle } from "../lib/useDocumentTitle";

/*
 * Component catalogue (#114). Every base component in each state, built
 * from the real components so it cannot drift. Rendered in the app at
 * /catalogue, covered by a Vitest axe test and the Playwright suite.
 * Sample data only; nothing here calls the API.
 */

const NOW = "2026-12-10T08:00:00Z";

const WATCH = {
  id: "c0000000-0000-4000-8000-000000000001",
  name: "Example",
  url: "https://example.com/",
  interval_secs: 300,
  enabled: true,
  ignore_selectors: [],
  include_selectors: [],
  exclude_selectors: [],
  baseline_snapshot_id: null,
  severity_overrides: {},
  script_allowlist: [],
  ignore_robots: false,
  alert_min_severity: null,
  ai_enabled: false,
  extract_mode: "html",
  json_path: null,
  ignore_text: [],
  ignore_regex: [],
  ignore_whitespace: false,
  ignore_case: false,
  trigger_rules: {},
  request: {
    method: "GET",
    user_agent: null,
    timeout_secs: null,
    header_names: [],
    body_set: false,
  },
  schedule: {},
  retention_days: null,
  retention_snapshots: null,
  render_mode: "http",
  viewport_width: 1280,
  viewport_height: 800,
  wait_until: "networkidle",
  visual_threshold_pct: 1,
  mask_selectors: [],
  last_render_fallback_reason: null,
  include_empty_checks: 0,
  selector_warning: false,
  unreviewed_count: 0,
  tags: [],
  last_checked_at: NOW,
  next_check_at: NOW,
  last_changed_at: NOW,
  consecutive_failures: 0,
  last_error: null,
  created_at: NOW,
  updated_at: NOW,
};

const SAMPLE_DIFF = [
  "@@ -1,12 +1,12 @@",
  ...Array.from({ length: 8 }, (_, i) => ` unchanged line ${i + 1}`),
  "-<h1>Welcome</h1>",
  '+<h1>Hacked by "nobody"</h1>',
  '+<script src="https://evil.example/x.js"></script>',
  " <p>Footer</p>",
].join("\n");

function change(overrides: Partial<ChangeDetail>): ChangeDetail {
  return {
    id: "c0000000-0000-4000-8000-0000000000c1",
    watch_id: WATCH.id,
    watch_name: WATCH.name,
    watch_url: WATCH.url,
    created_at: NOW,
    from_snapshot_id: "c0000000-0000-4000-8000-0000000000s1",
    to_snapshot_id: "c0000000-0000-4000-8000-0000000000s2",
    from_fetched_at: NOW,
    to_fetched_at: NOW,
    added_lines: 0,
    removed_lines: 0,
    reviewed_at: null,
    severity: "high",
    visual_change_pct: null,
    has_visual_diff: false,
    from_has_screenshot: false,
    to_has_screenshot: false,
    to_render_mode: "http",
    to_render_fallback_reason: null,
    watch_render_mode: "http",
    diff: "",
    signals: [],
    ...overrides,
  };
}

function Specimen({ title, children }: { title: string; children: ReactNode }) {
  const id = `cat-${title.toLowerCase().replace(/[^a-z0-9]+/g, "-")}`;
  return (
    <section className="card stack-sm catalogue-specimen" aria-labelledby={id}>
      <h2 id={id} className="section-title">
        {title}
      </h2>
      {children}
    </section>
  );
}

function Variant({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="catalogue-variant">
      <h3 className="catalogue-label">{label}</h3>
      <div className="row">{children}</div>
    </div>
  );
}

export function CataloguePage() {
  useDocumentTitle(t("catalogue.title"));
  const config = useConfig();
  const toast = useToast();
  const [sw, setSw] = useState(true);
  const [tab, setTab] = useState("one");
  const [list, setList] = useState(["main", ".ad"]);
  const [dialog, setDialog] = useState(false);
  const [confirm, setConfirm] = useState(false);
  const [summaryKey, setSummaryKey] = useState(0);

  return (
    <>
      <PageHeader
        back={<Link to="/settings">{t("settings.title")}</Link>}
        title={t("catalogue.title")}
        description={t("catalogue.description")}
      />
      <div className="stack catalogue">
        <Specimen title={t("catalogue.buttons")}>
          <Variant label={t("catalogue.variants")}>
            <Button variant="primary">{t("catalogue.primary")}</Button>
            <Button>{t("catalogue.secondary")}</Button>
            <Button variant="ghost">{t("catalogue.ghost")}</Button>
            <Button variant="danger">{t("catalogue.danger")}</Button>
          </Variant>
          <Variant label={t("catalogue.states")}>
            <Button size="sm">{t("catalogue.small")}</Button>
            <Button loading>{t("common.loading")}</Button>
            <Button disabled>{t("common.disabled")}</Button>
          </Variant>
        </Specimen>

        <Specimen title={t("catalogue.links")}>
          <Variant label={t("catalogue.kinds")}>
            <Link to="/catalogue">{t("catalogue.inAppLink")}</Link>
            <Link to="/catalogue" variant="button">
              {t("catalogue.linkAsButton")}
            </Link>
            <ExternalLink href="https://example.com/">{t("catalogue.externalLink")}</ExternalLink>
          </Variant>
        </Specimen>

        <Specimen title={t("catalogue.badges")}>
          <Variant label={t("catalogue.tones")}>
            <Badge>{t("catalogue.toneNeutral")}</Badge>
            <Badge tone="info">{t("catalogue.toneInfo")}</Badge>
            <Badge tone="success">{t("catalogue.toneSuccess")}</Badge>
            <Badge tone="warning">{t("common.warningBadge")}</Badge>
            <Badge tone="danger">{t("catalogue.toneDanger")}</Badge>
          </Variant>
          <Variant label={t("common.severity")}>
            {SEVERITIES.map((s) => (
              <SeverityBadge key={s} severity={s} />
            ))}
            <SeverityBadge severity={null} />
          </Variant>
          <Variant label={t("catalogue.watchStatus")}>
            <WatchStatusBadge watch={WATCH} />
            <WatchStatusBadge watch={{ ...WATCH, consecutive_failures: 2 }} />
            <WatchStatusBadge watch={{ ...WATCH, enabled: false }} />
          </Variant>
          <Variant label={t("catalogue.deliveryStatus")}>
            {["sent", "pending", "failed", "dead"].map((s) => (
              <DeliveryStatusBadge key={s} status={s} />
            ))}
          </Variant>
        </Specimen>

        <Specimen title={t("catalogue.formFields")}>
          <div className="catalogue-grid">
            <Input
              label={t("catalogue.textInput")}
              hint={t("catalogue.withHint")}
              defaultValue={t("catalogue.value")}
            />
            <Input
              label={t("catalogue.requiredWithError")}
              required
              error={t("catalogue.enterValue")}
              defaultValue=""
            />
            <Select
              label={t("catalogue.select")}
              defaultValue="b"
              options={[
                { value: "a", label: t("catalogue.optionA") },
                { value: "b", label: t("catalogue.optionB") },
              ]}
            />
            <Select
              label={t("catalogue.selectWithError")}
              error={t("catalogue.pickAnother")}
              options={[{ value: "x", label: t("catalogue.onlyOption") }]}
            />
          </div>
          <Variant label={t("catalogue.checkboxAndSwitch")}>
            <Checkbox
              label={t("catalogue.checkbox")}
              hint={t("catalogue.checkedByDefault")}
              defaultChecked
            />
            <Checkbox label={t("catalogue.disabledCheckbox")} disabled />
            <Switch label={t("catalogue.switch")} checked={sw} onChange={setSw} />
            <Switch
              label={t("catalogue.disabledSwitch")}
              checked={false}
              onChange={() => undefined}
              disabled
            />
          </Variant>
          <ListInput
            id="cat-list"
            label={t("catalogue.listInput")}
            itemLabel={t("catalogue.selector")}
            hint={t("catalogue.addRemoveRows")}
            values={list}
            onChange={setList}
            addLabel={t("catalogue.addSelector")}
          />
        </Specimen>

        <Specimen title={t("catalogue.errorSummary")}>
          <Button
            size="sm"
            onClick={() => {
              setSummaryKey((n) => n + 1);
            }}
          >
            {t("catalogue.focusSummary")}
          </Button>
          <ErrorSummary
            focusKey={summaryKey}
            errors={[{ fieldId: "cat-list", message: t("catalogue.exampleSummaryError") }]}
          />
        </Specimen>

        <Specimen title={t("catalogue.tabs")}>
          <Tabs
            label={t("catalogue.exampleTabs")}
            value={tab}
            onChange={setTab}
            items={[
              { id: "one", label: t("catalogue.first"), panel: <p>{t("catalogue.firstPanel")}</p> },
              {
                id: "two",
                label: t("catalogue.second"),
                panel: <p>{t("catalogue.secondPanel")}</p>,
              },
              { id: "three", label: t("common.disabled"), panel: null, disabled: true },
            ]}
          />
        </Specimen>

        <Specimen title={t("catalogue.table")}>
          <Table
            caption={t("catalogue.exampleTableCaption")}
            columns={[
              {
                key: "n",
                label: t("account.nameLabel"),
                header: t("account.nameLabel"),
                rowHeader: true,
                cell: (r) => r.name,
              },
              {
                key: "t",
                label: t("delivery.colWhen"),
                header: t("delivery.colWhen"),
                cell: (r) => <Time value={r.at} />,
              },
              {
                key: "c",
                label: t("catalogue.colCount"),
                header: t("catalogue.colCount"),
                className: "num",
                cell: (r) => formatNumber(r.count),
              },
            ]}
            rows={[
              { id: "1", name: t("catalogue.sampleWatchLong"), at: NOW, count: 3 },
              { id: "2", name: t("catalogue.sampleAnother"), at: null, count: 0 },
            ]}
            rowKey={(r) => r.id}
          />
        </Specimen>

        <Specimen title={t("catalogue.statesSpecimen")}>
          <Variant label={t("catalogue.spinner")}>
            <Spinner label={t("catalogue.loadingExample")} />
            <Spinner size="sm" label={t("catalogue.smallSpinner")} />
          </Variant>
          <Skeleton rows={2} label={t("catalogue.loadingExampleRows")} />
          <EmptyState
            title={t("catalogue.emptyTitle")}
            headingLevel={3}
            action={<Button>{t("catalogue.doSomething")}</Button>}
          >
            {t("catalogue.emptyBody")}
          </EmptyState>
          <ErrorState
            title={t("common.errorStateTitle")}
            error={
              new ApiError({
                status: 502,
                code: "fetch_failed",
                message: t("catalogue.apiErrorMsg"),
                requestId: "req-example-123",
              })
            }
            onRetry={() => undefined}
          />
          <div className="banner banner-warning">
            <p>
              <strong>{t("catalogue.warningBannerLead")}</strong> {t("catalogue.warningBannerBody")}
            </p>
          </div>
          <div className="banner banner-danger">
            <p>
              <strong>{t("catalogue.dangerBannerLead")}</strong> {t("catalogue.dangerBannerBody")}
            </p>
          </div>
        </Specimen>

        <Specimen title={t("catalogue.dialogsAndToasts")}>
          <Variant label={t("catalogue.triggers")}>
            <Button
              onClick={() => {
                setDialog(true);
              }}
            >
              {t("catalogue.openDialog")}
            </Button>
            <Button
              onClick={() => {
                setConfirm(true);
              }}
            >
              {t("catalogue.openConfirm")}
            </Button>
            <Button
              onClick={() => {
                toast.push({ tone: "success", message: t("catalogue.exampleSuccessToast") });
              }}
            >
              {t("catalogue.successToast")}
            </Button>
            <Button
              onClick={() => {
                toast.push({ tone: "error", message: t("catalogue.exampleErrorToast") });
              }}
            >
              {t("catalogue.errorToast")}
            </Button>
          </Variant>
          <Dialog
            open={dialog}
            onClose={() => {
              setDialog(false);
            }}
            title={t("catalogue.exampleDialogTitle")}
            description={<p>{t("catalogue.exampleDialogDesc")}</p>}
            footer={
              <Button
                onClick={() => {
                  setDialog(false);
                }}
              >
                {t("common.close")}
              </Button>
            }
          />
          <ConfirmDialog
            open={confirm}
            destructive
            title={t("catalogue.deleteExampleTitle")}
            description={<p>{t("catalogue.deleteExampleDesc")}</p>}
            confirmLabel={t("common.delete")}
            onCancel={() => {
              setConfirm(false);
            }}
            onConfirm={() => {
              setConfirm(false);
            }}
          />
        </Specimen>

        <Specimen title={t("changeDetail.signalsHeading")}>
          <SignalList
            signals={[
              {
                rule_id: "defacement_phrase",
                severity: "high",
                message: t("catalogue.sampleDefacementMsg"),
                details: { phrase: "hacked by" },
                compared_to: "previous",
              },
              {
                rule_id: "title_changed",
                severity: "low",
                message: t("catalogue.sampleTitleMsg"),
                details: {},
                compared_to: "previous",
              },
            ]}
          />
          <SignalList signals={[]} />
        </Specimen>

        <Specimen title={t("catalogue.aiStates")}>
          <ConfigContext value={{ ...config, aiEnabled: true }}>
            <AiPanel
              change={change({
                ai_status: "done",
                ai_verdict: "likely_defacement",
                ai_confidence: 0.91,
                ai_summary: t("catalogue.sampleAiSummary"),
                ai_reasons: [t("catalogue.sampleAiReason1"), t("catalogue.sampleAiReason2")],
                ai_model: "example-model",
              })}
            />
            <AiPanel change={change({ ai_status: "pending" })} />
            <AiPanel change={change({ ai_status: "failed", ai_error: "provider timeout" })} />
            <AiPanel change={change({ ai_status: "budget_exhausted" })} />
          </ConfigContext>
          <ConfigContext value={{ ...config, aiEnabled: false }}>
            <AiPanel change={change({})} />
          </ConfigContext>
        </Specimen>

        <Specimen title={t("catalogue.diffViewer")}>
          <DiffViewer diff={SAMPLE_DIFF} label={t("catalogue.exampleDiff")} />
          <DiffViewer diff="" label={t("catalogue.emptyDiff")} />
        </Specimen>
      </div>
    </>
  );
}
