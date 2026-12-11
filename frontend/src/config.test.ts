import { DEFAULT_CONFIG, loadConfig, parseConfig } from "./config";

describe("parseConfig", () => {
  it("accepts a valid document", () => {
    expect(
      parseConfig({
        apiBaseUrl: "/api/v1/",
        aiEnabled: true,
        authMode: "password",
        version: "1.2.3",
      }),
    ).toEqual({ apiBaseUrl: "/api/v1", aiEnabled: true, authMode: "password", version: "1.2.3" });
  });

  it("accepts the epic's apiBase alias", () => {
    expect(parseConfig({ apiBase: "https://api.example.com/v1" }).apiBaseUrl).toBe(
      "https://api.example.com/v1",
    );
  });

  it("falls back per field on bad values", () => {
    expect(
      parseConfig({ apiBaseUrl: "javascript:alert(1)", aiEnabled: "yes", authMode: "root" }),
    ).toEqual(DEFAULT_CONFIG);
    expect(parseConfig({ apiBaseUrl: "//evil.example" }).apiBaseUrl).toBe("/api/v1");
  });

  it("falls back entirely on non-objects", () => {
    expect(parseConfig(null)).toEqual(DEFAULT_CONFIG);
    expect(parseConfig("x")).toEqual(DEFAULT_CONFIG);
  });
});

describe("loadConfig", () => {
  it("reads /config.json", async () => {
    const fetchImpl = vi.fn(() =>
      Promise.resolve(new Response(JSON.stringify({ apiBaseUrl: "/x", aiEnabled: true }))),
    );
    const cfg = await loadConfig(fetchImpl);
    expect(cfg.apiBaseUrl).toBe("/x");
    expect(cfg.aiEnabled).toBe(true);
    const [url] = fetchImpl.mock.calls[0] as unknown as [URL];
    expect(String(url)).toMatch(/\/config\.json$/);
  });

  it("falls back to defaults on 404, bad JSON or network failure", async () => {
    expect(await loadConfig(() => Promise.resolve(new Response("", { status: 404 })))).toEqual(
      DEFAULT_CONFIG,
    );
    expect(await loadConfig(() => Promise.resolve(new Response("{not json")))).toEqual(
      DEFAULT_CONFIG,
    );
    expect(await loadConfig(() => Promise.reject(new TypeError("offline")))).toEqual(
      DEFAULT_CONFIG,
    );
  });

  it("falls back when the request times out", async () => {
    const hang: typeof fetch = (_input, init) =>
      new Promise((_resolve, reject) => {
        init?.signal?.addEventListener("abort", () => {
          reject(new DOMException("aborted", "AbortError"));
        });
      });
    expect(await loadConfig(hang, 10)).toEqual(DEFAULT_CONFIG);
  });
});
