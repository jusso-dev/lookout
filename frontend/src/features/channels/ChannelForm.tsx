import { useId, useState } from "react";
import { isApiError } from "../../api/client";
import { channelConfig, SEVERITIES, type Channel } from "../../api/types";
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
  isIncomingWebhookKind,
  toChannelInput,
  validateChannel,
  type ChannelErrors,
  type ChannelField,
  type ChannelFormValues,
  type EditableChannelKind,
} from "./validation";

const KIND_OPTIONS: { value: EditableChannelKind; label: string }[] = [
  { value: "webhook", label: t("channelForm.kindWebhook") },
  { value: "slack", label: t("channelForm.kindSlack") },
  { value: "teams", label: t("channelForm.kindTeams") },
  { value: "discord", label: t("channelForm.kindDiscord") },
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

function urlHintFor(kind: EditableChannelKind): string {
  switch (kind) {
    case "slack":
      return t("channelForm.slackUrlHint");
    case "teams":
      return t("channelForm.teamsUrlHint");
    case "discord":
      return t("channelForm.discordUrlHint");
    default:
      return t("channelForm.webhookUrlHint");
  }
}

function nameHintFor(kind: EditableChannelKind): string {
  switch (kind) {
    case "email":
      return t("channelForm.nameHintEmail");
    case "slack":
      return t("channelForm.nameHintSlack");
    case "teams":
      return t("channelForm.nameHintTeams");
    case "discord":
      return t("channelForm.nameHintDiscord");
    default:
      return t("channelForm.nameHintWebhook");
  }
}

export interface ChannelFormProps {
  channel?: Channel;
  onDone: (saved: Channel) => void;
  onCancel: () => void;
}

/**
 * Add or edit an alert channel (webhook, Slack, Microsoft Teams, Discord or
 * email). Webhook signing secrets and incoming webhook URLs are write-only:
 * the API only says whether one is set, so editing shows "set" with a replace
 * action and never a secret value.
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

  const incomingWebhook = isIncomingWebhookKind(values.kind);
  const existingHost = channel ? channelConfig(channel).host : undefined;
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
            // Drop any write-only credential from memory as soon as the server has it.
            setValues((v) => ({ ...v, secret: "", url: incomingWebhook ? "" : v.url }));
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
      ) : incomingWebhook ? (
        replacing ? (
          <div className="stack-sm">
            <Input
              id={fieldId("url")}
              label={
                channel ? t("channelForm.newWebhookUrlLabel") : t("channelForm.webhookUrlLabel")
              }
              required
              type="url"
              inputMode="url"
              spellCheck={false}
              autoComplete="off"
              hint={urlHintFor(values.kind)}
              error={errors.url}
              value={values.url}
              onChange={(e) => {
                set("url", e.target.value);
              }}
            />
            {channel ? (
              <div className="row">
                <Button
                  size="sm"
                  variant="ghost"
                  onClick={() => {
                    setReplacing(false);
                    set("url", "");
                    setErrors((e) => ({ ...e, url: undefined }));
                  }}
                >
                  {t("channelForm.keepWebhookUrl")}
                </Button>
              </div>
            ) : null}
          </div>
        ) : (
          <div className="field">
            <span className="field-label" id={fieldId("url")}>
              {t("channelForm.webhookUrlLabel")}
            </span>
            <div className="row">
              <span className={`badge ${channel?.secret_set ? "badge-success" : "badge-warning"}`}>
                {channel?.secret_set ? t("common.set") : t("common.notSetLower")}
              </span>
              {existingHost ? <span className="muted mono">{existingHost}</span> : null}
              <Button
                size="sm"
                onClick={() => {
                  setReplacing(true);
                }}
              >
                {t("channelForm.replaceWebhookUrl")}
              </Button>
            </div>
          </div>
        )
      ) : (
        <Input
          id={fieldId("url")}
          label={t("channelForm.webhookUrlLabel")}
          required
          type="url"
          inputMode="url"
          spellCheck={false}
          autoComplete="off"
          hint={urlHintFor(values.kind)}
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
        hint={nameHintFor(values.kind)}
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
