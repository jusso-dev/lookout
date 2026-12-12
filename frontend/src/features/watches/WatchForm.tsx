import { useRef, useState, type SubmitEvent } from "react";
import { isApiError } from "../../api/client";
import type { Watch, WatchInput } from "../../api/types";
import { Button } from "../../components/Button";
import { Checkbox } from "../../components/Checkbox";
import { ErrorSummary, type ErrorSummaryItem } from "../../components/ErrorSummary";
import { Input } from "../../components/Input";
import { ListInput } from "../../components/ListInput";
import { Select } from "../../components/Select";
import { CUSTOM_PRESET, INTERVAL_PRESETS, type IntervalUnit } from "../../lib/interval";
import { FilterPreviewPanel } from "./FilterPreviewPanel";
import {
  initialValues,
  mapServerErrors,
  toWatchInput,
  validateSelectorField,
  validateUrl,
  validateWatch,
  type WatchErrors,
  type WatchField,
  type WatchFormValues,
} from "./validation";

const FIELD_IDS: Record<WatchField, string> = {
  url: "watch-url",
  name: "watch-name",
  interval: "watch-interval",
  include_selectors: "watch-include",
  exclude_selectors: "watch-exclude",
  ignore_selectors: "watch-ignore",
};

/** Error summary order follows the visual field order. */
const FIELD_ORDER: WatchField[] = [
  "url",
  "name",
  "interval",
  "include_selectors",
  "exclude_selectors",
  "ignore_selectors",
];

const PRESET_OPTIONS = [
  ...INTERVAL_PRESETS.map((p) => ({ value: p.value, label: p.label })),
  { value: CUSTOM_PRESET, label: "Custom" },
];

const UNIT_OPTIONS = [
  { value: "seconds", label: "seconds" },
  { value: "minutes", label: "minutes" },
  { value: "hours", label: "hours" },
] as const;

export interface WatchFormProps {
  watch?: Watch;
  submitLabel: string;
  onSubmit: (input: WatchInput) => Promise<unknown>;
  onCancel: () => void;
}

/**
 * Add/edit form. Validates on submit with rules that mirror the API, shows
 * inline errors plus a focused summary, and maps 400 `details` from the
 * server onto the same fields. A ref guard makes double submit impossible
 * even before React re-renders the disabled button.
 */
export function WatchForm({ watch, submitLabel, onSubmit, onCancel }: WatchFormProps) {
  const [values, setValues] = useState<WatchFormValues>(() => initialValues(watch));
  const [errors, setErrors] = useState<WatchErrors>({});
  const [formError, setFormError] = useState<{ message: string; requestId: string | null } | null>(
    null,
  );
  const [submitCount, setSubmitCount] = useState(0);
  const [pending, setPending] = useState(false);
  const inFlight = useRef(false);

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
      await onSubmit(toWatchInput(values));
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

  const custom = values.interval.preset === CUSTOM_PRESET;
  const asInput = toWatchInput(values);

  return (
    <form className="form" noValidate onSubmit={(e) => void handleSubmit(e)} aria-busy={pending}>
      <ErrorSummary errors={summary} focusKey={submitCount} />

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
        <Select
          id={FIELD_IDS.interval}
          label="Check interval"
          hint="Minimum 60 seconds."
          error={custom ? undefined : errors.interval}
          value={values.interval.preset}
          options={PRESET_OPTIONS}
          onChange={(e) => {
            set("interval", { ...values.interval, preset: e.target.value });
          }}
        />
        {custom ? (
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
        <Checkbox
          label="Enabled"
          hint="Paused watches keep their history but are not checked."
          checked={values.enabled}
          onChange={(e) => {
            set("enabled", e.target.checked);
          }}
        />
      </div>

      <fieldset className="form-section">
        <legend className="section-title">Content filters</legend>
        <ListInput
          id={FIELD_IDS.include_selectors}
          label="Include selectors"
          itemLabel="Include selector"
          hint="Only compare content inside these CSS selectors. Leave empty to use the whole page."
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
            setErrors(fieldErrors);
            const first = Object.values(fieldErrors)[0];
            return first ? `Fix the form first: ${first}` : null;
          }}
        />
      </fieldset>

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
