import crypto from "node:crypto";
import { chromium } from "playwright-core";
import { applyMasksOnPage, normaliseMaskSelectors } from "./mask.mjs";
import { SsrfProxy } from "./proxy.mjs";
import { SsrfGuard } from "./ssrf.mjs";

export const DEFAULT_VIEWPORT = { width: 1280, height: 800 };
export const DEFAULT_TIMEOUT_MS = 45_000;
export const DEFAULT_MAX_CONCURRENCY = 2;
export const DEFAULT_MAX_HEIGHT = 16_000;
export const MAX_REDIRECTS = 10;
export const VALID_WAIT_UNTIL = new Set(["load", "domcontentloaded", "networkidle"]);

export class RenderError extends Error {
  /**
   * @param {string} code
   * @param {number} status
   * @param {string} message
   * @param {Record<string, unknown>} [details]
   */
  constructor(code, status, message, details = {}) {
    super(message);
    this.name = "RenderError";
    this.code = code;
    this.status = status;
    this.details = details;
  }
}

/**
 * Simple FIFO semaphore bounding simultaneous browser contexts.
 */
class Semaphore {
  constructor(max) {
    this.max = Math.max(1, max);
    this.inUse = 0;
    this.queue = [];
  }

  /**
   * Acquire a permit, rejecting if `timeoutMs` elapses while queued.
   * @param {number} timeoutMs
   */
  acquire(timeoutMs) {
    if (this.inUse < this.max) {
      this.inUse += 1;
      return Promise.resolve(() => this.#release());
    }
    return new Promise((resolve, reject) => {
      const entry = { resolve, reject, timer: null };
      entry.timer = setTimeout(() => {
        const idx = this.queue.indexOf(entry);
        if (idx !== -1) this.queue.splice(idx, 1);
        reject(
          new RenderError(
            "pool_exhausted",
            503,
            "browser render pool is saturated; timed out waiting for a slot",
          ),
        );
      }, timeoutMs);
      this.queue.push(entry);
    });
  }

  #release() {
    const next = this.queue.shift();
    if (next) {
      clearTimeout(next.timer);
      next.resolve(() => this.#release());
    } else {
      this.inUse = Math.max(0, this.inUse - 1);
    }
  }
}

/**
 * Validate and normalise a `/render` request payload.
 * @param {unknown} raw
 * @param {number} defaultTimeoutMs
 */
export function validateRenderRequest(raw, defaultTimeoutMs = DEFAULT_TIMEOUT_MS) {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
    throw new RenderError("invalid_request", 400, "request body must be a JSON object");
  }
  const obj = /** @type {Record<string, unknown>} */ (raw);

  if (typeof obj.url !== "string" || !obj.url.trim()) {
    throw new RenderError("invalid_request", 400, "url is required");
  }
  const url = obj.url.trim();
  let parsedUrl;
  try {
    parsedUrl = new URL(url);
  } catch {
    throw new RenderError("invalid_request", 400, "url is not a valid URL");
  }
  if (parsedUrl.protocol !== "http:" && parsedUrl.protocol !== "https:") {
    throw new RenderError("ssrf_blocked", 403, `blocked: scheme ${parsedUrl.protocol} is not http or https`);
  }

  const vp = obj.viewport && typeof obj.viewport === "object" ? obj.viewport : {};
  const width = vp.width === undefined ? DEFAULT_VIEWPORT.width : Number(vp.width);
  const height = vp.height === undefined ? DEFAULT_VIEWPORT.height : Number(vp.height);
  if (!Number.isInteger(width) || width < 320 || width > 3840) {
    throw new RenderError("invalid_request", 400, "viewport.width must be an integer between 320 and 3840");
  }
  if (!Number.isInteger(height) || height < 240 || height > 2160) {
    throw new RenderError("invalid_request", 400, "viewport.height must be an integer between 240 and 2160");
  }

  const waitUntil = obj.wait_until === undefined ? "networkidle" : String(obj.wait_until);
  if (!VALID_WAIT_UNTIL.has(waitUntil)) {
    throw new RenderError(
      "invalid_request",
      400,
      "wait_until must be one of load, domcontentloaded, networkidle",
    );
  }

  const timeoutMs =
    obj.timeout_ms === undefined
      ? obj.timeout === undefined
        ? defaultTimeoutMs
        : Number(obj.timeout) * 1000
      : Number(obj.timeout_ms);
  if (!Number.isFinite(timeoutMs) || timeoutMs < 1000 || timeoutMs > 300_000) {
    throw new RenderError(
      "invalid_request",
      400,
      "timeout_ms must be between 1000 and 300000",
    );
  }

  const maskResult = normaliseMaskSelectors(obj.mask_selectors);
  if (!maskResult.ok) {
    throw new RenderError("invalid_selector", 400, maskResult.message, {
      invalid_selectors: maskResult.invalid,
    });
  }

  const userAgent =
    typeof obj.user_agent === "string" && obj.user_agent.trim() ? obj.user_agent.trim() : undefined;

  /** @type {Record<string, string>} */
  const headers = {};
  if (obj.headers && typeof obj.headers === "object" && !Array.isArray(obj.headers)) {
    for (const [k, v] of Object.entries(obj.headers)) {
      if (typeof v === "string") {
        headers[k] = v;
      }
    }
  }

  return {
    url: parsedUrl.toString(),
    viewport: { width, height },
    waitUntil,
    timeoutMs: Math.round(timeoutMs),
    maskSelectors: maskResult.selectors,
    userAgent,
    headers,
  };
}

/**
 * Headless Chromium renderer with per-request isolated contexts and
 * sub-request SSRF interception (#96, #97, #100, #101).
 */
export class BrowserRenderer {
  /**
   * @param {{ ssrf?: SsrfGuard, maxConcurrency?: number, maxHeight?: number, defaultTimeoutMs?: number, launchOptions?: Record<string, unknown> }} [opts]
   */
  constructor(opts = {}) {
    this.ssrf = opts.ssrf ?? SsrfGuard.fromEnv();
    this.maxConcurrency = opts.maxConcurrency ?? DEFAULT_MAX_CONCURRENCY;
    this.maxHeight = opts.maxHeight ?? DEFAULT_MAX_HEIGHT;
    this.defaultTimeoutMs = opts.defaultTimeoutMs ?? DEFAULT_TIMEOUT_MS;
    this.launchOptions = opts.launchOptions ?? {};
    this.semaphore = new Semaphore(this.maxConcurrency);
    this.proxy = new SsrfProxy(this.ssrf);
    /** @type {Promise<import("playwright-core").Browser> | null} */
    this.browserPromise = null;
  }

  get inUse() {
    return this.semaphore.inUse;
  }

  async #getBrowser() {
    if (!this.browserPromise) {
      this.browserPromise = chromium
        .launch({
          headless: true,
          args: [
            // Force even loopback addresses through SsrfProxy so redirects to
            // 127.0.0.1 / [::1] can never bypass the proxy (#101).
            "--proxy-bypass-list=<-loopback>",
            "--disable-dev-shm-usage",
            "--disable-gpu",
            "--disable-extensions",
            "--disable-background-networking",
            "--disable-sync",
            "--disable-translate",
            "--metrics-recording-only",
            "--mute-audio",
            "--no-first-run",
            "--disable-features=Translate,BackForwardCache,AcceptCHFrame",
          ],
          ...this.launchOptions,
        })
        .catch((err) => {
          this.browserPromise = null;
          throw err;
        });
    }
    const browser = await this.browserPromise;
    if (!browser.isConnected()) {
      this.browserPromise = null;
      return this.#getBrowser();
    }
    return browser;
  }

  async close() {
    await this.proxy.close().catch(() => {});
    if (this.browserPromise) {
      const p = this.browserPromise;
      this.browserPromise = null;
      try {
        const b = await p;
        await b.close();
      } catch {
        // Ignore close errors during shutdown.
      }
    }
  }

  /**
   * Render a URL, returning rendered HTML and a PNG screenshot.
   * @param {unknown} rawReq
   */
  async render(rawReq) {
    const req = validateRenderRequest(rawReq, this.defaultTimeoutMs);
    const started = Date.now();

    // Check top-level URL before acquiring a browser context.
    const topCheck = await this.ssrf.checkUrl(req.url, { allowNonNetworkSchemes: false });
    if (!topCheck.ok) {
      throw new RenderError("ssrf_blocked", 403, topCheck.reason);
    }

    const release = await this.semaphore.acquire(req.timeoutMs);
    const contextId = crypto.randomUUID();
    const proxyState = this.proxy.registerContext(contextId);
    let context = null;
    try {
      const [browser, proxyUrl] = await Promise.all([
        this.#getBrowser(),
        this.proxy.ensureStarted(),
      ]);
      // Fresh incognito context per render: all traffic forced through the
      // SSRF proxy (including 30x redirect hops and HTTPS CONNECT tunnels),
      // with no cookies, storage, downloads, permissions, or service workers.
      context = await browser.newContext({
        viewport: req.viewport,
        acceptDownloads: false,
        permissions: [],
        serviceWorkers: "block",
        ignoreHTTPSErrors: false,
        proxy: {
          server: proxyUrl,
          username: contextId,
          password: "x",
        },
        ...(req.userAgent ? { userAgent: req.userAgent } : {}),
        ...(Object.keys(req.headers).length > 0 ? { extraHTTPHeaders: req.headers } : {}),
      });

      const page = await context.newPage();
      page.setDefaultTimeout(req.timeoutMs);
      page.setDefaultNavigationTimeout(req.timeoutMs);

      let routeBlockedRequests = 0;
      /** @type {string | null} */
      let topLevelBlockReason = null;

      // Defense-in-depth request interception alongside the socket-level SSRF
      // proxy: catches non-http schemes and redirect-hop limits immediately.
      await context.route("**/*", async (route) => {
        const request = route.request();
        const targetUrl = request.url();
        const isMainNav = request.isNavigationRequest() && request.frame() === page.mainFrame();

        // Count redirect hops to prevent infinite redirect loops.
        let hops = 0;
        let prev = request.redirectedFrom();
        while (prev) {
          hops += 1;
          prev = prev.redirectedFrom();
        }
        if (hops > MAX_REDIRECTS) {
          routeBlockedRequests += 1;
          if (isMainNav) {
            topLevelBlockReason = `blocked: exceeded maximum redirects (${MAX_REDIRECTS})`;
          }
          await route.abort("blockedbyclient");
          return;
        }

        const verdict = await this.ssrf.checkUrl(targetUrl, {
          allowNonNetworkSchemes: !isMainNav,
        });
        if (!verdict.ok) {
          routeBlockedRequests += 1;
          if (isMainNav) {
            topLevelBlockReason = verdict.reason;
          }
          await route.abort("blockedbyclient");
          return;
        }

        await route.continue();
      });

      let response;
      try {
        response = await page.goto(req.url, {
          waitUntil: /** @type {"load" | "domcontentloaded" | "networkidle"} */ (req.waitUntil),
          timeout: req.timeoutMs,
        });
      } catch (err) {
        const totalBlocked = routeBlockedRequests + proxyState.blocked;
        if (topLevelBlockReason) {
          throw new RenderError("ssrf_blocked", 403, topLevelBlockReason, {
            blocked_requests: totalBlocked,
          });
        }
        const message = err instanceof Error ? err.message : String(err);
        if (message.includes("Timeout") || message.includes("timeout")) {
          throw new RenderError("timeout", 504, `page render timed out after ${req.timeoutMs}ms`);
        }
        if (proxyState.lastReason) {
          throw new RenderError("ssrf_blocked", 403, proxyState.lastReason, {
            blocked_requests: totalBlocked,
          });
        }
        throw new RenderError("render_failed", 502, `page navigation failed: ${message}`);
      }

      const blockedRequests = routeBlockedRequests + proxyState.blocked;

      // If the main navigation ended on a URL blocked by SSRF (e.g. a 302
      // redirect whose target was blocked with 403 by SsrfProxy), reject it.
      const finalUrl = page.url();
      const finalCheck = await this.ssrf.checkUrl(finalUrl, { allowNonNetworkSchemes: false });
      if (!finalCheck.ok) {
        throw new RenderError("ssrf_blocked", 403, finalCheck.reason, {
          blocked_requests: blockedRequests,
        });
      }

      if (topLevelBlockReason) {
        throw new RenderError("ssrf_blocked", 403, topLevelBlockReason, {
          blocked_requests: blockedRequests,
        });
      }

      // Extract rendered HTML BEFORE visual masking so HTML filters/signals
      // evaluate the real rendered DOM (#97, #100).
      const html = await page.content();
      const statusCode = response ? response.status() : 200;
      const contentType = response ? (response.headers()["content-type"] ?? "text/html") : "text/html";

      // Apply visual masks before taking the screenshot (#100).
      const maskResult = await applyMasksOnPage(page, req.maskSelectors);
      if (maskResult.invalidSelectors.length > 0) {
        throw new RenderError(
          "invalid_selector",
          400,
          `Invalid mask selectors: ${maskResult.invalidSelectors.join(", ")}`,
          { invalid_selectors: maskResult.invalidSelectors },
        );
      }

      // Measure document height so very tall / infinite-scroll pages are capped.
      const docHeight = await page.evaluate(() =>
        Math.max(
          document.documentElement?.scrollHeight ?? 0,
          document.body?.scrollHeight ?? 0,
          window.innerHeight,
        ),
      );
      const cappedHeight = Math.min(Math.max(docHeight, req.viewport.height), this.maxHeight);
      const truncatedHeight = docHeight > this.maxHeight;

      const screenshotBuf = truncatedHeight
        ? await page.screenshot({
            type: "png",
            fullPage: false,
            clip: { x: 0, y: 0, width: req.viewport.width, height: cappedHeight },
            timeout: req.timeoutMs,
          })
        : await page.screenshot({
            type: "png",
            fullPage: true,
            timeout: req.timeoutMs,
          });

      return {
        html,
        screenshot_png_base64: screenshotBuf.toString("base64"),
        status_code: statusCode,
        final_url: finalUrl,
        content_type: contentType,
        masked_count: maskResult.maskedCount,
        blocked_requests: blockedRequests,
        duration_ms: Date.now() - started,
        truncated_height: truncatedHeight,
      };
    } finally {
      this.proxy.unregisterContext(contextId);
      if (context) {
        await context.close().catch(() => {});
      }
      release();
    }
  }
}
