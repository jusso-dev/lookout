import {
  channelConfig,
  type Channel,
  type ChannelCreateInput,
  type ChannelKind,
  type ChannelUpdateInput,
  type Severity,
} from "../../api/types";
import { formatNumber, t } from "../../i18n";
import { validateUrl } from "../watches/validation";

export const MIN_SECRET = 16;
export const MAX_SECRET = 512;

export type EditableChannelKind = ChannelKind;

/** Channel kinds whose incoming webhook URL is itself the encrypted secret. */
export function isIncomingWebhookKind(kind: string): boolean {
  return kind === "slack" || kind === "teams" || kind === "discord";
}

export interface ChannelFormValues {
  kind: EditableChannelKind;
  name: string;
  url: string;
  /** Comma- or newline-separated recipient addresses for email channels. */
  to: string;
  /** Empty means "keep the stored secret" when editing. */
  secret: string;
  min_severity: Severity;
  enabled: boolean;
}

export type ChannelField = "kind" | "name" | "url" | "to" | "secret" | "min_severity";
export type ChannelErrors = Partial<Record<ChannelField, string>>;

export function parseRecipients(raw: string): string[] {
  return raw
    .split(/[\n,]+/)
    .map((s) => s.trim())
    .filter(Boolean);
}

function toEditableKind(kind?: string): EditableChannelKind {
  switch (kind) {
    case "slack":
    case "teams":
    case "discord":
    case "email":
      return kind;
    default:
      return "webhook";
  }
}

export function channelValues(c?: Channel): ChannelFormValues {
  const cfg = c ? channelConfig(c) : {};
  const kind = toEditableKind(c?.kind);
  const to = Array.isArray(cfg.to) ? cfg.to.filter((x): x is string => typeof x === "string") : [];
  return {
    kind,
    name: c?.name ?? "",
    url: typeof cfg.url === "string" ? cfg.url : "",
    to: to.join(", "),
    secret: "",
    min_severity: c?.min_severity ?? "none",
    enabled: c?.enabled ?? true,
  };
}

function isEmailAddress(value: string): boolean {
  const parts = value.split("@");
  if (parts.length !== 2) return false;
  const [local, domain] = parts;
  return Boolean(local && domain && !/\s/.test(value) && domain.includes("."));
}

/**
 * Mirrors the API:
 * - webhook: URL + write-only signing secret
 * - slack / teams / discord: write-only HTTPS incoming webhook URL
 * - email: recipient addresses
 */
export function validateChannel(v: ChannelFormValues, needSecret: boolean): ChannelErrors {
  const errors: ChannelErrors = {};
  if (v.name.trim().length > 200) {
    errors.name = t("validation.nameTooLong", { max: formatNumber(200) });
  }
  if (v.kind === "email") {
    const recipients = parseRecipients(v.to);
    if (recipients.length === 0) {
      errors.to = t("validation.recipientsRequired");
    } else if (recipients.some((addr) => !isEmailAddress(addr))) {
      errors.to = t("validation.recipientsInvalid");
    }
    return errors;
  }
  if (isIncomingWebhookKind(v.kind)) {
    if (v.url.trim() || needSecret) {
      const urlErr = validateUrl(v.url);
      if (urlErr) errors.url = urlErr;
      else if (!v.url.trim().startsWith("https://")) {
        errors.url = "Incoming webhook URL must use https://";
      }
    }
    return errors;
  }
  const url = validateUrl(v.url);
  if (url) errors.url = url;
  if (v.secret || needSecret) {
    if (!v.secret) errors.secret = t("validation.secretRequired");
    else if (v.secret.length < MIN_SECRET || v.secret.length > MAX_SECRET) {
      errors.secret = t("validation.secretLength", {
        min: formatNumber(MIN_SECRET),
        max: formatNumber(MAX_SECRET),
      });
    } else if (/\s/.test(v.secret)) errors.secret = t("validation.secretSpaces");
  }
  return errors;
}

/** Body for create (all fields) or update (only what changed, never an empty secret). */
export function toChannelInput(
  v: ChannelFormValues,
  existing?: Channel,
): ChannelCreateInput | ChannelUpdateInput {
  const name = v.name.trim();
  if (!existing) {
    if (v.kind === "email") {
      return {
        kind: "email",
        ...(name ? { name } : {}),
        to: parseRecipients(v.to),
        min_severity: v.min_severity,
        enabled: v.enabled,
      };
    }
    if (isIncomingWebhookKind(v.kind)) {
      return {
        kind: v.kind,
        ...(name ? { name } : {}),
        url: v.url.trim(),
        min_severity: v.min_severity,
        enabled: v.enabled,
      };
    }
    return {
      kind: "webhook",
      ...(name ? { name } : {}),
      url: v.url.trim(),
      secret: v.secret,
      min_severity: v.min_severity,
      enabled: v.enabled,
    };
  }
  const cfg = channelConfig(existing);
  const out: ChannelUpdateInput = {};
  if (name && name !== existing.name) out.name = name;
  if (v.kind === "email") {
    const nextTo = parseRecipients(v.to);
    const prevTo = Array.isArray(cfg.to) ? cfg.to : [];
    if (JSON.stringify(nextTo) !== JSON.stringify(prevTo)) out.to = nextTo;
  } else if (isIncomingWebhookKind(v.kind)) {
    const url = v.url.trim();
    if (url) out.url = url;
  } else {
    const url = v.url.trim();
    if (url !== cfg.url) out.url = url;
    if (v.secret) out.secret = v.secret;
  }
  if (v.min_severity !== existing.min_severity) out.min_severity = v.min_severity;
  if (v.enabled !== existing.enabled) out.enabled = v.enabled;
  return out;
}

/** 32 random bytes as hex, from the browser's CSPRNG. */
export function generateSecret(): string {
  const bytes = new Uint8Array(32);
  globalThis.crypto.getRandomValues(bytes);
  return Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
}
