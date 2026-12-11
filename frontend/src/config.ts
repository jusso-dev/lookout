import { createContext, useContext } from "react";

export type AuthMode = "none" | "password" | "oidc";

export interface RuntimeConfig {
  /** Base URL for the JSON API, relative ("/api/v1") or absolute (https://...). */
  apiBaseUrl: string;
  aiEnabled: boolean;
  authMode: AuthMode;
  /** Server-reported version, when the deployment provides it. */
  version: string | null;
}

export const DEFAULT_CONFIG: RuntimeConfig = {
  apiBaseUrl: "/api/v1",
  aiEnabled: false,
  authMode: "none",
  version: null,
};

const AUTH_MODES: readonly AuthMode[] = ["none", "password", "oidc"];

function isSafeBase(value: string): boolean {
  if (value.startsWith("/") && !value.startsWith("//")) return true;
  try {
    const url = new URL(value);
    return url.protocol === "https:" || url.protocol === "http:";
  } catch {
    return false;
  }
}

/**
 * Validate an untrusted config document. Unknown keys are ignored and bad
 * values fall back to defaults, so a broken /config.json never blanks the UI.
 */
export function parseConfig(raw: unknown, fallback: RuntimeConfig = DEFAULT_CONFIG): RuntimeConfig {
  if (typeof raw !== "object" || raw === null) return fallback;
  const r = raw as Record<string, unknown>;
  const base = typeof r.apiBaseUrl === "string" ? r.apiBaseUrl : r.apiBase;
  return {
    apiBaseUrl:
      typeof base === "string" && isSafeBase(base) ? base.replace(/\/+$/, "") : fallback.apiBaseUrl,
    aiEnabled: typeof r.aiEnabled === "boolean" ? r.aiEnabled : fallback.aiEnabled,
    authMode:
      typeof r.authMode === "string" && (AUTH_MODES as readonly string[]).includes(r.authMode)
        ? (r.authMode as AuthMode)
        : fallback.authMode,
    version: typeof r.version === "string" ? r.version : fallback.version,
  };
}

/**
 * Load /config.json before first render. Any failure (missing file, bad JSON,
 * timeout) falls back to defaults so one image runs everywhere.
 */
export async function loadConfig(
  fetchImpl: typeof fetch = fetch,
  timeoutMs = 3000,
): Promise<RuntimeConfig> {
  const devBase = import.meta.env.DEV ? import.meta.env.VITE_API_BASE : undefined;
  const fallback = devBase ? parseConfig({ apiBaseUrl: devBase }) : DEFAULT_CONFIG;
  const controller = new AbortController();
  const timer = setTimeout(() => {
    controller.abort();
  }, timeoutMs);
  try {
    const res = await fetchImpl(new URL("/config.json", window.location.origin), {
      cache: "no-store",
      headers: { Accept: "application/json" },
      signal: controller.signal,
    });
    if (!res.ok) return fallback;
    return parseConfig(await res.json(), fallback);
  } catch {
    return fallback;
  } finally {
    clearTimeout(timer);
  }
}

export const ConfigContext = createContext<RuntimeConfig>(DEFAULT_CONFIG);

export function useConfig(): RuntimeConfig {
  return useContext(ConfigContext);
}
