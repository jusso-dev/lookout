import assert from "node:assert/strict";
import http from "node:http";
import { after, before, describe, it } from "node:test";
import { BrowserRenderer, RenderError } from "../src/renderer.mjs";
import { SsrfGuard, parseAllowList } from "../src/ssrf.mjs";

const PNG_MAGIC = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);

async function hasChromium() {
  try {
    const { chromium } = await import("playwright-core");
    const browser = await chromium.launch({ headless: true });
    await browser.close();
    return true;
  } catch {
    return false;
  }
}

const chromiumAvailable = await hasChromium();

describe(
  "Playwright browser sidecar integration (#97, #100, #101)",
  { skip: !chromiumAvailable && "Chromium binary not installed in this environment" },
  () => {
    let fixtureServer;
    let fixturePort;
    let privateServer;
    let privatePort;
    let privateHits = 0;
    let renderer;

    before(async () => {
      privateServer = http.createServer((_req, res) => {
        privateHits += 1;
        res.writeHead(200, { "content-type": "image/png" });
        res.end(PNG_MAGIC);
      });
      await new Promise((resolve) => privateServer.listen(0, "127.0.0.1", resolve));
      privatePort = privateServer.address().port;

      fixtureServer = http.createServer((req, res) => {
        if (req.url === "/ssrf-page") {
          res.writeHead(200, { "content-type": "text/html; charset=utf-8" });
          res.end(`<!doctype html>
            <html>
              <head><title>SSRF Fixture</title></head>
              <body>
                <h1 id="heading">Loading...</h1>
                <div class="carousel">Dynamic Ad 123</div>
                <img id="private-img" src="http://127.0.0.1:${privatePort}/secret.png" alt="private" />
                <img id="meta-img" src="http://169.254.169.254/latest/meta-data/" alt="meta" />
                <iframe src="http://127.0.0.1:${privatePort}/frame"></iframe>
                <script>
                  document.getElementById("heading").textContent = "Rendered by JS";
                  fetch("http://127.0.0.1:${privatePort}/api").catch(() => {});
                </script>
              </body>
            </html>`);
          return;
        }
        if (req.url === "/redirect-private") {
          res.writeHead(302, { location: `http://127.0.0.1:${privatePort}/secret` });
          res.end();
          return;
        }
        res.writeHead(404);
        res.end("not found");
      });
      await new Promise((resolve) => fixtureServer.listen(0, "127.0.0.1", resolve));
      fixturePort = fixtureServer.address().port;

      // Allow ONLY `fixture.example` (resolved to 127.0.0.1 by SsrfProxy).
      // Any IP-literal sub-request (127.0.0.1, 169.254.169.254), redirect to
      // 127.0.0.1, or non-allowlisted host MUST be blocked by the SSRF guard!
      const ssrf = new SsrfGuard({
        allow: parseAllowList("fixture.example"),
        resolver: async (host) => (host === "fixture.example" ? ["127.0.0.1"] : []),
      });
      renderer = new BrowserRenderer({
        ssrf,
        maxConcurrency: 2,
      });
    });

    after(async () => {
      await renderer?.close();
      await new Promise((resolve) => fixtureServer?.close(resolve));
      await new Promise((resolve) => privateServer?.close(resolve));
    });

    it("blocks private-IP image, iframe, fetch and metadata sub-requests while rendering JS and applying masks", async () => {
      privateHits = 0;
      const result = await renderer.render({
        url: `http://fixture.example:${fixturePort}/ssrf-page`,
        viewport: { width: 800, height: 600 },
        wait_until: "networkidle",
        mask_selectors: [".carousel"],
        timeout_ms: 15_000,
      });

      assert.equal(result.status_code, 200);
      assert.ok(result.html.includes("Rendered by JS"), "rendered HTML must include JS output");
      assert.equal(result.masked_count, 1, "should mask the .carousel element");
      assert.equal(
        privateHits,
        0,
        "private-IP sub-requests (img, iframe, fetch) must NEVER reach the private server",
      );
      assert.ok(
        result.blocked_requests >= 3,
        `expected at least 3 blocked sub-requests, got ${result.blocked_requests}`,
      );
      const png = Buffer.from(result.screenshot_png_base64, "base64");
      assert.ok(png.subarray(0, 8).equals(PNG_MAGIC), "screenshot must be a valid PNG");
    });

    it("blocks top-level navigation to private IP and redirects to private IP", async () => {
      privateHits = 0;
      await assert.rejects(
        () =>
          renderer.render({
            url: `http://127.0.0.1:${privatePort}/secret`,
            timeout_ms: 10_000,
          }),
        (err) => err instanceof RenderError && err.code === "ssrf_blocked" && err.status === 403,
      );
      await assert.rejects(
        () =>
          renderer.render({
            url: `http://fixture.example:${fixturePort}/redirect-private`,
            timeout_ms: 10_000,
          }),
        (err) => err instanceof RenderError && err.code === "ssrf_blocked" && err.status === 403,
      );
      assert.equal(privateHits, 0, "blocked navigations and redirects must not hit private server");
    });

    it("reports invalid CSS mask selectors instead of ignoring them silently (#100)", async () => {
      await assert.rejects(
        () =>
          renderer.render({
            url: `http://fixture.example:${fixturePort}/ssrf-page`,
            mask_selectors: ["div..invalid[[["],
            timeout_ms: 10_000,
          }),
        (err) =>
          err instanceof RenderError &&
          err.code === "invalid_selector" &&
          err.status === 400 &&
          Array.isArray(err.details.invalid_selectors) &&
          err.details.invalid_selectors.includes("div..invalid[[["),
      );
    });
  },
);
