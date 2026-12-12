import { QueryClient, QueryObserver } from "@tanstack/react-query";
import { http, HttpResponse, delay } from "msw";
import { server } from "../test/server";
import { ApiError, createApiClient, isAbortError, REQUEST_ID_HEADER } from "./client";
import { shouldRetry } from "./queryClient";

const client = createApiClient("/api/v1/");

describe("createApiClient", () => {
  it("joins the base URL, encodes the query and sends a request id", async () => {
    let seen: Request | undefined;
    server.use(
      http.get("*/api/v1/things", ({ request }) => {
        seen = request;
        return HttpResponse.json({ ok: true });
      }),
    );
    const out = await client.request<{ ok: boolean }>("GET", "/things", {
      query: { limit: 5, cursor: null, reviewed: false, q: "" },
    });
    expect(out).toEqual({ ok: true });
    const url = new URL(seen!.url);
    expect(url.pathname).toBe("/api/v1/things");
    expect(url.search).toBe("?limit=5&reviewed=false");
    expect(seen!.headers.get(REQUEST_ID_HEADER)).toMatch(/^[0-9a-f-]{36}$/);
  });

  it("sends JSON bodies", async () => {
    let body: unknown;
    server.use(
      http.post("*/api/v1/things", async ({ request }) => {
        body = await request.json();
        expect(request.headers.get("content-type")).toBe("application/json");
        return HttpResponse.json({ id: "1" }, { status: 201 });
      }),
    );
    await client.request("POST", "/things", { body: { a: 1 } });
    expect(body).toEqual({ a: 1 });
  });

  it("maps RFC 9457 application/problem+json responses", async () => {
    const onUnauthenticated = vi.fn();
    server.use(
      http.post("*/api/v1/things", () =>
        HttpResponse.json(
          {
            type: "https://lookout.dev/problems/validation_failed",
            title: "Validation failed",
            status: 400,
            detail: "2 fields are invalid",
            request_id: "prob-req-1",
            code: "validation_failed",
            details: { fields: { url: "must be https", tags: ["too many"] } },
          },
          {
            status: 400,
            headers: {
              "Content-Type": "application/problem+json",
              [REQUEST_ID_HEADER]: "prob-req-1",
            },
          },
        ),
      ),
      http.get("*/api/v1/protected", () =>
        HttpResponse.json(
          {
            type: "https://lookout.dev/problems/unauthenticated",
            title: "Authentication required",
            status: 401,
            detail: "sign in or send a valid API token",
            request_id: "prob-req-2",
            code: "unauthenticated",
          },
          { status: 401, headers: { "Content-Type": "application/problem+json" } },
        ),
      ),
    );
    const c = createApiClient("/api/v1/", undefined, { onUnauthenticated });
    const err = await c.request("POST", "/things", { body: {} }).catch((e: unknown) => e);
    expect(err).toBeInstanceOf(ApiError);
    const e = err as ApiError;
    expect(e.status).toBe(400);
    expect(e.code).toBe("validation_failed");
    expect(e.type).toBe("https://lookout.dev/problems/validation_failed");
    expect(e.title).toBe("Validation failed");
    expect(e.message).toBe("2 fields are invalid");
    expect(e.requestId).toBe("prob-req-1");
    expect(e.fieldErrors()).toEqual({ url: "must be https", tags: "too many" });

    await expect(c.request("GET", "/protected")).rejects.toMatchObject({
      status: 401,
      code: "unauthenticated",
      requestId: "prob-req-2",
    });
    expect(onUnauthenticated).toHaveBeenCalledOnce();
  });

  it("maps the contract error body and the server request id", async () => {
    server.use(
      http.post("*/api/v1/things", () =>
        HttpResponse.json(
          {
            error: {
              code: "validation_failed",
              message: "Bad input",
              details: { fields: { url: "must be https", tags: ["too many"] } },
            },
          },
          { status: 400, headers: { [REQUEST_ID_HEADER]: "srv-123" } },
        ),
      ),
    );
    const err = await client.request("POST", "/things", { body: {} }).catch((e: unknown) => e);
    expect(err).toBeInstanceOf(ApiError);
    const e = err as ApiError;
    expect(e.status).toBe(400);
    expect(e.code).toBe("validation_failed");
    expect(e.message).toBe("Bad input");
    expect(e.requestId).toBe("srv-123");
    expect(e.fieldErrors()).toEqual({ url: "must be https", tags: "too many" });
  });

  it("maps non-JSON error responses and keeps the client request id", async () => {
    server.use(
      http.get("*/api/v1/x", () => new HttpResponse("<html>bad gateway</html>", { status: 502 })),
    );
    const e = (await client.request("GET", "/x").catch((x: unknown) => x)) as ApiError;
    expect(e.status).toBe(502);
    expect(e.code).toBe("http_502");
    expect(e.requestId).toMatch(/^[0-9a-f-]{36}$/);
  });

  it("maps network failures to status 0", async () => {
    server.use(http.get("*/api/v1/x", () => HttpResponse.error()));
    const e = (await client.request("GET", "/x").catch((x: unknown) => x)) as ApiError;
    expect(e.isNetworkError).toBe(true);
    expect(e.code).toBe("network_error");
  });

  it("rejects invalid JSON on success", async () => {
    server.use(http.get("*/api/v1/x", () => new HttpResponse("not json", { status: 200 })));
    const e = (await client.request("GET", "/x").catch((x: unknown) => x)) as ApiError;
    expect(e.code).toBe("invalid_response");
  });

  it("returns undefined for 204", async () => {
    server.use(http.delete("*/api/v1/x", () => new HttpResponse(null, { status: 204 })));
    await expect(client.request("DELETE", "/x")).resolves.toBeUndefined();
  });

  it("propagates aborts as AbortError, not ApiError", async () => {
    server.use(
      http.get("*/api/v1/slow", async () => {
        await delay("infinite");
        return HttpResponse.json({});
      }),
    );
    const ctrl = new AbortController();
    const p = client.request("GET", "/slow", { signal: ctrl.signal });
    ctrl.abort();
    const e = await p.catch((x: unknown) => x);
    expect(isAbortError(e)).toBe(true);
    expect(e).not.toBeInstanceOf(ApiError);
  });
});

describe("shouldRetry", () => {
  const err = (status: number) =>
    new ApiError({ status, code: "x", message: "x", requestId: null });
  it("retries transient failures at most twice", () => {
    expect(shouldRetry(0, err(0))).toBe(true);
    expect(shouldRetry(0, err(503))).toBe(true);
    expect(shouldRetry(1, err(429))).toBe(true);
    expect(shouldRetry(0, err(408))).toBe(true);
    expect(shouldRetry(2, err(503))).toBe(false);
  });
  it("never retries client errors or unknown errors", () => {
    expect(shouldRetry(0, err(400))).toBe(false);
    expect(shouldRetry(0, err(404))).toBe(false);
    expect(shouldRetry(0, new Error("x"))).toBe(false);
  });
});

describe("query integration", () => {
  it("retries a 503 then succeeds", async () => {
    let calls = 0;
    server.use(
      http.get("*/api/v1/flaky", () => {
        calls++;
        return calls < 2
          ? HttpResponse.json({ error: { code: "unavailable", message: "x" } }, { status: 503 })
          : HttpResponse.json({ ok: true });
      }),
    );
    const qc = new QueryClient({
      defaultOptions: { queries: { retry: shouldRetry, retryDelay: 1 } },
    });
    const data = await qc.query({
      queryKey: ["flaky"],
      queryFn: ({ signal }) => client.request("GET", "/flaky", { signal }),
    });
    expect(data).toEqual({ ok: true });
    expect(calls).toBe(2);
  });

  it("does not retry a 404", async () => {
    let calls = 0;
    server.use(
      http.get("*/api/v1/missing", () => {
        calls++;
        return HttpResponse.json({ error: { code: "not_found", message: "x" } }, { status: 404 });
      }),
    );
    const qc = new QueryClient({
      defaultOptions: { queries: { retry: shouldRetry, retryDelay: 1 } },
    });
    await expect(
      qc.query({ queryKey: ["m"], queryFn: () => client.request("GET", "/missing") }),
    ).rejects.toBeInstanceOf(ApiError);
    expect(calls).toBe(1);
  });

  it("aborts the request when the last observer unsubscribes", async () => {
    let aborted = false;
    server.use(
      http.get("*/api/v1/slow", async ({ request }) => {
        request.signal.addEventListener("abort", () => {
          aborted = true;
        });
        await delay("infinite");
        return HttpResponse.json({});
      }),
    );
    const qc = new QueryClient();
    const observer = new QueryObserver(qc, {
      queryKey: ["slow"],
      queryFn: ({ signal }) => client.request("GET", "/slow", { signal }),
    });
    const unsubscribe = observer.subscribe(() => undefined);
    await vi.waitFor(() => {
      expect(qc.getQueryState(["slow"])?.fetchStatus).toBe("fetching");
    });
    await new Promise((r) => setTimeout(r, 20));
    unsubscribe();
    await vi.waitFor(() => {
      expect(aborted).toBe(true);
    });
  });
});

describe("auth plumbing", () => {
  it("echoes the CSRF token from /auth/session on unsafe methods only", async () => {
    const seen: Record<string, string | null> = {};
    server.use(
      http.get("*/api/v1/auth/session", () =>
        HttpResponse.json({ authenticated: true, csrf_token: "tok-1" }),
      ),
      http.all("*/api/v1/things", ({ request }) => {
        seen[request.method] = request.headers.get("X-CSRF-Token");
        return HttpResponse.json({});
      }),
    );
    const c = createApiClient("/api/v1");
    await c.request("GET", "/things");
    await c.request("POST", "/things", { body: {} });
    await c.request("DELETE", "/things");
    expect(seen).toEqual({ GET: null, POST: "tok-1", DELETE: "tok-1" });
  });

  it("refreshes the token once when the API rejects it", async () => {
    let n = 0;
    server.use(
      http.get("*/api/v1/auth/session", () =>
        HttpResponse.json({ authenticated: true, csrf_token: `tok-${++n}` }),
      ),
      http.post("*/api/v1/things", ({ request }) =>
        request.headers.get("X-CSRF-Token") === "tok-2"
          ? HttpResponse.json({ ok: true })
          : HttpResponse.json(
              { error: { code: "csrf_failed", message: "bad token" } },
              { status: 403 },
            ),
      ),
    );
    const c = createApiClient("/api/v1");
    await expect(c.request("POST", "/things", { body: {} })).resolves.toEqual({ ok: true });
    expect(n).toBe(2);
  });

  it("takes the token from login and calls onUnauthenticated on 401", async () => {
    const onUnauthenticated = vi.fn();
    let csrf: string | null = null;
    server.use(
      http.post("*/api/v1/auth/login", () =>
        HttpResponse.json({ authenticated: true, csrf_token: "from-login" }),
      ),
      http.post("*/api/v1/things", ({ request }) => {
        csrf = request.headers.get("X-CSRF-Token");
        return HttpResponse.json(
          { error: { code: "unauthenticated", message: "sign in" } },
          { status: 401 },
        );
      }),
    );
    const c = createApiClient("/api/v1", undefined, { onUnauthenticated });
    await c.request("POST", "/auth/login", { body: {} });
    await expect(c.request("POST", "/things", { body: {} })).rejects.toMatchObject({
      status: 401,
      code: "unauthenticated",
    });
    expect(csrf).toBe("from-login");
    expect(onUnauthenticated).toHaveBeenCalledOnce();
  });

  it("sends cookies same-origin", async () => {
    const fetchImpl = vi.fn<typeof fetch>(() =>
      Promise.resolve(new Response("{}", { status: 200 })),
    );
    await createApiClient("/api/v1", fetchImpl).request("GET", "/x");
    expect(fetchImpl.mock.calls[0]?.[1]?.credentials).toBe("same-origin");
  });
});
