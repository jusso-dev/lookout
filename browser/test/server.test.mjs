import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { normaliseMaskSelectors } from "../src/mask.mjs";
import { RenderError, validateRenderRequest } from "../src/renderer.mjs";
import { createServer } from "../src/server.mjs";

async function startTestServer(renderer) {
  const server = createServer({ renderer, logger: () => {} });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const addr = server.address();
  const baseUrl = `http://127.0.0.1:${addr.port}`;
  return {
    baseUrl,
    close: () => new Promise((resolve) => server.close(resolve)),
  };
}

describe("browser sidecar HTTP server & validation (#97, #100)", () => {
  it("serves /healthz with concurrency info", async () => {
    const srv = await startTestServer({
      inUse: 1,
      maxConcurrency: 2,
      render: async () => ({}),
    });
    try {
      const res = await fetch(`${srv.baseUrl}/healthz`);
      assert.equal(res.status, 200);
      const body = await res.json();
      assert.deepEqual(body, {
        status: "ok",
        browser: "chromium",
        in_use: 1,
        max_concurrency: 2,
      });
    } finally {
      await srv.close();
    }
  });

  it("validates render request options and rejects invalid selectors or viewports", () => {
    const req = validateRenderRequest({
      url: "https://example.com/",
      viewport: { width: 1440, height: 900 },
      wait_until: "load",
      mask_selectors: [".ad", "#cookie-banner"],
      timeout_ms: 15_000,
    });
    assert.equal(req.viewport.width, 1440);
    assert.equal(req.waitUntil, "load");
    assert.deepEqual(req.maskSelectors, [".ad", "#cookie-banner"]);

    assert.throws(
      () => validateRenderRequest({ url: "file:///etc/passwd" }),
      (err) => err instanceof RenderError && err.code === "ssrf_blocked" && err.status === 403,
    );
    assert.throws(
      () => validateRenderRequest({ url: "https://example.com", viewport: { width: 100 } }),
      (err) => err instanceof RenderError && err.status === 400,
    );
    assert.throws(
      () => validateRenderRequest({ url: "https://example.com", wait_until: "forever" }),
      (err) => err instanceof RenderError && err.status === 400,
    );
    assert.equal(normaliseMaskSelectors([""]).ok, false);
    assert.equal(normaliseMaskSelectors("not-an-array").ok, false);
  });

  it("maps RenderError codes to HTTP status codes on POST /render", async () => {
    const srv = await startTestServer({
      inUse: 0,
      maxConcurrency: 2,
      render: async (payload) => {
        if (payload.url === "https://bad-selector.example/") {
          throw new RenderError("invalid_selector", 400, "Invalid mask selectors: [broken", {
            invalid_selectors: ["[broken"],
          });
        }
        return {
          html: "<html><body>ok</body></html>",
          screenshot_png_base64: Buffer.from("png").toString("base64"),
          status_code: 200,
          final_url: payload.url,
          content_type: "text/html",
          masked_count: 1,
          blocked_requests: 0,
          duration_ms: 12,
          truncated_height: false,
        };
      },
    });
    try {
      const okRes = await fetch(`${srv.baseUrl}/render`, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ url: "https://ok.example/" }),
      });
      assert.equal(okRes.status, 200);
      const okJson = await okRes.json();
      assert.equal(okJson.status_code, 200);
      assert.equal(okJson.masked_count, 1);

      const badRes = await fetch(`${srv.baseUrl}/render`, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ url: "https://bad-selector.example/" }),
      });
      assert.equal(badRes.status, 400);
      const badJson = await badRes.json();
      assert.equal(badJson.error, "invalid_selector");
      assert.deepEqual(badJson.invalid_selectors, ["[broken"]);
    } finally {
      await srv.close();
    }
  });
});
