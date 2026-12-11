import type { ApiErrorBody } from "./types";

export const REQUEST_ID_HEADER = "X-Request-Id";

/** Every non-2xx response and every network failure becomes an ApiError. */
export class ApiError extends Error {
  readonly status: number;
  readonly code: string;
  readonly details: Record<string, unknown> | undefined;
  readonly requestId: string | null;

  constructor(opts: {
    status: number;
    code: string;
    message: string;
    details?: Record<string, unknown> | undefined;
    requestId: string | null;
  }) {
    super(opts.message);
    this.name = "ApiError";
    this.status = opts.status;
    this.code = opts.code;
    this.details = opts.details;
    this.requestId = opts.requestId;
  }

  /** Status 0 means the request never got an HTTP response. */
  get isNetworkError(): boolean {
    return this.status === 0;
  }

  /**
   * Field-level validation messages. Accepts `details.fields.{name}` or
   * `details.{name}` with a string or string[] value.
   */
  fieldErrors(): Record<string, string> {
    const out: Record<string, string> = {};
    if (!this.details) return out;
    const source =
      typeof this.details.fields === "object" && this.details.fields !== null
        ? (this.details.fields as Record<string, unknown>)
        : this.details;
    for (const [key, value] of Object.entries(source)) {
      if (typeof value === "string") out[key] = value;
      else if (Array.isArray(value) && typeof value[0] === "string") out[key] = value[0];
    }
    return out;
  }
}

export function isApiError(e: unknown): e is ApiError {
  return e instanceof ApiError;
}

export function isAbortError(e: unknown): boolean {
  return typeof e === "object" && e !== null && "name" in e && e.name === "AbortError";
}

function newRequestId(): string {
  return globalThis.crypto.randomUUID();
}

function isErrorBody(v: unknown): v is ApiErrorBody {
  if (typeof v !== "object" || v === null || !("error" in v)) return false;
  const err = v.error;
  return (
    typeof err === "object" &&
    err !== null &&
    typeof (err as { code?: unknown }).code === "string" &&
    typeof (err as { message?: unknown }).message === "string"
  );
}

export type Query = Record<string, string | number | boolean | null | undefined>;

export interface RequestOptions {
  query?: Query;
  body?: unknown;
  signal?: AbortSignal | undefined;
  /** "text" returns the raw body (for text/plain endpoints). Default "json". */
  responseType?: "json" | "text";
}

export interface ApiClient {
  request<T>(method: string, path: string, opts?: RequestOptions): Promise<T>;
  readonly baseUrl: string;
}

/**
 * The single place that knows the API base URL, sends request ids, encodes
 * JSON and maps error responses. Cookies ride along same-origin; no tokens
 * are ever stored in the browser.
 */
export function createApiClient(baseUrl: string, fetchImpl?: typeof fetch): ApiClient {
  const doFetch = (input: URL, init: RequestInit) => (fetchImpl ?? globalThis.fetch)(input, init);

  function buildUrl(path: string, query?: Query): URL {
    const url = new URL(baseUrl.replace(/\/+$/, "") + path, window.location.origin);
    if (query) {
      for (const [k, v] of Object.entries(query)) {
        if (v !== undefined && v !== null && v !== "") url.searchParams.set(k, String(v));
      }
    }
    return url;
  }

  async function request<T>(method: string, path: string, opts: RequestOptions = {}): Promise<T> {
    const requestId = newRequestId();
    const headers: Record<string, string> = {
      Accept: opts.responseType === "text" ? "text/plain, application/json" : "application/json",
      [REQUEST_ID_HEADER]: requestId,
    };
    let body: string | undefined;
    if (opts.body !== undefined) {
      headers["Content-Type"] = "application/json";
      body = JSON.stringify(opts.body);
    }

    let res: Response;
    try {
      res = await doFetch(buildUrl(path, opts.query), {
        method,
        headers,
        body,
        credentials: "same-origin",
        signal: opts.signal,
      });
    } catch (e) {
      if (isAbortError(e) || opts.signal?.aborted) throw e;
      throw new ApiError({
        status: 0,
        code: "network_error",
        message: "Could not reach the Lookout API. Check your connection and try again.",
        requestId,
      });
    }

    const serverRequestId = res.headers.get(REQUEST_ID_HEADER) ?? requestId;

    if (res.status === 204 || res.status === 205) return undefined as T;

    const text = await res.text();
    let data: unknown = undefined;
    if (text) {
      try {
        data = JSON.parse(text);
      } catch {
        data = undefined;
      }
    }

    if (!res.ok) {
      if (isErrorBody(data)) {
        throw new ApiError({
          status: res.status,
          code: data.error.code,
          message: data.error.message,
          details: data.error.details,
          requestId: serverRequestId,
        });
      }
      throw new ApiError({
        status: res.status,
        code: `http_${res.status}`,
        message: `The API returned an unexpected ${res.status} response.`,
        requestId: serverRequestId,
      });
    }

    if (opts.responseType === "text") return text as T;

    if (text && data === undefined) {
      throw new ApiError({
        status: res.status,
        code: "invalid_response",
        message: "The API returned a response that is not valid JSON.",
        requestId: serverRequestId,
      });
    }
    return data as T;
  }

  return { request, baseUrl };
}
