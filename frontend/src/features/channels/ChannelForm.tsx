import { useId, useState } from "react";
import { isApiError } from "../../api/client";
import { SEVERITIES, type Channel } from "../../api/types";
import { Button } from "../../components/Button";
import { Checkbox } from "../../components/Checkbox";
import { ErrorSummary, type ErrorSummaryItem } from "../../components/ErrorSummary";
import { Input } from "../../components/Input";
import { Select } from "../../components/Select";
import { useSaveChannel } from "./hooks";
import {
  channelValues,
  generateSecret,
  toChannelInput,
  validateChannel,
  type ChannelErrors,
  type ChannelField,
  type ChannelFormValues,
} from "./validation";

const SEVERITY_OPTIONS = SEVERITIES.map((s) => ({
  value: s,
  label: s === "none" ? "Every change" : `${s[0]?.toUpperCase() ?? ""}${s.slice(1)} and above`,
}));

const ORDER: ChannelField[] = ["url", "name", "secret", "min_severity"];

export interface ChannelFormProps {
  channel?: Channel;
  onDone: (saved: Channel) => void;
  onCancel: () => void;
}

/**
 * Add or edit a webhook channel. The signing secret is write-only: the API
 * only says whether one is set, so editing shows "set" with a replace
 * action and never a value.
 */
export function ChannelForm({ channel, onDone, onCancel }: ChannelFormProps) {
  const ids = useId();
  const fieldId = (f: ChannelField) => `${ids}-${f}`;
  const [values, setValues] = useState<ChannelFormValues>(() => channelValues(channel));
  const [replacing, setReplacing] = useState(!channel);
  const [errors, setErrors] = useState<ChannelErrors>({});
  const [formError, setFormError] = useState<string | null>(null);
  const [submits, setSubmits] = useState(0);
  const save = useSaveChannel(channel?.id ?? null);

  const set = <K extends keyof ChannelFormValues>(k: K, v: ChannelFormValues[K]) => {
    setValues((prev) => ({ ...prev, [k]: v }));
  };

  const summary: ErrorSummaryItem[] = ORDER.flatMap((f) => {
    const m = errors[f];
    return m ? [{ fieldId: fieldId(f), message: m }] : [];
  });
  if (formError) summary.push({ fieldId: fieldId("url"), message: formError });

  return (
    <form
      className="form"
      noValidate
      aria-busy={save.isPending}
      onSubmit={(e) => {
        e.preventDefault();
        if (save.isPending) return;
        setFormError(null);
        const errs = validateChannel(values, !channel || replacing);
        setErrors(errs);
        if (Object.keys(errs).length > 0) {
          setSubmits((n) => n + 1);
          return;
        }
        save.mutate(toChannelInput(values, channel), {
          onSuccess: (saved) => {
            // Drop the secret from memory as soon as the server has it.
            setValues((v) => ({ ...v, secret: "" }));
            onDone(saved);
          },
          onError: (err) => {
            const fields = isApiError(err) ? err.fieldErrors() : {};
            const mapped: ChannelErrors = {};
            for (const f of ORDER) if (fields[f]) mapped[f] = fields[f];
            if (Object.keys(mapped).length > 0) setErrors(mapped);
            else
              setFormError(
                isApiError(err) && err.requestId
                  ? `${err.message} (request id ${err.requestId})`
                  : err.message,
              );
            setSubmits((n) => n + 1);
          },
        });
      }}
    >
      <ErrorSummary errors={summary} focusKey={submits} />
      <Input
        id={fieldId("url")}
        label="Webhook URL"
        required
        type="url"
        inputMode="url"
        spellCheck={false}
        autoComplete="off"
        hint="Lookout POSTs a signed JSON ChangeEvent here. Slack incoming webhooks work too."
        error={errors.url}
        value={values.url}
        onChange={(e) => {
          set("url", e.target.value);
        }}
      />
      <Input
        id={fieldId("name")}
        label="Name"
        hint="Optional. Defaults to the webhook host."
        autoComplete="off"
        error={errors.name}
        value={values.name}
        onChange={(e) => {
          set("name", e.target.value);
        }}
      />
      {replacing ? (
        <div className="stack-sm">
          <Input
            id={fieldId("secret")}
            label={channel ? "New signing secret" : "Signing secret"}
            required
            type="password"
            autoComplete="new-password"
            spellCheck={false}
            hint="16 to 512 characters, no spaces. Used for the X-Lookout-Signature HMAC. It cannot be shown again after saving."
            error={errors.secret}
            value={values.secret}
            onChange={(e) => {
              set("secret", e.target.value);
            }}
          />
          <div className="row">
            <Button
              size="sm"
              onClick={() => {
                set("secret", generateSecret());
              }}
            >
              Generate a secret
            </Button>
            {channel ? (
              <Button
                size="sm"
                variant="ghost"
                onClick={() => {
                  setReplacing(false);
                  set("secret", "");
                  setErrors((e) => ({ ...e, secret: undefined }));
                }}
              >
                Keep the current secret
              </Button>
            ) : null}
          </div>
          {values.secret ? (
            <p className="muted">
              Copy the secret into your receiver before saving. Lookout never shows it again.
            </p>
          ) : null}
        </div>
      ) : (
        <div className="field">
          <span className="field-label" id={fieldId("secret")}>
            Signing secret
          </span>
          <div className="row">
            <span className={`badge ${channel?.secret_set ? "badge-success" : "badge-warning"}`}>
              {channel?.secret_set ? "set" : "not set"}
            </span>
            <Button
              size="sm"
              onClick={() => {
                setReplacing(true);
              }}
            >
              Replace secret
            </Button>
          </div>
        </div>
      )}
      <Select
        id={fieldId("min_severity")}
        label="Minimum severity"
        hint="Changes below this severity do not alert on this channel."
        error={errors.min_severity}
        value={values.min_severity}
        options={SEVERITY_OPTIONS}
        onChange={(e) => {
          set("min_severity", e.target.value as ChannelFormValues["min_severity"]);
        }}
      />
      <Checkbox
        label="Enabled"
        hint="Disabled channels keep their mappings but send nothing."
        checked={values.enabled}
        onChange={(e) => {
          set("enabled", e.target.checked);
        }}
      />
      <div className="form-actions">
        <Button type="submit" variant="primary" loading={save.isPending}>
          {channel ? "Save channel" : "Add channel"}
        </Button>
        <Button onClick={onCancel} disabled={save.isPending}>
          Cancel
        </Button>
      </div>
    </form>
  );
}
