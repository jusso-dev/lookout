import {
  BrowserRenderer,
  DEFAULT_MAX_CONCURRENCY,
  DEFAULT_MAX_HEIGHT,
  DEFAULT_TIMEOUT_MS,
} from "./renderer.mjs";
import { createServer } from "./server.mjs";
import { SsrfGuard } from "./ssrf.mjs";

function parseIntEnv(name, fallback, min, max) {
  const raw = process.env[name];
  if (!raw || !raw.trim()) return fallback;
  const n = Number(raw);
  if (!Number.isInteger(n) || n < min || n > max) {
    throw new Error(`${name} must be an integer between ${min} and ${max}`);
  }
  return n;
}

const bind = process.env.LOOKOUT_BROWSER_BIND ?? "0.0.0.0:3000";
const lastColon = bind.lastIndexOf(":");
const host = lastColon === -1 ? "0.0.0.0" : bind.slice(0, lastColon);
const port = lastColon === -1 ? 3000 : Number(bind.slice(lastColon + 1));

const maxConcurrency = parseIntEnv(
  "LOOKOUT_BROWSER_MAX_CONCURRENCY",
  DEFAULT_MAX_CONCURRENCY,
  1,
  32,
);
const maxHeight = parseIntEnv("LOOKOUT_BROWSER_MAX_HEIGHT", DEFAULT_MAX_HEIGHT, 800, 50_000);
const defaultTimeoutSecs = parseIntEnv(
  "LOOKOUT_RENDER_TIMEOUT_SECS",
  Math.round(DEFAULT_TIMEOUT_MS / 1000),
  5,
  300,
);

const ssrf = SsrfGuard.fromEnv(process.env);
const renderer = new BrowserRenderer({
  ssrf,
  maxConcurrency,
  maxHeight,
  defaultTimeoutMs: defaultTimeoutSecs * 1000,
});
const server = createServer({ renderer });

server.listen(port, host, () => {
  process.stdout.write(
    `${JSON.stringify({
      ts: new Date().toISOString(),
      level: "info",
      event: "browser_sidecar_listening",
      host,
      port,
      max_concurrency: maxConcurrency,
      max_height: maxHeight,
      default_timeout_secs: defaultTimeoutSecs,
    })}\n`,
  );
});

let shuttingDown = false;
async function shutdown(signal) {
  if (shuttingDown) return;
  shuttingDown = true;
  process.stdout.write(
    `${JSON.stringify({
      ts: new Date().toISOString(),
      level: "info",
      event: "browser_sidecar_stopping",
      signal,
    })}\n`,
  );
  server.close();
  await renderer.close();
  process.exit(0);
}

process.on("SIGTERM", () => void shutdown("SIGTERM"));
process.on("SIGINT", () => void shutdown("SIGINT"));
