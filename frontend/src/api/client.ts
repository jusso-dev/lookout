import type { ApiErrorBody, ProblemDetails } from "./types";

export const REQUEST_ID_HEADER = "X-Request-Id";
export const CSRF_HEADER = "X-CSRF-Token";
const SAFE_METHODS = new Set(["GET", "HEAD", "OPTIONS"]);

/** Every non-2xx response and every network failure becomes an ApiError. */
export class ApiError extends Error {
  readonly status: number;
  readonly code: string;
  readonly type: string | undefined;
  readonly title: string | undefined;
  readonly details: Record<string, unknown> | undefined;
  readonly requestId: string | null;

  constructor(opts: {
    status: number;
    code: string;
    message: string;
    type?: string | undefined;
    title?: string | undefined;
    details?: Record<string, unknown> | undefined;
    requestId: string | null;
  }) {
    super(opts.message);
    this.name = "ApiError";
    this.status = opts.status;
    this.code = opts.code;
    this.type = opts.type;
    this.title = opts.title;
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

function isProblemDetails(v: unknown): v is ProblemDetails {
  if (typeof v !== "object" || v === null) return false;
  const p = v as Record<string, unknown>;
  return (
    typeof p.status === "number" &&
    (typeof p.title === "string" || typeof p.detail === "string" || typeof p.code === "string")
  );
}

function problemCode(p: ProblemDetails, fallbackStatus: number): string {
  if (typeof p.code === "string" && p.code.length > 0) return p.code;
  if (typeof p.type === "string" && p.type.length > 0 && p.type !== "about:blank") {
    const slug = p.type.split("/").pop();
    if (slug) return slug;
  }
  return `http_${fallbackStatus}`;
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

export interface ClientOptions {
  /** Called when the API says the session is missing or expired (401). */
  onUnauthenticated?: () => void;
}

function csrfFrom(data: unknown): string | null | undefined {
  if (typeof data !== "object" || data === null || !("csrf_token" in data)) return undefined;
  const token = data.csrf_token;
  return typeof token === "string" ? token : null;
}

/**
 * The single place that knows the API base URL, sends request ids, encodes
 * JSON and maps error responses. The session rides in an HttpOnly cookie
 * (same-origin); the CSRF token from `/auth/session`, setup and login is kept
 * in memory and echoed on unsafe methods. No credentials are stored in the
 * browser.
 */
export function createApiClient(
  baseUrl: string,
  fetchImpl?: typeof fetch,
  options: ClientOptions = {},
): ApiClient {
  const doFetch = (input: URL, init: RequestInit) => (fetchImpl ?? globalThis.fetch)(input, init);
  /** `undefined` until the session has been read; `null` when there is none. */
  let csrfToken: string | null | undefined;

  async function csrf(signal?: AbortSignal): Promise<string | null> {
    if (csrfToken === undefined) {
      try {
        await send("GET", "/auth/session", { signal });
      } catch {
        csrfToken = null;
      }
    }
    return csrfToken ?? null;
  }

  async function request<T>(method: string, path: string, opts: RequestOptions = {}): Promise<T> {
    if (SAFE_METHODS.has(method)) return send<T>(method, path, opts);
    await csrf(opts.signal);
    try {
      return await send<T>(method, path, opts);
    } catch (e) {
      // The token rotates on sign-in; refresh it once and retry.
      if (!isApiError(e) || e.code !== "csrf_failed") throw e;
      csrfToken = undefined;
      await csrf(opts.signal);
      return send<T>(method, path, opts);
    }
  }

  function buildUrl(path: string, query?: Query): URL {
    const url = new URL(baseUrl.replace(/\/+$/, "") + path, window.location.origin);
    if (query) {
      for (const [k, v] of Object.entries(query)) {
        if (v !== undefined && v !== null && v !== "") url.searchParams.set(k, String(v));
      }
    }
    return url;
  }

  async function send<T>(method: string, path: string, opts: RequestOptions = {}): Promise<T> {
    const requestId = newRequestId();
    const headers: Record<string, string> = {
      Accept: opts.responseType === "text" ? "text/plain, application/json" : "application/json",
      [REQUEST_ID_HEADER]: requestId,
    };
    if (!SAFE_METHODS.has(method) && csrfToken) headers[CSRF_HEADER] = csrfToken;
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

    if (res.status === 401) csrfToken = undefined;
    if (res.status === 204 || res.status === 205) {
      if (path === "/auth/logout") csrfToken = null;
      return undefined as T;
    }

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
      if (isProblemDetails(data)) {
        const code = problemCode(data, res.status);
        const message =
          typeof data.detail === "string" && data.detail.length > 0
            ? data.detail
            : typeof data.title === "string" && data.title.length > 0
              ? data.title
              : `The API returned an unexpected ${res.status} response.`;
        const rawDetails: unknown = data.details;
        const details =
          typeof rawDetails === "object" && rawDetails !== null && !Array.isArray(rawDetails)
            ? (rawDetails as Record<string, unknown>)
            : undefined;
        const problemRequestId =
          typeof data.request_id === "string" && data.request_id.length > 0
            ? data.request_id
            : serverRequestId;
        if (res.status === 401 && code === "unauthenticated") {
          options.onUnauthenticated?.();
        }
        throw new ApiError({
          status: res.status,
          code,
          message,
          type: typeof data.type === "string" ? data.type : undefined,
          title: typeof data.title === "string" ? data.title : undefined,
          details,
          requestId: problemRequestId,
        });
      }
      if (isErrorBody(data)) {
        if (res.status === 401 && data.error.code === "unauthenticated") {
          options.onUnauthenticated?.();
        }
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
    const token = csrfFrom(data);
    if (token !== undefined) csrfToken = token;
    return data as T;
  }

  return { request, baseUrl };
}
