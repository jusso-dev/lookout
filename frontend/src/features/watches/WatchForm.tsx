import { useRef, useState, type SubmitEvent } from "react";
import { isApiError } from "../../api/client";
import {
  EXTRACT_MODES,
  RENDER_MODES,
  REQUEST_METHODS,
  SEVERITIES,
  WAIT_STRATEGIES,
  type ExtractMode,
  type RenderMode,
  type RequestMethod,
  type Severity,
  type WaitStrategy,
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
import { formatNumber, severityLabel, t } from "../../i18n";
import {
  CUSTOM_PRESET,
  INTERVAL_PRESETS,
  MIN_INTERVAL_SECS,
  partsToSecs,
  type IntervalUnit,
} from "../../lib/interval";
import { AI_DOCS_URL } from "../changes/AiPanel";
import { useRules } from "../changes/hooks";
import { TagPicker } from "../tags/TagPicker";
import { FilterPreviewPanel } from "./FilterPreviewPanel";
import { SchedulePreviewPanel } from "./SchedulePreviewPanel";
import {
  MAX_PATTERNS,
  MAX_TIMEOUT_SECS,
  buildScheduleSpec,
  CUSTOM_VIEWPORT_PRESET,
  initialValues,
  mapServerErrors,
  matchViewportPreset,
  toWatchInput,
  validateScheduleValues,
  validateSelectorField,
  validateUrl,
  validateWatch,
  VIEWPORT_PRESETS,
  type WatchErrors,
  type WatchField,
  type WatchFormValues,
} from "./validation";

export type WatchTabId =
  "general" | "filters" | "visual" | "schedule" | "request" | "triggers" | "defacement";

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
  render_mode: "watch-render-mode",
  viewport_width: "watch-viewport-width",
  viewport_height: "watch-viewport-height",
  wait_until: "watch-wait-until",
  visual_threshold_pct: "watch-visual-threshold",
  mask_selectors: "watch-mask-selectors",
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
  render_mode: "visual",
  viewport_width: "visual",
  viewport_height: "visual",
  wait_until: "visual",
  visual_threshold_pct: "visual",
  mask_selectors: "visual",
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
  "render_mode",
  "viewport_width",
  "viewport_height",
  "wait_until",
  "visual_threshold_pct",
  "mask_selectors",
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
  { value: CUSTOM_PRESET, label: t("interval.custom") },
];

const UNIT_OPTIONS = [
  { value: "seconds", label: t("interval.unit.seconds") },
  { value: "minutes", label: t("interval.unit.minutes") },
  { value: "hours", label: t("interval.unit.hours") },
] as const;

const EXTRACT_MODE_LABELS: Record<ExtractMode, string> = {
  html: t("watchForm.extractHtml"),
  text: t("watchForm.extractText"),
  json: t("watchForm.extractJson"),
  feed: t("watchForm.extractFeed"),
  pdf: t("watchForm.extractPdf"),
};

const EXTRACT_MODE_OPTIONS = EXTRACT_MODES.map((m) => ({
  value: m,
  label: EXTRACT_MODE_LABELS[m],
}));

const RENDER_MODE_LABELS: Record<RenderMode, string> = {
  http: "Plain HTTP fetch (default)",
  browser: "Headless browser (with screenshots)",
};

const RENDER_MODE_OPTIONS = RENDER_MODES.map((m) => ({
  value: m,
  label: RENDER_MODE_LABELS[m],
}));

const WAIT_STRATEGY_LABELS: Record<WaitStrategy, string> = {
  networkidle: "Network idle (recommended for JS apps)",
  load: "Page load event",
  domcontentloaded: "DOM content loaded",
};

const WAIT_STRATEGY_OPTIONS = WAIT_STRATEGIES.map((w) => ({
  value: w,
  label: WAIT_STRATEGY_LABELS[w],
}));

const VIEWPORT_PRESET_OPTIONS = [
  ...VIEWPORT_PRESETS.map((p) => ({ value: p.id, label: p.label })),
  { value: CUSTOM_VIEWPORT_PRESET, label: "Custom dimensions..." },
];

const SCHEDULE_KIND_OPTIONS = [
  { value: "interval", label: t("watchForm.scheduleFixed") },
  { value: "cron", label: t("watchForm.scheduleCron") },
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
  { day: 1, short: t("watchForm.weekday.1.short"), full: t("watchForm.weekday.1.full") },
  { day: 2, short: t("watchForm.weekday.2.short"), full: t("watchForm.weekday.2.full") },
  { day: 3, short: t("watchForm.weekday.3.short"), full: t("watchForm.weekday.3.full") },
  { day: 4, short: t("watchForm.weekday.4.short"), full: t("watchForm.weekday.4.full") },
  { day: 5, short: t("watchForm.weekday.5.short"), full: t("watchForm.weekday.5.full") },
  { day: 6, short: t("watchForm.weekday.6.short"), full: t("watchForm.weekday.6.full") },
  { day: 7, short: t("watchForm.weekday.7.short"), full: t("watchForm.weekday.7.full") },
] as const;

const METHOD_OPTIONS = REQUEST_METHODS.map((m) => ({ value: m, label: m }));

const ALERT_SEVERITY_OPTIONS = [
  { value: "inherit", label: t("watchForm.useChannelDefault") },
  ...SEVERITIES.map((s) => ({ value: s, label: severityLabel(s) })),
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
        setFormError({ message: t("watchForm.saveFailed"), requestId: null });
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
        ? t("common.withRequestId", { message: formError.message, requestId: formError.requestId })
        : formError.message,
    });
  }

  function errorCountFor(tId: WatchTabId): number {
    return FIELD_ORDER.filter((f) => FIELD_TAB[f] === tId && Boolean(errors[f])).length;
  }

  function tabLabel(name: string, tId: WatchTabId) {
    const count = errorCountFor(tId);
    if (count === 0) return name;
    return (
      <>
        {name}{" "}
        <Badge tone="danger" srPrefix={t("watchForm.tabErrorsPrefix")}>
          {formatNumber(count)}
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
    { value: TZ_DEFAULT, label: t("watchForm.timezoneDefault") },
    ...COMMON_TIMEZONES.map((z) => ({ value: z, label: z })),
    { value: TZ_CUSTOM, label: t("watchForm.timezoneCustomOption") },
  ];

  const rulesList = rulesQuery.data ? Array.from(rulesQuery.data.values()) : [];

  const tabItems: TabItem[] = [
    {
      id: "general",
      label: tabLabel(t("watchForm.tabGeneral"), "general"),
      panel: (
        <div className="form-section">
          <Input
            id={FIELD_IDS.url}
            label={t("watchDetail.url")}
            required
            type="url"
            inputMode="url"
            autoComplete="url"
            spellCheck={false}
            hint={t("watchForm.urlHint")}
            error={errors.url}
            value={values.url}
            onChange={(e) => {
              set("url", e.target.value);
            }}
          />
          <Input
            id={FIELD_IDS.name}
            label={t("account.nameLabel")}
            hint={t("watchForm.nameHint")}
            error={errors.name}
            value={values.name}
            autoComplete="off"
            onChange={(e) => {
              set("name", e.target.value);
            }}
          />
          <Checkbox
            label={t("common.enabled")}
            hint={t("watchForm.enabledHint")}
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
      label: tabLabel(t("watchForm.tabFilters"), "filters"),
      panel: (
        <div className="form-section">
          <p className="muted">{t("watchForm.filtersNotice")}</p>
          <Select
            id={FIELD_IDS.extract_mode}
            label={t("watchForm.extractModeLabel")}
            hint={t("watchForm.extractModeHint")}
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
              label={t("watchForm.jsonPathLabel")}
              hint={t("watchForm.jsonPathHint")}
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
            label={t("watchDetail.includeSelectors")}
            itemLabel={t("watchForm.includeItemLabel")}
            hint={t("watchForm.includeHint")}
            error={errors.include_selectors}
            values={values.include_selectors}
            onChange={(v) => {
              set("include_selectors", v);
            }}
            placeholder="main, #content"
            addLabel={t("watchForm.includeAdd")}
          />
          <ListInput
            id={FIELD_IDS.exclude_selectors}
            label={t("watchDetail.excludeSelectors")}
            itemLabel={t("watchForm.excludeItemLabel")}
            hint={t("watchForm.excludeHint")}
            error={errors.exclude_selectors}
            values={values.exclude_selectors}
            onChange={(v) => {
              set("exclude_selectors", v);
            }}
            placeholder="nav, footer"
            addLabel={t("watchForm.excludeAdd")}
          />
          <ListInput
            id={FIELD_IDS.ignore_selectors}
            label={t("watchDetail.ignoreSelectors")}
            itemLabel={t("watchForm.ignoreItemLabel")}
            hint={t("watchForm.ignoreHint")}
            error={errors.ignore_selectors}
            values={values.ignore_selectors}
            onChange={(v) => {
              set("ignore_selectors", v);
            }}
            placeholder=".timestamp"
            addLabel={t("watchForm.ignoreAdd")}
          />
          <ListInput
            id={FIELD_IDS.ignore_text}
            label={t("watchForm.ignoreTextLabel")}
            itemLabel={t("watchForm.ignoreTextLabel")}
            hint={t("watchForm.ignoreTextHint", { max: formatNumber(MAX_PATTERNS) })}
            error={errors.ignore_text}
            values={values.ignore_text}
            onChange={(v) => {
              set("ignore_text", v);
            }}
            placeholder={t("watchForm.ignoreTextPlaceholder")}
            addLabel={t("watchForm.ignoreTextAdd")}
          />
          <ListInput
            id={FIELD_IDS.ignore_regex}
            label={t("watchForm.ignoreRegexLabel")}
            itemLabel={t("watchForm.ignoreRegexLabel")}
            hint={t("watchForm.ignoreRegexHint", { max: formatNumber(MAX_PATTERNS) })}
            error={errors.ignore_regex}
            values={values.ignore_regex}
            onChange={(v) => {
              set("ignore_regex", v);
            }}
            placeholder="\\d{4}-\\d{2}-\\d{2}"
            addLabel={t("watchForm.ignoreRegexAdd")}
          />
          <Checkbox
            label={t("watchForm.ignoreWhitespaceLabel")}
            hint={t("watchForm.ignoreWhitespaceHint")}
            checked={values.ignore_whitespace}
            onChange={(e) => {
              set("ignore_whitespace", e.target.checked);
            }}
          />
          <Checkbox
            label={t("watchForm.ignoreCaseLabel")}
            hint={t("watchForm.ignoreCaseHint")}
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
              return first ? t("watchForm.fixFormFirst", { error: first }) : null;
            }}
          />
        </div>
      ),
    },
    {
      id: "visual",
      label: tabLabel("Visual", "visual"),
      panel: (
        <div className="form-section">
          <p className="muted">
            Browser rendering uses the optional browser sidecar to execute JavaScript and capture
            full-page screenshots for visual comparison. When the sidecar is unavailable, checks
            fall back to plain HTTP fetch automatically.
          </p>
          <Select
            id={FIELD_IDS.render_mode}
            label="Render mode"
            hint="Use browser mode for JavaScript-rendered pages or visual screenshot comparison."
            error={errors.render_mode}
            value={values.render_mode}
            options={RENDER_MODE_OPTIONS}
            onChange={(e) => {
              set("render_mode", e.target.value as RenderMode);
            }}
          />
          {values.render_mode === "browser" ? (
            <>
              <Select
                id="watch-viewport-preset"
                label="Viewport preset"
                hint="Controls the browser window dimensions used to capture screenshots."
                value={values.viewport_preset}
                options={VIEWPORT_PRESET_OPTIONS}
                onChange={(e) => {
                  const nextPreset = e.target.value;
                  const preset = VIEWPORT_PRESETS.find((p) => p.id === nextPreset);
                  if (preset) {
                    setValues((v) => ({
                      ...v,
                      viewport_preset: preset.id,
                      viewport_width: String(preset.width),
                      viewport_height: String(preset.height),
                    }));
                  } else {
                    set("viewport_preset", CUSTOM_VIEWPORT_PRESET);
                  }
                }}
              />
              {values.viewport_preset === CUSTOM_VIEWPORT_PRESET ? (
                <div className="row">
                  <Input
                    id={FIELD_IDS.viewport_width}
                    label="Viewport width (px)"
                    hint="320 to 3840."
                    inputMode="numeric"
                    error={errors.viewport_width}
                    value={values.viewport_width}
                    onChange={(e) => {
                      const nextW = e.target.value;
                      setValues((v) => ({
                        ...v,
                        viewport_width: nextW,
                        viewport_preset: matchViewportPreset(
                          Number(nextW),
                          Number(v.viewport_height),
                        ),
                      }));
                    }}
                  />
                  <Input
                    id={FIELD_IDS.viewport_height}
                    label="Viewport height (px)"
                    hint="240 to 2160."
                    inputMode="numeric"
                    error={errors.viewport_height}
                    value={values.viewport_height}
                    onChange={(e) => {
                      const nextH = e.target.value;
                      setValues((v) => ({
                        ...v,
                        viewport_height: nextH,
                        viewport_preset: matchViewportPreset(
                          Number(v.viewport_width),
                          Number(nextH),
                        ),
                      }));
                    }}
                  />
                </div>
              ) : null}
              <Select
                id={FIELD_IDS.wait_until}
                label="Wait strategy"
                hint="When the browser considers the page ready to snapshot."
                error={errors.wait_until}
                value={values.wait_until}
                options={WAIT_STRATEGY_OPTIONS}
                onChange={(e) => {
                  set("wait_until", e.target.value as WaitStrategy);
                }}
              />
              <Input
                id={FIELD_IDS.visual_threshold_pct}
                label="Visual change threshold (%)"
                hint="Percentage of changed pixels (0–100) required to trigger a visual_change signal. Default is 1."
                inputMode="decimal"
                placeholder="1"
                error={errors.visual_threshold_pct}
                value={values.visual_threshold_pct}
                onChange={(e) => {
                  set("visual_threshold_pct", e.target.value);
                }}
              />
              <ListInput
                id={FIELD_IDS.mask_selectors}
                label="Mask selectors"
                itemLabel="Mask selector"
                hint="CSS selectors painted over before taking the screenshot (for example carousels, ads, or clocks). XPath is not supported."
                error={errors.mask_selectors}
                values={values.mask_selectors}
                onChange={(v) => {
                  set("mask_selectors", v);
                }}
                placeholder=".carousel, .ad-banner"
                addLabel="Add mask selector"
              />
            </>
          ) : null}
        </div>
      ),
    },
    {
      id: "schedule",
      label: tabLabel(t("watchForm.tabSchedule"), "schedule"),
      panel: (
        <div className="form-section">
          <Select
            id="watch-schedule-kind"
            label={t("watchForm.scheduleTypeLabel")}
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
                label={t("watchForm.checkIntervalLabel")}
                hint={t("watchForm.checkIntervalHint", { min: formatNumber(MIN_INTERVAL_SECS) })}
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
                    label={t("watchForm.customIntervalLabel")}
                    inputMode="numeric"
                    error={errors.interval}
                    value={values.interval.amount}
                    onChange={(e) => {
                      set("interval", { ...values.interval, amount: e.target.value });
                    }}
                  />
                  <Select
                    label={t("watchForm.unitLabel")}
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
              label={t("watchForm.cronLabel")}
              required
              hint={t("watchForm.cronHint")}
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
            label={t("watchForm.timezoneLabel")}
            hint={t("watchForm.timezoneHint")}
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
              label={t("watchForm.timezoneCustomLabel")}
              placeholder={t("watchForm.timezoneCustomPlaceholder")}
              spellCheck={false}
              value={values.timezone}
              onChange={(e) => {
                set("timezone", e.target.value);
              }}
            />
          ) : null}

          <Checkbox
            label={t("watchForm.activeHoursLabel")}
            hint={t("watchForm.activeHoursHint")}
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
                  label={t("watchForm.startTimeLabel")}
                  placeholder="09:00"
                  error={values.schedule_kind === "interval" ? errors.schedule : undefined}
                  value={values.active_hours_start}
                  onChange={(e) => {
                    set("active_hours_start", e.target.value);
                  }}
                />
                <Input
                  label={t("watchForm.endTimeLabel")}
                  placeholder="17:00"
                  value={values.active_hours_end}
                  onChange={(e) => {
                    set("active_hours_end", e.target.value);
                  }}
                />
              </div>
              <fieldset className="weekday-fieldset">
                <legend className="field-label">{t("watchForm.activeDaysLegend")}</legend>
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
      label: tabLabel(t("watchForm.tabRequest"), "request"),
      panel: (
        <div className="form-section">
          {errors.request ? (
            <p id={FIELD_IDS.request} className="field-error" role="alert" tabIndex={-1}>
              {errors.request}
            </p>
          ) : null}
          <Select
            id={errors.request ? "watch-request-method" : FIELD_IDS.request}
            label={t("watchForm.httpMethodLabel")}
            value={values.request_method}
            options={METHOD_OPTIONS}
            onChange={(e) => {
              set("request_method", e.target.value as RequestMethod);
            }}
          />
          <Input
            label={t("watchForm.userAgentLabel")}
            hint={t("watchForm.userAgentHint")}
            placeholder="LookoutMonitor/1.0"
            value={values.request_user_agent}
            onChange={(e) => {
              set("request_user_agent", e.target.value);
            }}
          />
          <Input
            label={t("watchForm.timeoutLabel")}
            hint={t("watchForm.timeoutHint", { max: formatNumber(MAX_TIMEOUT_SECS) })}
            inputMode="numeric"
            placeholder="30"
            value={values.request_timeout_secs}
            onChange={(e) => {
              set("request_timeout_secs", e.target.value);
            }}
          />

          <div className="stack-sm">
            <div className="row section-head">
              <span className="field-label">{t("watchForm.customHeadersLabel")}</span>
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
                {t("watchForm.addHeader")}
              </Button>
            </div>
            <p className="field-hint">
              {t("watchForm.headersHintPrefix")} <strong>{t("common.set")}</strong>{" "}
              {t("watchForm.headersHintSuffix")}
            </p>
            {values.request_headers.length === 0 ? (
              <p className="muted">{t("watchForm.noHeaders")}</p>
            ) : (
              <ul className="header-editor-list">
                {values.request_headers.map((row, idx) => (
                  <li key={row.id} className="header-editor-row">
                    <Input
                      label={t("watchForm.headerNameLabel", { index: formatNumber(idx + 1) })}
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
                      label={t("watchForm.headerValueLabel", { index: formatNumber(idx + 1) })}
                      type="password"
                      autoComplete="off"
                      placeholder={
                        row.stored
                          ? t("watchForm.headerValueKeepPlaceholder")
                          : t("watchForm.headerValuePlaceholder")
                      }
                      value={row.value}
                      onChange={(e) => {
                        const next = values.request_headers.map((r) =>
                          r.id === row.id ? { ...r, value: e.target.value } : r,
                        );
                        set("request_headers", next);
                      }}
                    />
                    <div className="header-editor-actions">
                      {row.stored && row.value === "" ? (
                        <Badge tone="info">{t("common.set")}</Badge>
                      ) : null}
                      <Button
                        size="sm"
                        aria-label={t("watchForm.removeHeaderAria", {
                          target: row.name || idx + 1,
                        })}
                        onClick={() => {
                          set(
                            "request_headers",
                            values.request_headers.filter((r) => r.id !== row.id),
                          );
                        }}
                      >
                        {t("common.remove")}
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
                <span className="field-label">{t("watchForm.requestBodyLabel")}</span>
                {values.request_body_set && values.request_body_mode === "keep" ? (
                  <Badge tone="info">{t("common.set")}</Badge>
                ) : null}
              </div>
              {values.request_body_set && values.request_body_mode === "keep" ? (
                <div className="row">
                  <p className="muted">{t("watchForm.bodyStoredNotice")}</p>
                  <Button
                    size="sm"
                    onClick={() => {
                      set("request_body_mode", "replace");
                    }}
                  >
                    {t("watchForm.replaceBody")}
                  </Button>
                  <Button
                    size="sm"
                    variant="danger"
                    onClick={() => {
                      set("request_body_mode", "clear");
                    }}
                  >
                    {t("watchForm.clearBody")}
                  </Button>
                </div>
              ) : values.request_body_mode === "clear" ? (
                <div className="row">
                  <p className="muted">{t("watchForm.bodyClearNotice")}</p>
                  <Button
                    size="sm"
                    onClick={() => {
                      set("request_body_mode", "keep");
                    }}
                  >
                    {t("watchForm.keepStoredBody")}
                  </Button>
                </div>
              ) : (
                <Field
                  id="watch-request-body"
                  label={t("watchForm.postBodyLabel")}
                  hint={t("watchForm.postBodyHint")}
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
      label: tabLabel(t("watchForm.tabTriggers"), "triggers"),
      panel: (
        <div className="form-section">
          <p className="muted">{t("watchForm.triggersNotice")}</p>
          {errors.trigger_rules ? (
            <p className="field-error" role="alert">
              {errors.trigger_rules}
            </p>
          ) : null}
          <ListInput
            id="watch-trigger-appears"
            label={t("watchForm.appearsLabel")}
            itemLabel={t("watchForm.appearsItemLabel")}
            hint={t("watchForm.appearsHint")}
            values={values.trigger_appears}
            onChange={(v) => {
              set("trigger_appears", v);
            }}
            placeholder={t("watchForm.appearsPlaceholder")}
            addLabel={t("watchForm.appearsAdd")}
          />
          <ListInput
            id="watch-trigger-disappears"
            label={t("watchForm.disappearsLabel")}
            itemLabel={t("watchForm.disappearsItemLabel")}
            hint={t("watchForm.disappearsHint")}
            values={values.trigger_disappears}
            onChange={(v) => {
              set("trigger_disappears", v);
            }}
            placeholder={t("watchForm.disappearsPlaceholder")}
            addLabel={t("watchForm.disappearsAdd")}
          />
          <ListInput
            id="watch-trigger-regex"
            label={t("watchForm.regexLabel")}
            itemLabel={t("watchForm.regexItemLabel")}
            hint={t("watchForm.regexHint")}
            values={values.trigger_regex}
            onChange={(v) => {
              set("trigger_regex", v);
            }}
            placeholder="(?i)hacked\\s+by"
            addLabel={t("watchForm.regexAdd")}
          />
          <Input
            id={FIELD_IDS.trigger_rules}
            label={t("watchForm.minChangePercentLabel")}
            hint={t("watchForm.minChangePercentHint")}
            inputMode="decimal"
            placeholder={t("watchForm.minChangePercentPlaceholder")}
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
      label: tabLabel(t("watchForm.tabDefacement"), "defacement"),
      panel: (
        <div className="form-section">
          <Select
            label={t("watchForm.alertMinSeverityLabel")}
            hint={t("watchForm.alertMinSeverityHint")}
            value={values.alert_min_severity}
            options={ALERT_SEVERITY_OPTIONS}
            onChange={(e) => {
              set("alert_min_severity", e.target.value as Severity | "inherit");
            }}
          />

          <Checkbox
            label={t("watchForm.ignoreRobotsLabel")}
            hint={t("watchForm.ignoreRobotsHint")}
            checked={values.ignore_robots}
            onChange={(e) => {
              set("ignore_robots", e.target.checked);
            }}
          />

          <ListInput
            id={FIELD_IDS.script_allowlist}
            label={t("watchForm.allowlistLabel")}
            itemLabel={t("watchForm.allowlistItemLabel")}
            hint={t("watchForm.allowlistHint")}
            error={errors.script_allowlist}
            values={values.script_allowlist}
            onChange={(v) => {
              set("script_allowlist", v);
            }}
            placeholder="cdn.example.com"
            addLabel={t("watchForm.allowlistAdd")}
          />

          <div className="stack-sm">
            <h3 id={FIELD_IDS.severity_overrides} className="section-title">
              {t("watchForm.ruleOverridesHeading")}
            </h3>
            <p className="field-hint">
              {t("watchForm.ruleOverridesHintPrefix")} <code>none</code>{" "}
              {t("watchForm.ruleOverridesHintSuffix")}
            </p>
            {errors.severity_overrides ? (
              <p className="field-error" role="alert">
                {errors.severity_overrides}
              </p>
            ) : null}
            {rulesQuery.isPending ? (
              <p className="muted">{t("watchForm.loadingRules")}</p>
            ) : rulesList.length === 0 ? (
              <p className="muted">{t("watchForm.rulesUnavailable")}</p>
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
                        label={t("watchForm.ruleOverrideLabel", { ruleId: rule.id })}
                        value={current}
                        options={[
                          {
                            value: "default",
                            label: t("watchForm.ruleDefaultOption", {
                              severity: severityLabel(rule.default_severity),
                            }),
                          },
                          { value: "none", label: t("watchForm.ruleOffOption") },
                          ...SEVERITIES.filter((s) => s !== "none").map((s) => ({
                            value: s,
                            label: severityLabel(s),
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
              label={t("watchForm.aiSwitchLabel")}
              checked={values.ai_enabled}
              onChange={(checked) => {
                set("ai_enabled", checked);
              }}
            />
            <p className="field-hint">
              {t("watchForm.aiHint")}{" "}
              <ExternalLink href={AI_DOCS_URL}>{t("watchForm.aiDocsLink")}</ExternalLink>
            </p>
          </div>

          <div className="stack-sm">
            <h3 className="section-title">{t("watchForm.retentionOverridesHeading")}</h3>
            <p className="field-hint">
              {t("watchForm.retentionHintPrefix")} <code>0</code>{" "}
              {t("watchForm.retentionHintSuffix")}
            </p>
            <div className="row">
              <Input
                id={FIELD_IDS.retention_days}
                label={t("watchForm.retentionDaysLabel")}
                inputMode="numeric"
                placeholder={t("watchForm.inheritPlaceholder")}
                error={errors.retention_days}
                value={values.retention_days}
                onChange={(e) => {
                  set("retention_days", e.target.value);
                }}
              />
              <Input
                id={FIELD_IDS.retention_snapshots}
                label={t("watchForm.retentionSnapshotsLabel")}
                inputMode="numeric"
                placeholder={t("watchForm.inheritPlaceholder")}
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
        label={t("watchForm.tabsAria")}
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
          {t("common.cancel")}
        </Button>
      </div>
    </form>
  );
}
