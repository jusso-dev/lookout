import type { Channel, ChannelInput, Severity } from "../../api/types";
import { validateUrl } from "../watches/validation";

export const MIN_SECRET = 16;
export const MAX_SECRET = 512;

export interface ChannelFormValues {
  name: string;
  url: string;
  /** Empty means "keep the stored secret" when editing. */
  secret: string;
  min_severity: Severity;
  enabled: boolean;
}

export type ChannelField = "name" | "url" | "secret" | "min_severity";
export type ChannelErrors = Partial<Record<ChannelField, string>>;

export function channelValues(c?: Channel): ChannelFormValues {
  return {
    name: c?.name ?? "",
    url: typeof c?.config.url === "string" ? c.config.url : "",
    secret: "",
    min_severity: c?.min_severity ?? "none",
    enabled: c?.enabled ?? true,
  };
}

/** Mirrors the API: URL rules as watches, secret 16-512 chars with no whitespace. */
export function validateChannel(v: ChannelFormValues, needSecret: boolean): ChannelErrors {
  const errors: ChannelErrors = {};
  const url = validateUrl(v.url);
  if (url) errors.url = url;
  if (v.name.trim().length > 200) errors.name = "Name must be 200 characters or fewer";
  if (v.secret || needSecret) {
    if (!v.secret) errors.secret = "Enter a signing secret";
    else if (v.secret.length < MIN_SECRET || v.secret.length > MAX_SECRET) {
      errors.secret = `Secret must be ${MIN_SECRET} to ${MAX_SECRET} characters`;
    } else if (/\s/.test(v.secret)) errors.secret = "Secret must not contain spaces";
  }
  return errors;
}

/** Body for create (all fields) or update (only what changed, never an empty secret). */
export function toChannelInput(v: ChannelFormValues, existing?: Channel): ChannelInput {
  const name = v.name.trim();
  const url = v.url.trim();
  if (!existing) {
    return {
      kind: "webhook",
      ...(name ? { name } : {}),
      url,
      secret: v.secret,
      min_severity: v.min_severity,
      enabled: v.enabled,
    };
  }
  const out: ChannelInput = {};
  if (name && name !== existing.name) out.name = name;
  if (url !== existing.config.url) out.url = url;
  if (v.secret) out.secret = v.secret;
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
