import { useRef, useState, type SubmitEvent } from "react";
import { isApiError } from "../../api/client";
import {
  EXTRACT_MODES,
  REQUEST_METHODS,
  SEVERITIES,
  type ExtractMode,
  type RequestMethod,
  type Severity,
  type Watch,
  type WatchInput,
} from "../../api/types";
import { Badge } from "../../components/Badge";
import { Button } from "../../components/Button";
import { Checkbox } from "../../components/Checkbox";
import { ErrorSummary, type ErrorSummaryItem } from "../../components/ErrorSummary";
import { Field } from "../../components/Field";
import { Input } from "../../components/Input";
import { ExternalLink } from "../../components/Link";
import { ListInput } from "../../components/ListInput";
import { Select } from "../../components/Select";
import { Switch } from "../../components/Switch";
import { Tabs, type TabItem } from "../../components/Tabs";
import {
  CUSTOM_PRESET,
  INTERVAL_PRESETS,
  partsToSecs,
  type IntervalUnit,
} from "../../lib/interval";
import { AI_DOCS_URL } from "../changes/AiPanel";
import { useRules } from "../changes/hooks";
import { TagPicker } from "../tags/TagPicker";
import { FilterPreviewPanel } from "./FilterPreviewPanel";
import { SchedulePreviewPanel } from "./SchedulePreviewPanel";
import {
  buildScheduleSpec,
  initialValues,
  mapServerErrors,
  toWatchInput,
  validateScheduleValues,
  validateSelectorField,
  validateUrl,
  validateWatch,
  type WatchErrors,
  type WatchField,
  type WatchFormValues,
} from "./validation";

export type WatchTabId = "general" | "filters" | "schedule" | "request" | "triggers" | "defacement";

const FIELD_IDS: Record<WatchField, string> = {
  url: "watch-url",
  name: "watch-name",
  interval: "watch-interval",
  extract_mode: "watch-extract-mode",
  json_path: "watch-json-path",
  include_selectors: "watch-include",
  exclude_selectors: "watch-exclude",
  ignore_selectors: "watch-ignore",
  ignore_text: "watch-ignore-text",
  ignore_regex: "watch-ignore-regex",
  schedule: "watch-schedule",
  request: "watch-request",
  trigger_rules: "watch-triggers",
  script_allowlist: "watch-allowlist",
  severity_overrides: "watch-overrides",
  retention_days: "watch-retention-days",
  retention_snapshots: "watch-retention-snapshots",
};

const FIELD_TAB: Record<WatchField, WatchTabId> = {
  url: "general",
  name: "general",
  extract_mode: "filters",
  json_path: "filters",
  include_selectors: "filters",
  exclude_selectors: "filters",
  ignore_selectors: "filters",
  ignore_text: "filters",
  ignore_regex: "filters",
  interval: "schedule",
  schedule: "schedule",
  request: "request",
  trigger_rules: "triggers",
  script_allowlist: "defacement",
  severity_overrides: "defacement",
  retention_days: "defacement",
  retention_snapshots: "defacement",
};

const FIELD_ORDER: WatchField[] = [
  "url",
  "name",
  "extract_mode",
  "json_path",
  "include_selectors",
  "exclude_selectors",
  "ignore_selectors",
  "ignore_text",
  "ignore_regex",
  "interval",
  "schedule",
  "request",
  "trigger_rules",
  "script_allowlist",
  "severity_overrides",
  "retention_days",
  "retention_snapshots",
];

const FIELD_ID_TO_TAB = new Map<string, WatchTabId>(
  FIELD_ORDER.map((f) => [FIELD_IDS[f], FIELD_TAB[f]]),
);

const PRESET_OPTIONS = [
  ...INTERVAL_PRESETS.map((p) => ({ value: p.value, label: p.label })),
  { value: CUSTOM_PRESET, label: "Custom" },
];

const UNIT_OPTIONS = [
  { value: "seconds", label: "seconds" },
  { value: "minutes", label: "minutes" },
  { value: "hours", label: "hours" },
] as const;

const EXTRACT_MODE_LABELS: Record<ExtractMode, string> = {
  html: "HTML (default)",
  text: "Plain text",
  json: "JSON",
  feed: "RSS / Atom feed",
  pdf: "PDF text",
};

const EXTRACT_MODE_OPTIONS = EXTRACT_MODES.map((m) => ({
  value: m,
  label: EXTRACT_MODE_LABELS[m],
}));

const SCHEDULE_KIND_OPTIONS = [
  { value: "interval", label: "Fixed interval" },
  { value: "cron", label: "Cron expression" },
] as const;

const COMMON_TIMEZONES = [
  "UTC",
  "Australia/Sydney",
  "Australia/Melbourne",
  "Australia/Perth",
  "Pacific/Auckland",
  "America/New_York",
  "America/Chicago",
  "America/Denver",
  "America/Los_Angeles",
  "Europe/London",
  "Europe/Berlin",
  "Europe/Paris",
  "Asia/Singapore",
  "Asia/Tokyo",
] as const;

const TZ_DEFAULT = "__default__";
const TZ_CUSTOM = "__custom__";

const WEEKDAYS = [
  { day: 1, short: "Mon", full: "Monday" },
  { day: 2, short: "Tue", full: "Tuesday" },
  { day: 3, short: "Wed", full: "Wednesday" },
  { day: 4, short: "Thu", full: "Thursday" },
  { day: 5, short: "Fri", full: "Friday" },
  { day: 6, short: "Sat", full: "Saturday" },
  { day: 7, short: "Sun", full: "Sunday" },
] as const;

const METHOD_OPTIONS = REQUEST_METHODS.map((m) => ({ value: m, label: m }));

const ALERT_SEVERITY_OPTIONS = [
  { value: "inherit", label: "Use channel default" },
  ...SEVERITIES.map((s) => ({ value: s, label: s })),
];

export interface WatchFormProps {
  watch?: Watch;
  submitLabel: string;
  initialTab?: WatchTabId;
  onSubmit: (input: WatchInput, tagIds: string[]) => Promise<unknown>;
  onCancel: () => void;
}

/**
 * Tabbed add/edit watch form covering all v0.2 watch options.
 * Validates on submit with rules mirroring the API, shows inline errors plus
 * a focused ErrorSummary that switches to the right tab when a field on
 * another tab has an error.
 */
export function WatchForm({
  watch,
  submitLabel,
  initialTab = "general",
  onSubmit,
  onCancel,
}: WatchFormProps) {
  const [values, setValues] = useState<WatchFormValues>(() => initialValues(watch));
  const [tab, setTab] = useState<WatchTabId>(initialTab);
  const [customTzMode, setCustomTzMode] = useState<boolean>(
    () =>
      Boolean(watch?.schedule.timezone) &&
      !COMMON_TIMEZONES.includes(watch?.schedule.timezone as (typeof COMMON_TIMEZONES)[number]),
  );
  const [errors, setErrors] = useState<WatchErrors>({});
  const [formError, setFormError] = useState<{ message: string; requestId: string | null } | null>(
    null,
  );
  const [submitCount, setSubmitCount] = useState(0);
  const [pending, setPending] = useState(false);
  const inFlight = useRef(false);
  const headerSeq = useRef(0);
  const rulesQuery = useRules();

  function set<K extends keyof WatchFormValues>(key: K, value: WatchFormValues[K]) {
    setValues((v) => ({ ...v, [key]: value }));
  }

  async function handleSubmit(e: SubmitEvent<HTMLFormElement>) {
    e.preventDefault();
    if (inFlight.current) return;
    setFormError(null);
    const clientErrors = validateWatch(values);
    setErrors(clientErrors);
    if (Object.keys(clientErrors).length > 0) {
      setSubmitCount((n) => n + 1);
      return;
    }
    inFlight.current = true;
    setPending(true);
    try {
      await onSubmit(toWatchInput(values, watch), values.tag_ids);
    } catch (err) {
      if (isApiError(err)) {
        const mapped = mapServerErrors(err.fieldErrors());
        if (Object.keys(mapped).length > 0) {
          setErrors(mapped);
        } else {
          setFormError({ message: err.message, requestId: err.requestId });
        }
      } else {
        setFormError({ message: "The watch could not be saved.", requestId: null });
      }
      setSubmitCount((n) => n + 1);
    } finally {
      inFlight.current = false;
      setPending(false);
    }
  }

  const summary: ErrorSummaryItem[] = FIELD_ORDER.flatMap((f) => {
    const message = errors[f];
    return message ? [{ fieldId: FIELD_IDS[f], message }] : [];
  });
  if (formError) {
    summary.push({
      fieldId: FIELD_IDS.url,
      message: formError.requestId
        ? `${formError.message} (request id ${formError.requestId})`
        : formError.message,
    });
  }

  function errorCountFor(t: WatchTabId): number {
    return FIELD_ORDER.filter((f) => FIELD_TAB[f] === t && Boolean(errors[f])).length;
  }

  function tabLabel(name: string, t: WatchTabId) {
    const count = errorCountFor(t);
    if (count === 0) return name;
    return (
      <>
        {name}{" "}
        <Badge tone="danger" srPrefix="Errors:">
          {count}
        </Badge>
      </>
    );
  }

  const customInterval = values.interval.preset === CUSTOM_PRESET;
  const asInput = toWatchInput(values, watch);
  const tzSelectValue = customTzMode
    ? TZ_CUSTOM
    : values.timezone === ""
      ? TZ_DEFAULT
      : COMMON_TIMEZONES.includes(values.timezone as (typeof COMMON_TIMEZONES)[number])
        ? values.timezone
        : TZ_CUSTOM;

  const tzOptions = [
    { value: TZ_DEFAULT, label: "Server default (UTC)" },
    ...COMMON_TIMEZONES.map((z) => ({ value: z, label: z })),
    { value: TZ_CUSTOM, label: "Custom IANA time zone..." },
  ];

  const rulesList = rulesQuery.data ? Array.from(rulesQuery.data.values()) : [];

  const tabItems: TabItem[] = [
    {
      id: "general",
      label: tabLabel("General", "general"),
      panel: (
        <div className="form-section">
          <Input
            id={FIELD_IDS.url}
            label="URL"
            required
            type="url"
            inputMode="url"
            autoComplete="url"
            spellCheck={false}
            hint="The full address, including https://. Only watch sites you own or may monitor."
            error={errors.url}
            value={values.url}
            onChange={(e) => {
              set("url", e.target.value);
            }}
          />
          <Input
            id={FIELD_IDS.name}
            label="Name"
            hint="Optional. Defaults to the URL."
            error={errors.name}
            value={values.name}
            autoComplete="off"
            onChange={(e) => {
              set("name", e.target.value);
            }}
          />
          <Checkbox
            label="Enabled"
            hint="Paused watches keep their history but are not checked."
            checked={values.enabled}
            onChange={(e) => {
              set("enabled", e.target.checked);
            }}
          />
          <TagPicker
            selectedIds={values.tag_ids}
            onChange={(ids) => {
              set("tag_ids", ids);
            }}
          />
        </div>
      ),
    },
    {
      id: "filters",
      label: tabLabel("Filters", "filters"),
      panel: (
        <div className="form-section">
          <p className="muted">
            Filter changes re-normalise future checks and never rewrite stored history.
          </p>
          <Select
            id={FIELD_IDS.extract_mode}
            label="Extract mode"
            hint="Choose how the response body is extracted before diffing."
            error={errors.extract_mode}
            value={values.extract_mode}
            options={EXTRACT_MODE_OPTIONS}
            onChange={(e) => {
              set("extract_mode", e.target.value as ExtractMode);
            }}
          />
          {values.extract_mode === "json" ? (
            <Input
              id={FIELD_IDS.json_path}
              label="JSONPath"
              hint="Optional. Extract a subset of JSON, for example $.status or $.items[*].price."
              placeholder="$.status"
              spellCheck={false}
              error={errors.json_path}
              value={values.json_path}
              onChange={(e) => {
                set("json_path", e.target.value);
              }}
            />
          ) : null}
          <ListInput
            id={FIELD_IDS.include_selectors}
            label="Include selectors"
            itemLabel="Include selector"
            hint="Only compare content inside these CSS or XPath selectors (prefix XPath with xpath: or /). Leave empty to use the whole page."
            error={errors.include_selectors}
            values={values.include_selectors}
            onChange={(v) => {
              set("include_selectors", v);
            }}
            placeholder="main, #content"
            addLabel="Add include selector"
          />
          <ListInput
            id={FIELD_IDS.exclude_selectors}
            label="Exclude selectors"
            itemLabel="Exclude selector"
            hint="Remove these elements before comparing, for example navigation or footers."
            error={errors.exclude_selectors}
            values={values.exclude_selectors}
            onChange={(v) => {
              set("exclude_selectors", v);
            }}
            placeholder="nav, footer"
            addLabel="Add exclude selector"
          />
          <ListInput
            id={FIELD_IDS.ignore_selectors}
            label="Ignore selectors"
            itemLabel="Ignore selector"
            hint="Changes inside these elements never count as a change, for example clocks or ads."
            error={errors.ignore_selectors}
            values={values.ignore_selectors}
            onChange={(v) => {
              set("ignore_selectors", v);
            }}
            placeholder=".timestamp"
            addLabel="Add ignore selector"
          />
          <ListInput
            id={FIELD_IDS.ignore_text}
            label="Ignore text"
            itemLabel="Ignore text"
            hint="Remove literal strings before comparing (up to 20 entries)."
            error={errors.ignore_text}
            values={values.ignore_text}
            onChange={(v) => {
              set("ignore_text", v);
            }}
            placeholder="Updated just now"
            addLabel="Add ignore text"
          />
          <ListInput
            id={FIELD_IDS.ignore_regex}
            label="Ignore regex"
            itemLabel="Ignore regex"
            hint="Linear-time regular expressions removed before comparing (up to 20 entries)."
            error={errors.ignore_regex}
            values={values.ignore_regex}
            onChange={(v) => {
              set("ignore_regex", v);
            }}
            placeholder="\\d{4}-\\d{2}-\\d{2}"
            addLabel="Add ignore regex"
          />
          <Checkbox
            label="Ignore whitespace differences"
            hint="Collapse runs of whitespace and blank lines before comparing."
            checked={values.ignore_whitespace}
            onChange={(e) => {
              set("ignore_whitespace", e.target.checked);
            }}
          />
          <Checkbox
            label="Ignore letter case"
            hint="Compare text case-insensitively."
            checked={values.ignore_case}
            onChange={(e) => {
              set("ignore_case", e.target.checked);
            }}
          />
          <FilterPreviewPanel
            input={{
              url: asInput.url,
              include_selectors: asInput.include_selectors,
              exclude_selectors: asInput.exclude_selectors,
              ignore_selectors: asInput.ignore_selectors,
            }}
            validate={() => {
              const fieldErrors: WatchErrors = {};
              const url = validateUrl(values.url);
              if (url) fieldErrors.url = url;
              for (const f of [
                "include_selectors",
                "exclude_selectors",
                "ignore_selectors",
              ] as const) {
                const e = validateSelectorField(values[f]);
                if (e) fieldErrors[f] = e;
              }
              setErrors((prev) => ({ ...prev, ...fieldErrors }));
              const first = Object.values(fieldErrors)[0];
              return first ? `Fix the form first: ${first}` : null;
            }}
          />
        </div>
      ),
    },
    {
      id: "schedule",
      label: tabLabel("Schedule", "schedule"),
      panel: (
        <div className="form-section">
          <Select
            id="watch-schedule-kind"
            label="Schedule type"
            value={values.schedule_kind}
            options={SCHEDULE_KIND_OPTIONS}
            onChange={(e) => {
              set("schedule_kind", e.target.value as "interval" | "cron");
            }}
          />

          {values.schedule_kind === "interval" ? (
            <>
              <Select
                id={FIELD_IDS.interval}
                label="Check interval"
                hint="Minimum 60 seconds."
                error={customInterval ? undefined : errors.interval}
                value={values.interval.preset}
                options={PRESET_OPTIONS}
                onChange={(e) => {
                  set("interval", { ...values.interval, preset: e.target.value });
                }}
              />
              {customInterval ? (
                <div className="interval-custom">
                  <Input
                    id={`${FIELD_IDS.interval}-amount`}
                    label="Custom interval"
                    inputMode="numeric"
                    error={errors.interval}
                    value={values.interval.amount}
                    onChange={(e) => {
                      set("interval", { ...values.interval, amount: e.target.value });
                    }}
                  />
                  <Select
                    label="Unit"
                    value={values.interval.unit}
                    options={UNIT_OPTIONS}
                    onChange={(e) => {
                      set("interval", { ...values.interval, unit: e.target.value as IntervalUnit });
                    }}
                  />
                </div>
              ) : null}
            </>
          ) : (
            <Input
              id={FIELD_IDS.schedule}
              label="Cron expression"
              required
              hint="Five fields: minute hour day-of-month month day-of-week. Example: 0 9 * * 1-5 (09:00 weekdays)."
              placeholder="0 9 * * 1-5"
              spellCheck={false}
              error={errors.schedule}
              value={values.cron}
              onChange={(e) => {
                set("cron", e.target.value);
              }}
            />
          )}

          <Select
            label="Time zone"
            hint="Used for cron schedules and active hours."
            value={tzSelectValue}
            options={tzOptions}
            onChange={(e) => {
              const v = e.target.value;
              if (v === TZ_DEFAULT) {
                setCustomTzMode(false);
                set("timezone", "");
              } else if (v === TZ_CUSTOM) {
                setCustomTzMode(true);
              } else {
                setCustomTzMode(false);
                set("timezone", v);
              }
            }}
          />
          {customTzMode ? (
            <Input
              label="Custom IANA time zone"
              placeholder="e.g. Europe/Dublin"
              spellCheck={false}
              value={values.timezone}
              onChange={(e) => {
                set("timezone", e.target.value);
              }}
            />
          ) : null}

          <Checkbox
            label="Restrict to active hours"
            hint="Only run checks inside a local time window."
            checked={values.active_hours_enabled}
            onChange={(e) => {
              set("active_hours_enabled", e.target.checked);
            }}
          />

          {values.active_hours_enabled ? (
            <div className="card stack-sm">
              <div className="row">
                <Input
                  id={
                    values.schedule_kind === "interval" ? FIELD_IDS.schedule : "watch-active-start"
                  }
                  label="Start time (HH:MM)"
                  placeholder="09:00"
                  error={values.schedule_kind === "interval" ? errors.schedule : undefined}
                  value={values.active_hours_start}
                  onChange={(e) => {
                    set("active_hours_start", e.target.value);
                  }}
                />
                <Input
                  label="End time (HH:MM)"
                  placeholder="17:00"
                  value={values.active_hours_end}
                  onChange={(e) => {
                    set("active_hours_end", e.target.value);
                  }}
                />
              </div>
              <fieldset className="weekday-fieldset">
                <legend className="field-label">Active days</legend>
                <div className="row">
                  {WEEKDAYS.map(({ day, short, full }) => {
                    const checked = values.active_hours_days.includes(day);
                    return (
                      <label key={day} className="weekday-chip">
                        <input
                          type="checkbox"
                          aria-label={full}
                          checked={checked}
                          onChange={(e) => {
                            const next = e.target.checked
                              ? [...values.active_hours_days, day]
                              : values.active_hours_days.filter((d) => d !== day);
                            set("active_hours_days", next);
                          }}
                        />
                        <span>{short}</span>
                      </label>
                    );
                  })}
                </div>
              </fieldset>
            </div>
          ) : null}

          <SchedulePreviewPanel
            input={{
              schedule: buildScheduleSpec(values),
              interval_secs: partsToSecs(values.interval) ?? 300,
            }}
            validate={() => validateScheduleValues(values) ?? null}
          />
        </div>
      ),
    },
    {
      id: "request",
      label: tabLabel("Request", "request"),
      panel: (
        <div className="form-section">
          {errors.request ? (
            <p id={FIELD_IDS.request} className="field-error" role="alert" tabIndex={-1}>
              {errors.request}
            </p>
          ) : null}
          <Select
            id={errors.request ? "watch-request-method" : FIELD_IDS.request}
            label="HTTP method"
            value={values.request_method}
            options={METHOD_OPTIONS}
            onChange={(e) => {
              set("request_method", e.target.value as RequestMethod);
            }}
          />
          <Input
            label="Custom User-Agent"
            hint="Optional. Overrides Lookout's default User-Agent header."
            placeholder="LookoutMonitor/1.0"
            value={values.request_user_agent}
            onChange={(e) => {
              set("request_user_agent", e.target.value);
            }}
          />
          <Input
            label="Fetch timeout (seconds)"
            hint="Optional. Whole number from 1 to 120."
            inputMode="numeric"
            placeholder="30"
            value={values.request_timeout_secs}
            onChange={(e) => {
              set("request_timeout_secs", e.target.value);
            }}
          />

          <div className="stack-sm">
            <div className="row section-head">
              <span className="field-label">Custom headers</span>
              <Button
                size="sm"
                onClick={() => {
                  headerSeq.current += 1;
                  set("request_headers", [
                    ...values.request_headers,
                    { id: `new-${headerSeq.current}`, name: "", value: "", stored: false },
                  ]);
                }}
              >
                Add header
              </Button>
            </div>
            <p className="field-hint">
              Header values are stored encrypted and never read back. Stored headers show a{" "}
              <strong>set</strong> badge and keep their saved value unless you type a replacement or
              remove the row.
            </p>
            {values.request_headers.length === 0 ? (
              <p className="muted">No custom headers configured.</p>
            ) : (
              <ul className="header-editor-list">
                {values.request_headers.map((row, idx) => (
                  <li key={row.id} className="header-editor-row">
                    <Input
                      label={`Header ${idx + 1} name`}
                      placeholder="Authorization"
                      value={row.name}
                      disabled={row.stored}
                      onChange={(e) => {
                        const next = values.request_headers.map((r) =>
                          r.id === row.id ? { ...r, name: e.target.value } : r,
                        );
                        set("request_headers", next);
                      }}
                    />
                    <Input
                      label={`Header ${idx + 1} value`}
                      type="password"
                      autoComplete="off"
                      placeholder={row.stored ? "Leave blank to keep stored value" : "Header value"}
                      value={row.value}
                      onChange={(e) => {
                        const next = values.request_headers.map((r) =>
                          r.id === row.id ? { ...r, value: e.target.value } : r,
                        );
                        set("request_headers", next);
                      }}
                    />
                    <div className="header-editor-actions">
                      {row.stored && row.value === "" ? <Badge tone="info">set</Badge> : null}
                      <Button
                        size="sm"
                        aria-label={`Remove header ${row.name || idx + 1}`}
                        onClick={() => {
                          set(
                            "request_headers",
                            values.request_headers.filter((r) => r.id !== row.id),
                          );
                        }}
                      >
                        Remove
                      </Button>
                    </div>
                  </li>
                ))}
              </ul>
            )}
          </div>

          {values.request_method === "POST" || values.request_body_set ? (
            <div className="card stack-sm">
              <div className="row section-head">
                <span className="field-label">Request body</span>
                {values.request_body_set && values.request_body_mode === "keep" ? (
                  <Badge tone="info">set</Badge>
                ) : null}
              </div>
              {values.request_body_set && values.request_body_mode === "keep" ? (
                <div className="row">
                  <p className="muted">A request body is stored encrypted for this watch.</p>
                  <Button
                    size="sm"
                    onClick={() => {
                      set("request_body_mode", "replace");
                    }}
                  >
                    Replace body
                  </Button>
                  <Button
                    size="sm"
                    variant="danger"
                    onClick={() => {
                      set("request_body_mode", "clear");
                    }}
                  >
                    Clear body
                  </Button>
                </div>
              ) : values.request_body_mode === "clear" ? (
                <div className="row">
                  <p className="muted">Stored request body will be removed on save.</p>
                  <Button
                    size="sm"
                    onClick={() => {
                      set("request_body_mode", "keep");
                    }}
                  >
                    Keep stored body
                  </Button>
                </div>
              ) : (
                <Field
                  id="watch-request-body"
                  label="POST body"
                  hint="Sent only with POST requests. Stored encrypted."
                >
                  {(props) => (
                    <textarea
                      {...props}
                      className="textarea mono"
                      rows={4}
                      value={values.request_body}
                      onChange={(e) => {
                        set("request_body_mode", "replace");
                        set("request_body", e.target.value);
                      }}
                    />
                  )}
                </Field>
              )}
            </div>
          ) : null}
        </div>
      ),
    },
    {
      id: "triggers",
      label: tabLabel("Triggers", "triggers"),
      panel: (
        <div className="form-section">
          <p className="muted">
            Changes are always recorded. When trigger rules are set, alerts are only queued if at
            least one rule matches.
          </p>
          {errors.trigger_rules ? (
            <p className="field-error" role="alert">
              {errors.trigger_rules}
            </p>
          ) : null}
          <ListInput
            id="watch-trigger-appears"
            label="Alert when text appears"
            itemLabel="Appears text"
            hint="Case-insensitive. Alerts if any entry appears in the new text and was absent before."
            values={values.trigger_appears}
            onChange={(v) => {
              set("trigger_appears", v);
            }}
            placeholder="In stock"
            addLabel="Add appears text"
          />
          <ListInput
            id="watch-trigger-disappears"
            label="Alert when text disappears"
            itemLabel="Disappears text"
            hint="Case-insensitive. Alerts if any entry was present before and is gone now."
            values={values.trigger_disappears}
            onChange={(v) => {
              set("trigger_disappears", v);
            }}
            placeholder="Maintenance"
            addLabel="Add disappears text"
          />
          <ListInput
            id="watch-trigger-regex"
            label="Alert when changed line matches regex"
            itemLabel="Trigger regex"
            hint="Linear-time regular expressions tested against added or removed diff lines."
            values={values.trigger_regex}
            onChange={(v) => {
              set("trigger_regex", v);
            }}
            placeholder="(?i)hacked\\s+by"
            addLabel="Add trigger regex"
          />
          <Input
            id={FIELD_IDS.trigger_rules}
            label="Minimum change percent (0–100)"
            hint="Optional. Alert when at least this percentage of lines changed."
            inputMode="decimal"
            placeholder="e.g. 25"
            error={errors.trigger_rules}
            value={values.trigger_min_change_percent}
            onChange={(e) => {
              set("trigger_min_change_percent", e.target.value);
            }}
          />
        </div>
      ),
    },
    {
      id: "defacement",
      label: tabLabel("Defacement, AI & Retention", "defacement"),
      panel: (
        <div className="form-section">
          <Select
            label="Minimum alert severity"
            hint="Overrides each mapped channel's minimum severity when set."
            value={values.alert_min_severity}
            options={ALERT_SEVERITY_OPTIONS}
            onChange={(e) => {
              set("alert_min_severity", e.target.value as Severity | "inherit");
            }}
          />

          <Checkbox
            label="Ignore robots.txt"
            hint="Only enable for sites you own or have explicit permission to monitor."
            checked={values.ignore_robots}
            onChange={(e) => {
              set("ignore_robots", e.target.checked);
            }}
          />

          <ListInput
            id={FIELD_IDS.script_allowlist}
            label="Allowed third-party script hosts"
            itemLabel="Allowed script host"
            hint="Domain names (and their subdomains) ignored by the new_script_src rule, e.g. cdn.example.com."
            error={errors.script_allowlist}
            values={values.script_allowlist}
            onChange={(v) => {
              set("script_allowlist", v);
            }}
            placeholder="cdn.example.com"
            addLabel="Add allowed script host"
          />

          <div className="stack-sm">
            <h3 id={FIELD_IDS.severity_overrides} className="section-title">
              Rule severity overrides
            </h3>
            <p className="field-hint">
              Override the severity of individual defacement rules for this watch, or set a rule to{" "}
              <code>none</code> to turn it off.
            </p>
            {errors.severity_overrides ? (
              <p className="field-error" role="alert">
                {errors.severity_overrides}
              </p>
            ) : null}
            {rulesQuery.isPending ? (
              <p className="muted">Loading rules...</p>
            ) : rulesList.length === 0 ? (
              <p className="muted">Rule catalogue unavailable.</p>
            ) : (
              <div className="overrides-list">
                {rulesList.map((rule) => {
                  const current = values.severity_overrides[rule.id] ?? "default";
                  return (
                    <div key={rule.id} className="override-row">
                      <div>
                        <code>{rule.id}</code>
                        <div className="muted">{rule.description}</div>
                      </div>
                      <Select
                        label={`Severity override for ${rule.id}`}
                        value={current}
                        options={[
                          { value: "default", label: `Default (${rule.default_severity})` },
                          { value: "none", label: "Off (none)" },
                          ...SEVERITIES.filter((s) => s !== "none").map((s) => ({
                            value: s,
                            label: s,
                          })),
                        ]}
                        onChange={(e) => {
                          const val = e.target.value;
                          if (val === "default") {
                            const next = Object.fromEntries(
                              Object.entries(values.severity_overrides).filter(
                                ([k]) => k !== rule.id,
                              ),
                            );
                            set("severity_overrides", next);
                          } else {
                            set("severity_overrides", {
                              ...values.severity_overrides,
                              [rule.id]: val as Severity,
                            });
                          }
                        }}
                      />
                    </div>
                  );
                })}
              </div>
            )}
          </div>

          <div className="card stack-sm">
            <Switch
              id="watch-ai-enabled"
              label="AI change analysis for this watch"
              checked={values.ai_enabled}
              onChange={(checked) => {
                set("ai_enabled", checked);
              }}
            />
            <p className="field-hint">
              Off by default. When enabled, Lookout sends only the watch URL without query strings,
              heuristic signals, and a redacted unified diff to the configured AI provider — never
              full page bodies, cookies, headers, or secrets.{" "}
              <ExternalLink href={AI_DOCS_URL}>AI data handling documentation</ExternalLink>
            </p>
          </div>

          <div className="stack-sm">
            <h3 className="section-title">Retention overrides</h3>
            <p className="field-hint">
              Leave blank to inherit the instance setting. Enter <code>0</code> for no limit.
            </p>
            <div className="row">
              <Input
                id={FIELD_IDS.retention_days}
                label="Keep snapshots for (days)"
                inputMode="numeric"
                placeholder="Inherit"
                error={errors.retention_days}
                value={values.retention_days}
                onChange={(e) => {
                  set("retention_days", e.target.value);
                }}
              />
              <Input
                id={FIELD_IDS.retention_snapshots}
                label="Maximum snapshots to keep"
                inputMode="numeric"
                placeholder="Inherit"
                error={errors.retention_snapshots}
                value={values.retention_snapshots}
                onChange={(e) => {
                  set("retention_snapshots", e.target.value);
                }}
              />
            </div>
          </div>
        </div>
      ),
    },
  ];

  return (
    <form className="form" noValidate onSubmit={(e) => void handleSubmit(e)} aria-busy={pending}>
      <ErrorSummary
        errors={summary}
        focusKey={submitCount}
        onSelectField={(fieldId) => {
          const targetTab = FIELD_ID_TO_TAB.get(fieldId);
          if (targetTab) setTab(targetTab);
        }}
      />

      <Tabs
        label="Watch settings sections"
        items={tabItems}
        value={tab}
        onChange={(id) => {
          setTab(id as WatchTabId);
        }}
      />

      <div className="form-actions">
        <Button type="submit" variant="primary" loading={pending} disabled={pending}>
          {submitLabel}
        </Button>
        <Button onClick={onCancel} disabled={pending}>
          Cancel
        </Button>
      </div>
    </form>
  );
}
