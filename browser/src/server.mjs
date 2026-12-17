import http from "node:http";
import { RenderError } from "./renderer.mjs";

const MAX_REQUEST_BYTES = 256 * 1024;

function sendJson(res, status, payload) {
  const body = JSON.stringify(payload);
  res.writeHead(status, {
    "content-type": "application/json; charset=utf-8",
    "content-length": Buffer.byteLength(body),
    "x-content-type-options": "nosniff",
    "cache-control": "no-store",
  });
  res.end(body);
}

/**
 * Read a bounded JSON request body.
 * @param {http.IncomingMessage} req
 */
async function readJsonBody(req) {
  const chunks = [];
  let total = 0;
  for await (const chunk of req) {
    total += chunk.length;
    if (total > MAX_REQUEST_BYTES) {
      throw new RenderError("payload_too_large", 413, "request body exceeds 256 KiB limit");
    }
    chunks.push(chunk);
  }
  const raw = Buffer.concat(chunks).toString("utf8");
  if (!raw.trim()) {
    throw new RenderError("invalid_request", 400, "request body must not be empty");
  }
  try {
    return JSON.parse(raw);
  } catch {
    throw new RenderError("invalid_request", 400, "request body must be valid JSON");
  }
}

/**
 * Create the browser sidecar HTTP server (#96, #97).
 *
 * Exposes:
 * - `GET /healthz`: liveness & concurrency status
 * - `POST /render`: render URL and return HTML + PNG screenshot
 *
 * @param {{ renderer: { render: (req: unknown) => Promise<unknown>, inUse: number, maxConcurrency: number }, logger?: (entry: Record<string, unknown>) => void }} opts
 */
export function createServer({ renderer, logger = defaultLog }) {
  return http.createServer(async (req, res) => {
    const method = req.method ?? "GET";
    const path = (req.url ?? "/").split("?")[0];

    if (method === "GET" && path === "/healthz") {
      sendJson(res, 200, {
        status: "ok",
        browser: "chromium",
        in_use: renderer.inUse,
        max_concurrency: renderer.maxConcurrency,
      });
      return;
    }

    if (method === "POST" && path === "/render") {
      try {
        const payload = await readJsonBody(req);
        const result = await renderer.render(payload);
        logger({
          level: "info",
          event: "render_ok",
          status_code: result.status_code,
          duration_ms: result.duration_ms,
          masked_count: result.masked_count,
          blocked_requests: result.blocked_requests,
        });
        sendJson(res, 200, result);
      } catch (err) {
        if (err instanceof RenderError) {
          logger({
            level: err.status >= 500 ? "error" : "warn",
            event: "render_error",
            code: err.code,
            status: err.status,
            message: err.message,
          });
          sendJson(res, err.status, {
            error: err.code,
            message: err.message,
            ...err.details,
          });
          return;
        }
        const message = err instanceof Error ? err.message : String(err);
        logger({
          level: "error",
          event: "render_unexpected_error",
          message,
        });
        sendJson(res, 500, {
          error: "internal_error",
          message: "unexpected browser render error",
        });
      }
      return;
    }

    if (path === "/healthz" || path === "/render") {
      sendJson(res, 405, { error: "method_not_allowed", message: "method not allowed" });
      return;
    }

    sendJson(res, 404, { error: "not_found", message: "no such route" });
  });
}

function defaultLog(entry) {
  process.stdout.write(`${JSON.stringify({ ts: new Date().toISOString(), ...entry })}\n`);
}
