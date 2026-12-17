import { useId, useState } from "react";
import { isApiError } from "../../api/client";
import { SEVERITIES, type Channel } from "../../api/types";
import { Button } from "../../components/Button";
import { Checkbox } from "../../components/Checkbox";
import { ErrorSummary, type ErrorSummaryItem } from "../../components/ErrorSummary";
import { Input } from "../../components/Input";
import { Select } from "../../components/Select";
import { t } from "../../i18n";
import { useSaveChannel } from "./hooks";
import {
  channelValues,
  generateSecret,
  toChannelInput,
  validateChannel,
  type ChannelErrors,
  type ChannelField,
  type ChannelFormValues,
  type EditableChannelKind,
} from "./validation";

const KIND_OPTIONS: { value: EditableChannelKind; label: string }[] = [
  { value: "webhook", label: t("channelForm.kindWebhook") },
  { value: "email", label: t("channelForm.kindEmail") },
];

const SEVERITY_OPTIONS = SEVERITIES.map((s) => ({
  value: s,
  label:
    s === "none"
      ? t("severity.everyChange")
      : t("severity.andAbove", { label: `${s[0]?.toUpperCase() ?? ""}${s.slice(1)}` }),
}));

const ORDER: ChannelField[] = ["kind", "url", "to", "name", "secret", "min_severity"];

export interface ChannelFormProps {
  channel?: Channel;
  onDone: (saved: Channel) => void;
  onCancel: () => void;
}

/**
 * Add or edit an alert channel (webhook or email). Webhook signing secrets are
 * write-only: the API only says whether one is set, so editing shows "set" with
 * a replace action and never a value.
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

  const primaryField: ChannelField = values.kind === "email" ? "to" : "url";
  const summary: ErrorSummaryItem[] = ORDER.flatMap((f) => {
    const m = errors[f];
    return m ? [{ fieldId: fieldId(f), message: m }] : [];
  });
  if (formError) summary.push({ fieldId: fieldId(primaryField), message: formError });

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
                  ? t("common.withRequestId", { message: err.message, requestId: err.requestId })
                  : err.message,
              );
            setSubmits((n) => n + 1);
          },
        });
      }}
    >
      <ErrorSummary errors={summary} focusKey={submits} />
      {!channel ? (
        <Select
          id={fieldId("kind")}
          label={t("channelForm.kindLabel")}
          value={values.kind}
          options={KIND_OPTIONS}
          error={errors.kind}
          onChange={(e) => {
            set("kind", e.target.value as EditableChannelKind);
            setErrors({});
            setFormError(null);
          }}
        />
      ) : null}
      {values.kind === "email" ? (
        <Input
          id={fieldId("to")}
          label={t("channelForm.recipientsLabel")}
          required
          type="text"
          spellCheck={false}
          autoComplete="off"
          hint={t("channelForm.recipientsHint")}
          error={errors.to}
          value={values.to}
          onChange={(e) => {
            set("to", e.target.value);
          }}
        />
      ) : (
        <Input
          id={fieldId("url")}
          label={t("channelForm.webhookUrlLabel")}
          required
          type="url"
          inputMode="url"
          spellCheck={false}
          autoComplete="off"
          hint={t("channelForm.webhookUrlHint")}
          error={errors.url}
          value={values.url}
          onChange={(e) => {
            set("url", e.target.value);
          }}
        />
      )}
      <Input
        id={fieldId("name")}
        label={t("account.nameLabel")}
        hint={
          values.kind === "email"
            ? t("channelForm.nameHintEmail")
            : t("channelForm.nameHintWebhook")
        }
        autoComplete="off"
        error={errors.name}
        value={values.name}
        onChange={(e) => {
          set("name", e.target.value);
        }}
      />
      {values.kind === "webhook" ? (
        replacing ? (
          <div className="stack-sm">
            <Input
              id={fieldId("secret")}
              label={channel ? t("channelForm.newSecretLabel") : t("channelForm.secretLabel")}
              required
              type="password"
              autoComplete="new-password"
              spellCheck={false}
              hint={t("channelForm.secretHint")}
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
                {t("channelForm.generateSecret")}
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
                  {t("channelForm.keepSecret")}
                </Button>
              ) : null}
            </div>
            {values.secret ? <p className="muted">{t("channelForm.copySecretNotice")}</p> : null}
          </div>
        ) : (
          <div className="field">
            <span className="field-label" id={fieldId("secret")}>
              {t("channelForm.secretLabel")}
            </span>
            <div className="row">
              <span className={`badge ${channel?.secret_set ? "badge-success" : "badge-warning"}`}>
                {channel?.secret_set ? t("common.set") : t("common.notSetLower")}
              </span>
              <Button
                size="sm"
                onClick={() => {
                  setReplacing(true);
                }}
              >
                {t("channelForm.replaceSecret")}
              </Button>
            </div>
          </div>
        )
      ) : null}
      <Select
        id={fieldId("min_severity")}
        label={t("channelForm.minSeverityLabel")}
        hint={t("channelForm.minSeverityHint")}
        error={errors.min_severity}
        value={values.min_severity}
        options={SEVERITY_OPTIONS}
        onChange={(e) => {
          set("min_severity", e.target.value as ChannelFormValues["min_severity"]);
        }}
      />
      <Checkbox
        label={t("common.enabled")}
        hint={t("channelForm.enabledHint")}
        checked={values.enabled}
        onChange={(e) => {
          set("enabled", e.target.checked);
        }}
      />
      <div className="form-actions">
        <Button type="submit" variant="primary" loading={save.isPending}>
          {channel ? t("channelForm.saveButton") : t("channels.addChannel")}
        </Button>
        <Button onClick={onCancel} disabled={save.isPending}>
          {t("common.cancel")}
        </Button>
      </div>
    </form>
  );
}
