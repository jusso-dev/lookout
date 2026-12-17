import { ApiError, CSRF_HEADER, REQUEST_ID_HEADER, isAbortError } from "./client";
import type {
  ChangeHistoryExportOptions,
  ConflictPolicy,
  ExportSection,
  ImportReport,
} from "./types";

function buildUrl(
  baseUrl: string,
  path: string,
  query?: Record<string, string | boolean | undefined>,
): URL {
  const url = new URL(baseUrl.replace(/\/+$/, "") + path, window.location.origin);
  if (query) {
    for (const [k, v] of Object.entries(query)) {
      if (v !== undefined && v !== "") url.searchParams.set(k, String(v));
    }
  }
  return url;
}

function newRequestId(): string {
  return globalThis.crypto.randomUUID();
}

/**
 * Parse both the legacy `{ error: { code, message, details } }` contract shape
 * and RFC 9457 `application/problem+json` error bodies into an `ApiError`.
 */
export function parseTransferError(
  status: number,
  text: string,
  requestId: string | null,
): ApiError {
  let data: unknown;
  if (text) {
    try {
      data = JSON.parse(text);
    } catch {
      data = undefined;
    }
  }

  if (typeof data === "object" && data !== null) {
    if ("error" in data && typeof data.error === "object" && data.error !== null) {
      const err = data.error as {
        code?: unknown;
        message?: unknown;
        details?: Record<string, unknown>;
      };
      if (typeof err.code === "string" && typeof err.message === "string") {
        return new ApiError({
          status,
          code: err.code,
          message: err.message,
          details: err.details,
          requestId,
        });
      }
    }
    // RFC 9457 application/problem+json
    const problem = data as {
      type?: unknown;
      title?: unknown;
      detail?: unknown;
      code?: unknown;
      errors?: Record<string, unknown>;
      fields?: Record<string, unknown>;
      details?: Record<string, unknown>;
    };
    const message =
      typeof problem.detail === "string"
        ? problem.detail
        : typeof problem.title === "string"
          ? problem.title
          : null;
    if (message) {
      const code =
        typeof problem.code === "string"
          ? problem.code
          : typeof problem.type === "string" && problem.type.includes("/")
            ? (problem.type.split("/").pop() ?? `http_${status}`)
            : `http_${status}`;
      const details =
        problem.details ??
        (problem.fields ? { fields: problem.fields } : undefined) ??
        (problem.errors ? { fields: problem.errors } : undefined);
      return new ApiError({ status, code, message, details, requestId });
    }
  }

  return new ApiError({
    status,
    code: `http_${status}`,
    message: `The API returned an unexpected ${status} response.`,
    requestId,
  });
}

async function fetchCsrfToken(baseUrl: string, signal?: AbortSignal): Promise<string | null> {
  try {
    const res = await fetch(buildUrl(baseUrl, "/auth/session"), {
      method: "GET",
      headers: {
        Accept: "application/json",
        [REQUEST_ID_HEADER]: newRequestId(),
      },
      credentials: "same-origin",
      signal,
    });
    if (!res.ok) return null;
    const data = (await res.json()) as { csrf_token?: unknown };
    return typeof data.csrf_token === "string" ? data.csrf_token : null;
  } catch (e) {
    if (isAbortError(e)) throw e;
    return null;
  }
}

function filenameFromDisposition(header: string | null, fallback: string): string {
  if (!header) return fallback;
  const match = /filename="([^"]+)"/i.exec(header) ?? /filename=([^\s;]+)/i.exec(header);
  return match?.[1] ?? fallback;
}

/** Trigger a browser download for a Blob. Safe in jsdom tests when mocked or no-oped. */
export function triggerBrowserDownload(blob: Blob, filename: string): void {
  if (typeof URL.createObjectURL !== "function") return;
  const href = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = href;
  a.download = filename;
  a.style.display = "none";
  document.body.append(a);
  a.click();
  a.remove();
  URL.revokeObjectURL(href);
}

/**
 * Download a workspace export JSON document (`GET /api/v1/export?include=...`).
 */
export async function exportWorkspace(
  baseUrl: string,
  include: readonly ExportSection[],
  signal?: AbortSignal,
): Promise<{ blob: Blob; filename: string }> {
  const requestId = newRequestId();
  const url = buildUrl(baseUrl, "/export", {
    include: include.length > 0 ? include.join(",") : undefined,
  });
  let res: Response;
  try {
    res = await fetch(url, {
      method: "GET",
      headers: {
        Accept: "application/json",
        [REQUEST_ID_HEADER]: requestId,
      },
      credentials: "same-origin",
      signal,
    });
  } catch (e) {
    if (isAbortError(e) || signal?.aborted) throw e;
    throw new ApiError({
      status: 0,
      code: "network_error",
      message: "Could not reach the Lookout API. Check your connection and try again.",
      requestId,
    });
  }

  const serverRequestId = res.headers.get(REQUEST_ID_HEADER) ?? requestId;
  if (!res.ok) {
    const text = await res.text();
    throw parseTransferError(res.status, text, serverRequestId);
  }
  const blob = await res.blob();
  const filename = filenameFromDisposition(
    res.headers.get("Content-Disposition"),
    "lookout-export.json",
  );
  return { blob, filename };
}

/**
 * Download streamed change history (`GET /api/v1/changes/export?format=csv|json&...`).
 */
export async function exportChangeHistory(
  baseUrl: string,
  options: ChangeHistoryExportOptions,
  signal?: AbortSignal,
): Promise<{ blob: Blob; filename: string }> {
  const requestId = newRequestId();
  const url = buildUrl(baseUrl, "/changes/export", {
    format: options.format,
    watch_id: options.watchId || undefined,
    since: options.since || undefined,
    until: options.until || undefined,
    severity: options.severity || undefined,
    reviewed: options.reviewed === undefined ? undefined : String(options.reviewed),
    include_diff: options.includeDiff === undefined ? undefined : String(options.includeDiff),
  });
  let res: Response;
  try {
    res = await fetch(url, {
      method: "GET",
      headers: {
        Accept: options.format === "csv" ? "text/csv" : "application/json",
        [REQUEST_ID_HEADER]: requestId,
      },
      credentials: "same-origin",
      signal,
    });
  } catch (e) {
    if (isAbortError(e) || signal?.aborted) throw e;
    throw new ApiError({
      status: 0,
      code: "network_error",
      message: "Could not reach the Lookout API. Check your connection and try again.",
      requestId,
    });
  }

  const serverRequestId = res.headers.get(REQUEST_ID_HEADER) ?? requestId;
  if (!res.ok) {
    const text = await res.text();
    throw parseTransferError(res.status, text, serverRequestId);
  }
  const blob = await res.blob();
  const fallback = `lookout-changes.${options.format}`;
  const filename = filenameFromDisposition(res.headers.get("Content-Disposition"), fallback);
  return { blob, filename };
}

/**
 * Upload a raw file body to `/api/v1/import` or `/api/v1/import/changedetection`.
 * Fetches the CSRF token via `/api/v1/auth/session` and retries once on `403 csrf_failed`.
 */
export async function uploadImportFile(
  baseUrl: string,
  source: "lookout" | "changedetection",
  payload: Blob | string,
  options: { dryRun: boolean; conflictPolicy: ConflictPolicy },
  signal?: AbortSignal,
): Promise<ImportReport> {
  const path = source === "lookout" ? "/import" : "/import/changedetection";
  const url = buildUrl(baseUrl, path, {
    dry_run: options.dryRun ? "true" : "false",
    conflict_policy: options.conflictPolicy,
  });

  async function attempt(csrf: string | null): Promise<ImportReport> {
    const requestId = newRequestId();
    const headers: Record<string, string> = {
      Accept: "application/json",
      [REQUEST_ID_HEADER]: requestId,
    };
    if (csrf) headers[CSRF_HEADER] = csrf;
    if (typeof payload === "string") {
      headers["Content-Type"] = "application/json";
    } else if (payload.type) {
      headers["Content-Type"] = payload.type;
    } else {
      headers["Content-Type"] = "application/octet-stream";
    }

    let res: Response;
    try {
      res = await fetch(url, {
        method: "POST",
        headers,
        body: payload,
        credentials: "same-origin",
        signal,
      });
    } catch (e) {
      if (isAbortError(e) || signal?.aborted) throw e;
      throw new ApiError({
        status: 0,
        code: "network_error",
        message: "Could not reach the Lookout API. Check your connection and try again.",
        requestId,
      });
    }

    const serverRequestId = res.headers.get(REQUEST_ID_HEADER) ?? requestId;
    const text = await res.text();
    if (!res.ok) {
      throw parseTransferError(res.status, text, serverRequestId);
    }
    try {
      return JSON.parse(text) as ImportReport;
    } catch {
      throw new ApiError({
        status: res.status,
        code: "invalid_response",
        message: "The API returned a response that is not valid JSON.",
        requestId: serverRequestId,
      });
    }
  }

  const csrf = await fetchCsrfToken(baseUrl, signal);
  try {
    return await attempt(csrf);
  } catch (e) {
    if (e instanceof ApiError && e.code === "csrf_failed") {
      const refreshed = await fetchCsrfToken(baseUrl, signal);
      return attempt(refreshed);
    }
    throw e;
  }
}

/**
 * Download an import job report attachment (`GET /api/v1/import/jobs/{id}?download=true`).
 */
export async function downloadImportReport(
  baseUrl: string,
  jobId: string,
  signal?: AbortSignal,
): Promise<{ blob: Blob; filename: string }> {
  const requestId = newRequestId();
  const url = buildUrl(baseUrl, `/import/jobs/${encodeURIComponent(jobId)}`, {
    download: "true",
  });
  let res: Response;
  try {
    res = await fetch(url, {
      method: "GET",
      headers: {
        Accept: "application/json",
        [REQUEST_ID_HEADER]: requestId,
      },
      credentials: "same-origin",
      signal,
    });
  } catch (e) {
    if (isAbortError(e) || signal?.aborted) throw e;
    throw new ApiError({
      status: 0,
      code: "network_error",
      message: "Could not reach the Lookout API. Check your connection and try again.",
      requestId,
    });
  }

  const serverRequestId = res.headers.get(REQUEST_ID_HEADER) ?? requestId;
  if (!res.ok) {
    const text = await res.text();
    throw parseTransferError(res.status, text, serverRequestId);
  }
  const blob = await res.blob();
  const filename = filenameFromDisposition(
    res.headers.get("Content-Disposition"),
    `lookout-import-${jobId}.json`,
  );
  return { blob, filename };
}
