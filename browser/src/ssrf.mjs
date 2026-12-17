import dns from "node:dns/promises";
import net from "node:net";

/**
 * SSRF guard for the browser sidecar (#101).
 *
 * Mirrors `backend/src/net/ssrf.rs`:
 * - Only `http:` and `https:` are permitted for network requests.
 *   (`about:blank`, `data:`, and `blob:` make no network connections.)
 * - Cloud metadata addresses are ALWAYS blocked, even when `allowPrivate` or
 *   `allow` entries cover their range.
 * - All non-public unicast IPv4/IPv6 ranges (loopback, RFC1918, link-local,
 *   CGNAT, multicast, ULA, documentation, benchmarking, reserved) are blocked
 *   unless explicitly allowed.
 * - IPv4-mapped (`::ffff:a.b.c.d`), IPv4-compatible (`::a.b.c.d`), NAT64
 *   (`64:ff9b::/96`), and 6to4 (`2002::/16`) IPv6 addresses are unwrapped and
 *   checked against IPv4 rules.
 */

const METADATA_CIDRS = [
  "169.254.169.254/32", // AWS, GCP, Azure, OpenStack, DigitalOcean
  "169.254.170.2/32", // AWS ECS task metadata
  "100.100.100.200/32", // Alibaba Cloud
  "fd00:ec2::254/128", // AWS IPv6
];

const BLOCKED_V4_CIDRS = [
  "0.0.0.0/8", // "this network"
  "10.0.0.0/8", // private
  "100.64.0.0/10", // carrier-grade NAT
  "127.0.0.0/8", // loopback
  "169.254.0.0/16", // link-local
  "172.16.0.0/12", // private
  "192.0.0.0/24", // IETF protocol assignments
  "192.0.2.0/24", // documentation
  "192.88.99.0/24", // 6to4 relay anycast
  "192.168.0.0/16", // private
  "198.18.0.0/15", // benchmarking
  "198.51.100.0/24", // documentation
  "203.0.113.0/24", // documentation
  "224.0.0.0/4", // multicast
  "240.0.0.0/4", // reserved, includes broadcast
];

const BLOCKED_V6_CIDRS = [
  "::/128", // unspecified
  "::1/128", // loopback
  "100::/64", // discard
  "2001:db8::/32", // documentation
  "fc00::/7", // unique local
  "fe80::/10", // link-local
  "fec0::/10", // deprecated site-local
  "ff00::/8", // multicast
];

/**
 * Parse a canonical IPv4 dotted quad to a 32-bit BigInt.
 * @param {string} ip
 * @returns {bigint | null}
 */
export function parseIpv4(ip) {
  if (net.isIPv4(ip) === false) return null;
  const parts = ip.split(".");
  if (parts.length !== 4) return null;
  let value = 0n;
  for (const part of parts) {
    const n = Number(part);
    if (!Number.isInteger(n) || n < 0 || n > 255) return null;
    value = (value << 8n) | BigInt(n);
  }
  return value;
}

/**
 * Parse an IPv6 address (with optional `::` and embedded IPv4 tail) to a 128-bit BigInt.
 * @param {string} raw
 * @returns {bigint | null}
 */
export function parseIpv6(raw) {
  let ip = raw;
  if (ip.startsWith("[") && ip.endsWith("]")) {
    ip = ip.slice(1, -1);
  }
  if (ip.includes("%")) return null; // Reject zone IDs.
  if (net.isIPv6(ip) === false) return null;

  // Handle embedded IPv4 tail (e.g. ::ffff:127.0.0.1)
  const lastColon = ip.lastIndexOf(":");
  if (lastColon !== -1 && ip.slice(lastColon + 1).includes(".")) {
    const v4 = parseIpv4(ip.slice(lastColon + 1));
    if (v4 === null) return null;
    const hi = Number((v4 >> 16n) & 0xffffn).toString(16);
    const lo = Number(v4 & 0xffffn).toString(16);
    ip = `${ip.slice(0, lastColon + 1)}${hi}:${lo}`;
  }

  const halves = ip.split("::");
  if (halves.length > 2) return null;

  const left = halves[0] ? halves[0].split(":") : [];
  const right = halves.length === 2 && halves[1] ? halves[1].split(":") : [];

  let groups;
  if (halves.length === 2) {
    const missing = 8 - (left.length + right.length);
    if (missing < 1) return null;
    groups = [...left, ...Array(missing).fill("0"), ...right];
  } else {
    if (left.length !== 8) return null;
    groups = left;
  }

  let value = 0n;
  for (const g of groups) {
    if (!/^[0-9a-fA-F]{1,4}$/.test(g)) return null;
    value = (value << 16n) | BigInt(parseInt(g, 16));
  }
  return value;
}

/**
 * Format a 32-bit BigInt as canonical IPv4 dotted quad.
 * @param {bigint} v
 */
function formatIpv4(v) {
  return [
    Number((v >> 24n) & 0xffn),
    Number((v >> 16n) & 0xffn),
    Number((v >> 8n) & 0xffn),
    Number(v & 0xffn),
  ].join(".");
}

/**
 * Parse a CIDR string into `{ version, network, mask }`.
 * @param {string} cidr
 */
export function parseCidr(cidr) {
  const trimmed = cidr.trim();
  const slash = trimmed.indexOf("/");
  const addrPart = slash === -1 ? trimmed : trimmed.slice(0, slash);
  const prefixPart = slash === -1 ? null : trimmed.slice(slash + 1);

  const v4 = parseIpv4(addrPart);
  if (v4 !== null) {
    const prefix = prefixPart === null ? 32 : Number(prefixPart);
    if (!Number.isInteger(prefix) || prefix < 0 || prefix > 32) {
      throw new Error(`Invalid IPv4 CIDR: ${cidr}`);
    }
    const mask = prefix === 0 ? 0n : (~0n << BigInt(32 - prefix)) & 0xffffffffn;
    return { version: 4, network: v4 & mask, mask };
  }

  const v6 = parseIpv6(addrPart);
  if (v6 !== null) {
    const prefix = prefixPart === null ? 128 : Number(prefixPart);
    if (!Number.isInteger(prefix) || prefix < 0 || prefix > 128) {
      throw new Error(`Invalid IPv6 CIDR: ${cidr}`);
    }
    const allOnes = (1n << 128n) - 1n;
    const mask = prefix === 0 ? 0n : (allOnes << BigInt(128 - prefix)) & allOnes;
    return { version: 6, network: v6 & mask, mask };
  }

  throw new Error(`Invalid IP/CIDR: ${cidr}`);
}

/**
 * Canonicalise an IP string into `{ version: 4 | 6, value: bigint, canonical: string }`,
 * unwrapping IPv4-mapped, IPv4-compatible, and NAT64 addresses to IPv4.
 * @param {string} raw
 */
export function canonicalIp(raw) {
  const cleaned = raw.startsWith("[") && raw.endsWith("]") ? raw.slice(1, -1) : raw;
  const v4 = parseIpv4(cleaned);
  if (v4 !== null) {
    return { version: 4, value: v4, canonical: formatIpv4(v4) };
  }

  const v6 = parseIpv6(cleaned);
  if (v6 === null) return null;

  const upper96 = v6 >> 32n;
  const lower32 = v6 & 0xffffffffn;

  // ::ffff:0:0/96 (IPv4-mapped)
  if (upper96 === 0xffffn) {
    return { version: 4, value: lower32, canonical: formatIpv4(lower32) };
  }
  // ::/96 (deprecated IPv4-compatible), excluding :: and ::1
  if (upper96 === 0n && lower32 > 1n) {
    return { version: 4, value: lower32, canonical: formatIpv4(lower32) };
  }
  // 64:ff9b::/96 (NAT64 well-known prefix)
  if (upper96 === 0x0064ff9b0000000000000000n) {
    return { version: 4, value: lower32, canonical: formatIpv4(lower32) };
  }

  return { version: 6, value: v6, canonical: cleaned.toLowerCase() };
}

function cidrContains(cidr, parsedIp) {
  if (cidr.version !== parsedIp.version) return false;
  return (parsedIp.value & cidr.mask) === cidr.network;
}

const METADATA_PARSED = METADATA_CIDRS.map(parseCidr);
const BLOCKED_V4_PARSED = BLOCKED_V4_CIDRS.map(parseCidr);
const BLOCKED_V6_PARSED = BLOCKED_V6_CIDRS.map(parseCidr);

function isNonPublic(parsedIp) {
  if (parsedIp.version === 4) {
    return BLOCKED_V4_PARSED.some((c) => cidrContains(c, parsedIp));
  }
  // 6to4 (2002::/16) embeds an IPv4 address in bits 16..48.
  if (parsedIp.value >> 112n === 0x2002n) {
    const embeddedV4 = (parsedIp.value >> 80n) & 0xffffffffn;
    return isNonPublic({ version: 4, value: embeddedV4, canonical: formatIpv4(embeddedV4) });
  }
  return BLOCKED_V6_PARSED.some((c) => cidrContains(c, parsedIp));
}

/**
 * Parse comma-separated `LOOKOUT_SSRF_ALLOW` entries (CIDRs, IPs, or hostnames).
 * @param {string | undefined} raw
 */
export function parseAllowList(raw) {
  if (!raw || !raw.trim()) return [];
  const entries = [];
  for (const token of raw.split(",")) {
    const s = token.trim();
    if (!s) continue;
    try {
      const cidr = parseCidr(s);
      entries.push({ kind: "net", cidr });
    } catch {
      const host = s.replace(/\.+$/, "").toLowerCase();
      if (!/^[a-z0-9.-]+$/.test(host)) {
        throw new Error(`Invalid LOOKOUT_SSRF_ALLOW entry: ${JSON.stringify(s)}`);
      }
      entries.push({ kind: "host", host });
    }
  }
  return entries;
}

export class SsrfGuard {
  /**
   * @param {{ allow?: ReturnType<typeof parseAllowList>, allowPrivate?: boolean, resolver?: (host: string) => Promise<string[]> }} [opts]
   */
  constructor(opts = {}) {
    this.allow = opts.allow ?? [];
    this.allowPrivate = Boolean(opts.allowPrivate);
    this.resolver =
      opts.resolver ??
      (async (host) => {
        const records = await dns.lookup(host, { all: true, verbatim: true });
        return records.map((r) => r.address);
      });
  }

  /**
   * Build a guard from environment variables.
   * @param {Record<string, string | undefined>} env
   */
  static fromEnv(env = process.env) {
    const allow = parseAllowList(env.LOOKOUT_SSRF_ALLOW);
    const allowPrivate = String(env.LOOKOUT_SSRF_ALLOW_PRIVATE ?? "false").toLowerCase() === "true";
    return new SsrfGuard({ allow, allowPrivate });
  }

  /**
   * Check a single resolved or literal IP address.
   * @param {string | null} host
   * @param {string} ip
   * @returns {{ ok: true } | { ok: false, kind: "metadata" | "private" | "invalid_ip", reason: string }}
   */
  checkIp(host, ip) {
    const parsed = canonicalIp(ip);
    if (!parsed) {
      return { ok: false, kind: "invalid_ip", reason: `blocked: invalid IP address (${ip})` };
    }
    if (METADATA_PARSED.some((c) => cidrContains(c, parsed))) {
      return {
        ok: false,
        kind: "metadata",
        reason: `blocked: cloud metadata address (${parsed.canonical})`,
      };
    }
    if (!isNonPublic(parsed) || this.allowPrivate || this.#allows(host, parsed)) {
      return { ok: true };
    }
    return {
      ok: false,
      kind: "private",
      reason: `blocked: private address (${parsed.canonical})`,
    };
  }

  /**
   * Validate a URL and (for hostnames) resolve DNS and check every returned IP.
   *
   * `allowNonNetworkSchemes`: when true (for browser sub-requests), `about:blank`,
   * `data:` and `blob:` are permitted because they make no network connections.
   * Top-level navigation URLs should pass `allowNonNetworkSchemes: false`.
   *
   * @param {string} rawUrl
   * @param {{ allowNonNetworkSchemes?: boolean }} [options]
   * @returns {Promise<{ ok: true } | { ok: false, kind: string, reason: string }>}
   */
  async checkUrl(rawUrl, options = {}) {
    const allowNonNetworkSchemes = Boolean(options.allowNonNetworkSchemes);
    let parsedUrl;
    try {
      parsedUrl = new URL(rawUrl);
    } catch {
      return { ok: false, kind: "invalid_url", reason: `blocked: invalid URL (${rawUrl})` };
    }

    if (
      allowNonNetworkSchemes &&
      (parsedUrl.href === "about:blank" ||
        parsedUrl.protocol === "data:" ||
        parsedUrl.protocol === "blob:")
    ) {
      return { ok: true };
    }

    if (parsedUrl.protocol !== "http:" && parsedUrl.protocol !== "https:") {
      return {
        ok: false,
        kind: "scheme",
        reason: `blocked: scheme ${JSON.stringify(parsedUrl.protocol.replace(/:$/, ""))} is not http or https`,
      };
    }

    const hostname = parsedUrl.hostname;
    if (!hostname) {
      return { ok: false, kind: "invalid_url", reason: "blocked: URL has no host" };
    }

    // URL.hostname already normalises odd IPv4 encodings (0x7f000001, 127.1,
    // 2130706433, octal) into canonical dotted-quad IPv4, and wraps IPv6 in [...].
    const literal = canonicalIp(hostname);
    if (literal) {
      return this.checkIp(null, hostname);
    }

    let addresses;
    try {
      addresses = await this.resolver(hostname);
    } catch {
      return {
        ok: false,
        kind: "no_addresses",
        reason: `blocked: ${hostname} could not be resolved`,
      };
    }

    if (!addresses || addresses.length === 0) {
      return {
        ok: false,
        kind: "no_addresses",
        reason: `blocked: ${hostname} resolved to no addresses`,
      };
    }

    for (const addr of addresses) {
      const verdict = this.checkIp(hostname, addr);
      if (!verdict.ok) {
        return verdict;
      }
    }

    return { ok: true, addresses };
  }

  /**
   * Resolve a hostname (or validate an IP literal) and return the first
   * verified IP address so callers can connect directly to it without a second
   * DNS lookup (prevents DNS rebinding).
   *
   * @param {string} hostname
   * @returns {Promise<{ ok: true, ip: string } | { ok: false, kind: string, reason: string }>}
   */
  async resolveAndCheckHost(hostname) {
    const cleaned = hostname.startsWith("[") && hostname.endsWith("]")
      ? hostname.slice(1, -1)
      : hostname;
    const literal = canonicalIp(cleaned);
    if (literal) {
      const verdict = this.checkIp(null, cleaned);
      if (!verdict.ok) return verdict;
      return { ok: true, ip: literal.canonical };
    }

    let addresses;
    try {
      addresses = await this.resolver(cleaned);
    } catch {
      return {
        ok: false,
        kind: "no_addresses",
        reason: `blocked: ${cleaned} could not be resolved`,
      };
    }
    if (!addresses || addresses.length === 0) {
      return {
        ok: false,
        kind: "no_addresses",
        reason: `blocked: ${cleaned} resolved to no addresses`,
      };
    }
    for (const addr of addresses) {
      const verdict = this.checkIp(cleaned, addr);
      if (!verdict.ok) {
        return verdict;
      }
    }
    return { ok: true, ip: addresses[0] };
  }

  #allows(host, parsedIp) {
    const normHost = host ? host.replace(/\.+$/, "").toLowerCase() : null;
    for (const entry of this.allow) {
      if (entry.kind === "net" && cidrContains(entry.cidr, parsedIp)) {
        return true;
      }
      if (entry.kind === "host" && normHost !== null && entry.host === normHost) {
        return true;
      }
    }
    return false;
  }
}
