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
  useDocumentTitle("Component catalogue");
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
        back={<Link to="/settings">Settings</Link>}
        title="Component catalogue"
        description="Every shared component and state, rendered from the real components with sample data."
      />
      <div className="stack catalogue">
        <Specimen title="Buttons">
          <Variant label="Variants">
            <Button variant="primary">Primary</Button>
            <Button>Secondary</Button>
            <Button variant="ghost">Ghost</Button>
            <Button variant="danger">Danger</Button>
          </Variant>
          <Variant label="States">
            <Button size="sm">Small</Button>
            <Button loading>Loading</Button>
            <Button disabled>Disabled</Button>
          </Variant>
        </Specimen>

        <Specimen title="Links">
          <Variant label="Kinds">
            <Link to="/catalogue">In-app link</Link>
            <Link to="/catalogue" variant="button">
              Link as button
            </Link>
            <ExternalLink href="https://example.com/">External link</ExternalLink>
          </Variant>
        </Specimen>

        <Specimen title="Badges">
          <Variant label="Tones">
            <Badge>neutral</Badge>
            <Badge tone="info">info</Badge>
            <Badge tone="success">success</Badge>
            <Badge tone="warning">warning</Badge>
            <Badge tone="danger">danger</Badge>
          </Variant>
          <Variant label="Severity">
            {SEVERITIES.map((s) => (
              <SeverityBadge key={s} severity={s} />
            ))}
            <SeverityBadge severity={null} />
          </Variant>
          <Variant label="Watch status">
            <WatchStatusBadge watch={WATCH} />
            <WatchStatusBadge watch={{ ...WATCH, consecutive_failures: 2 }} />
            <WatchStatusBadge watch={{ ...WATCH, enabled: false }} />
          </Variant>
          <Variant label="Delivery status">
            {["sent", "pending", "failed", "dead"].map((s) => (
              <DeliveryStatusBadge key={s} status={s} />
            ))}
          </Variant>
        </Specimen>

        <Specimen title="Form fields">
          <div className="catalogue-grid">
            <Input label="Text input" hint="With a hint." defaultValue="Value" />
            <Input label="Required with error" required error="Enter a value" defaultValue="" />
            <Select
              label="Select"
              defaultValue="b"
              options={[
                { value: "a", label: "Option A" },
                { value: "b", label: "Option B" },
              ]}
            />
            <Select
              label="Select with error"
              error="Pick another option"
              options={[{ value: "x", label: "Only option" }]}
            />
          </div>
          <Variant label="Checkbox and switch">
            <Checkbox label="Checkbox" hint="Checked by default" defaultChecked />
            <Checkbox label="Disabled checkbox" disabled />
            <Switch label="Switch" checked={sw} onChange={setSw} />
            <Switch label="Disabled switch" checked={false} onChange={() => undefined} disabled />
          </Variant>
          <ListInput
            id="cat-list"
            label="List input"
            itemLabel="Selector"
            hint="Add and remove rows."
            values={list}
            onChange={setList}
            addLabel="Add selector"
          />
        </Specimen>

        <Specimen title="Error summary">
          <Button
            size="sm"
            onClick={() => {
              setSummaryKey((n) => n + 1);
            }}
          >
            Focus the summary
          </Button>
          <ErrorSummary
            focusKey={summaryKey}
            errors={[{ fieldId: "cat-list", message: "Example error that links to a field" }]}
          />
        </Specimen>

        <Specimen title="Tabs">
          <Tabs
            label="Example tabs"
            value={tab}
            onChange={setTab}
            items={[
              { id: "one", label: "First", panel: <p>First panel.</p> },
              { id: "two", label: "Second", panel: <p>Second panel.</p> },
              { id: "three", label: "Disabled", panel: null, disabled: true },
            ]}
          />
        </Specimen>

        <Specimen title="Table">
          <Table
            caption="Example table (stacks below 720px)"
            columns={[
              { key: "n", label: "Name", header: "Name", rowHeader: true, cell: (r) => r.name },
              { key: "t", label: "When", header: "When", cell: (r) => <Time value={r.at} /> },
              {
                key: "c",
                label: "Count",
                header: "Count",
                className: "num",
                cell: (r) => r.count,
              },
            ]}
            rows={[
              { id: "1", name: "A watch with a long name that wraps", at: NOW, count: 3 },
              { id: "2", name: "Another", at: null, count: 0 },
            ]}
            rowKey={(r) => r.id}
          />
        </Specimen>

        <Specimen title="Loading, empty and error states">
          <Variant label="Spinner">
            <Spinner label="Loading example" />
            <Spinner size="sm" label="Small spinner" />
          </Variant>
          <Skeleton rows={2} label="Loading example rows" />
          <EmptyState
            title="Nothing here yet"
            headingLevel={3}
            action={<Button>Do something</Button>}
          >
            An empty state explains what to do next.
          </EmptyState>
          <ErrorState
            title="Could not load this"
            error={
              new ApiError({
                status: 502,
                code: "fetch_failed",
                message: "The API returned an error.",
                requestId: "req-example-123",
              })
            }
            onRetry={() => undefined}
          />
          <div className="banner banner-warning">
            <p>
              <strong>Warning banner.</strong> Used for stale or partial data.
            </p>
          </div>
          <div className="banner banner-danger">
            <p>
              <strong>Danger banner.</strong> Used for a failing watch.
            </p>
          </div>
        </Specimen>

        <Specimen title="Dialogs and toasts">
          <Variant label="Triggers">
            <Button
              onClick={() => {
                setDialog(true);
              }}
            >
              Open dialog
            </Button>
            <Button
              onClick={() => {
                setConfirm(true);
              }}
            >
              Open confirm dialog
            </Button>
            <Button
              onClick={() => {
                toast.push({ tone: "success", message: "Example success toast." });
              }}
            >
              Success toast
            </Button>
            <Button
              onClick={() => {
                toast.push({ tone: "error", message: "Example error toast." });
              }}
            >
              Error toast
            </Button>
          </Variant>
          <Dialog
            open={dialog}
            onClose={() => {
              setDialog(false);
            }}
            title="Example dialog"
            description={<p>Native dialog: Escape closes it and focus returns to the trigger.</p>}
            footer={
              <Button
                onClick={() => {
                  setDialog(false);
                }}
              >
                Close
              </Button>
            }
          />
          <ConfirmDialog
            open={confirm}
            destructive
            title="Delete example?"
            description={<p>Cancel has initial focus, so the safe choice is the default.</p>}
            confirmLabel="Delete"
            onCancel={() => {
              setConfirm(false);
            }}
            onConfirm={() => {
              setConfirm(false);
            }}
          />
        </Specimen>

        <Specimen title="Signals">
          <SignalList
            signals={[
              {
                rule_id: "defacement_phrase",
                severity: "high",
                message: 'Text "hacked by" newly appeared.',
                details: { phrase: "hacked by" },
                compared_to: "previous",
              },
              {
                rule_id: "title_changed",
                severity: "low",
                message: "The page title changed.",
                details: {},
                compared_to: "previous",
              },
            ]}
          />
          <SignalList signals={[]} />
        </Specimen>

        <Specimen title="AI analysis states">
          <ConfigContext value={{ ...config, aiEnabled: true }}>
            <AiPanel
              change={change({
                ai_status: "done",
                ai_verdict: "likely_defacement",
                ai_confidence: 0.91,
                ai_summary: "The main heading was replaced with a defacement banner.",
                ai_reasons: ["Defacement phrase in the heading", "New third-party script"],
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

        <Specimen title="Diff viewer">
          <DiffViewer diff={SAMPLE_DIFF} label="Example diff" />
          <DiffViewer diff="" label="Empty diff" />
        </Specimen>
      </div>
    </>
  );
}
