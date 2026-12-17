import http from "node:http";
import net from "node:net";

/**
 * In-process loopback HTTP/CONNECT proxy enforcing SSRF rules at the TCP
 * socket layer (#101).
 *
 * Every browser request — including HTTP 30x redirect hops, HTTPS CONNECT
 * tunnels, images, XHR, fetch, iframes, fonts, and CSS imports — passes
 * through this proxy. The proxy resolves DNS once, checks EVERY returned IP
 * against `SsrfGuard`, and dials the verified IP directly so DNS rebinding
 * cannot bypass the guard.
 */
export class SsrfProxy {
  /**
   * @param {import("./ssrf.mjs").SsrfGuard} ssrf
   */
  constructor(ssrf) {
    this.ssrf = ssrf;
    /** @type {Map<string, { blocked: number, lastReason: string | null }>} */
    this.contexts = new Map();
    /** @type {http.Server | null} */
    this.server = null;
    /** @type {string | null} */
    this.url = null;
  }

  /**
   * Register per-render tracking state.
   * @param {string} id
   */
  registerContext(id) {
    const state = { blocked: 0, lastReason: null };
    this.contexts.set(id, state);
    return state;
  }

  /**
   * Remove per-render tracking state.
   * @param {string} id
   */
  unregisterContext(id) {
    this.contexts.delete(id);
  }

  async ensureStarted() {
    if (this.server && this.url) return this.url;

    const server = http.createServer((req, res) => {
      void this.#handleHttp(req, res);
    });
    server.on("connect", (req, clientSocket, head) => {
      void this.#handleConnect(req, clientSocket, head);
    });

    await new Promise((resolve, reject) => {
      server.once("error", reject);
      server.listen(0, "127.0.0.1", () => {
        server.off("error", reject);
        resolve();
      });
    });

    const addr = server.address();
    this.server = server;
    this.url = `http://127.0.0.1:${addr.port}`;
    return this.url;
  }

  async close() {
    if (this.server) {
      const s = this.server;
      this.server = null;
      this.url = null;
      await new Promise((resolve) => s.close(resolve));
    }
  }

  /**
   * Extract the per-render context id from `Proxy-Authorization: Basic ...`.
   * @param {http.IncomingMessage} req
   */
  #contextFrom(req) {
    const header = req.headers["proxy-authorization"];
    if (!header || !header.startsWith("Basic ")) return null;
    try {
      const decoded = Buffer.from(header.slice(6).trim(), "base64").toString("utf8");
      const colon = decoded.indexOf(":");
      const user = colon === -1 ? decoded : decoded.slice(0, colon);
      return this.contexts.get(user) ?? null;
    } catch {
      return null;
    }
  }

  #recordBlock(req, reason) {
    const ctx = this.#contextFrom(req);
    if (ctx) {
      ctx.blocked += 1;
      ctx.lastReason = reason;
    }
  }

  /**
   * Forward a plain HTTP proxy request after checking SSRF and pinning IP.
   * @param {http.IncomingMessage} req
   * @param {http.ServerResponse} res
   */
  async #handleHttp(req, res) {
    let target;
    try {
      target = new URL(req.url ?? "");
    } catch {
      res.writeHead(400, { "content-type": "text/plain" });
      res.end("invalid proxy request URL");
      return;
    }

    if (target.protocol !== "http:" && target.protocol !== "https:") {
      const reason = `blocked: scheme ${JSON.stringify(target.protocol.replace(/:$/, ""))} is not http or https`;
      this.#recordBlock(req, reason);
      res.writeHead(403, { "content-type": "text/plain" });
      res.end(reason);
      return;
    }

    const check = await this.ssrf.resolveAndCheckHost(target.hostname);
    if (!check.ok) {
      this.#recordBlock(req, check.reason);
      res.writeHead(403, { "content-type": "text/plain" });
      res.end(check.reason);
      return;
    }

    const port = target.port ? Number(target.port) : 80;
    const headers = { ...req.headers };
    delete headers["proxy-authorization"];
    delete headers["proxy-connection"];
    headers.host = target.host;

    const upstream = http.request(
      {
        host: check.ip,
        port,
        method: req.method,
        path: `${target.pathname}${target.search}`,
        headers,
      },
      (upRes) => {
        res.writeHead(upRes.statusCode ?? 502, upRes.headers);
        upRes.pipe(res);
      },
    );

    upstream.on("error", () => {
      if (!res.headersSent) {
        res.writeHead(502, { "content-type": "text/plain" });
      }
      res.end("upstream connection failed");
    });

    req.pipe(upstream);
  }

  /**
   * Establish an HTTPS CONNECT tunnel after checking SSRF and pinning IP.
   * @param {http.IncomingMessage} req
   * @param {net.Socket} clientSocket
   * @param {Buffer} head
   */
  async #handleConnect(req, clientSocket, head) {
    const authority = req.url ?? "";
    const parsed = parseAuthority(authority);
    if (!parsed) {
      clientSocket.write("HTTP/1.1 400 Bad Request\r\n\r\n");
      clientSocket.destroy();
      return;
    }

    const check = await this.ssrf.resolveAndCheckHost(parsed.host);
    if (!check.ok) {
      this.#recordBlock(req, check.reason);
      clientSocket.write(`HTTP/1.1 403 Forbidden\r\n\r\n${check.reason}`);
      clientSocket.destroy();
      return;
    }

    const upstream = net.connect(parsed.port, check.ip, () => {
      clientSocket.write("HTTP/1.1 200 Connection Established\r\n\r\n");
      if (head && head.length > 0) {
        upstream.write(head);
      }
      upstream.pipe(clientSocket);
      clientSocket.pipe(upstream);
    });

    upstream.on("error", () => {
      clientSocket.write("HTTP/1.1 502 Bad Gateway\r\n\r\n");
      clientSocket.destroy();
    });

    clientSocket.on("error", () => {
      upstream.destroy();
    });
  }
}

/**
 * Parse `host:port` or `[ipv6]:port` from a CONNECT authority.
 * @param {string} authority
 */
function parseAuthority(authority) {
  if (authority.startsWith("[")) {
    const endBracket = authority.indexOf("]");
    if (endBracket === -1) return null;
    const host = authority.slice(1, endBracket);
    const rest = authority.slice(endBracket + 1);
    const port = rest.startsWith(":") ? Number(rest.slice(1)) : 443;
    if (!host || !Number.isInteger(port) || port < 1 || port > 65535) return null;
    return { host, port };
  }
  const lastColon = authority.lastIndexOf(":");
  if (lastColon === -1) return null;
  const host = authority.slice(0, lastColon);
  const port = Number(authority.slice(lastColon + 1));
  if (!host || !Number.isInteger(port) || port < 1 || port > 65535) return null;
  return { host, port };
}
