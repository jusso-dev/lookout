import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { SsrfGuard, canonicalIp, parseAllowList, parseCidr } from "../src/ssrf.mjs";

describe("SSRF guard (browser sidecar #101)", () => {
  it("classifies public vs non-public IPv4 and IPv6 addresses", () => {
    const guard = new SsrfGuard();
    const cases = [
      // public
      ["93.184.215.14", true],
      ["1.1.1.1", true],
      ["172.32.0.1", true],
      ["11.0.0.1", true],
      ["2606:4700:4700::1111", true],
      ["::ffff:93.184.215.14", true],
      // private / loopback / link-local / reserved IPv4
      ["0.0.0.0", false],
      ["10.1.2.3", false],
      ["100.64.0.1", false],
      ["127.0.0.1", false],
      ["127.255.255.254", false],
      ["169.254.1.1", false],
      ["172.16.0.1", false],
      ["172.31.255.255", false],
      ["192.0.2.1", false],
      ["192.168.1.1", false],
      ["198.18.0.1", false],
      ["224.0.0.1", false],
      ["255.255.255.255", false],
      // IPv6 blocked ranges
      ["::", false],
      ["::1", false],
      ["fc00::1", false],
      ["fd12:3456::1", false],
      ["fe80::1", false],
      ["ff02::1", false],
      ["2001:db8::1", false],
      // IPv4 embedded in IPv6
      ["::ffff:127.0.0.1", false],
      ["::ffff:10.0.0.1", false],
      ["::127.0.0.1", false],
      ["64:ff9b::a00:1", false],
      ["2002:c0a8:0101::1", false],
      // cloud metadata
      ["169.254.169.254", false],
      ["::ffff:169.254.169.254", false],
      ["fd00:ec2::254", false],
      ["100.100.100.200", false],
    ];
    for (const [addr, expected] of cases) {
      const res = guard.checkIp(null, addr);
      assert.equal(res.ok, expected, `${addr} expected ok=${expected}, got ${JSON.stringify(res)}`);
    }
  });

  it("normalises odd IPv4 encodings in URLs and blocks them", async () => {
    const guard = new SsrfGuard();
    for (const raw of [
      "http://127.1/",
      "http://0177.0.0.1/",
      "http://2130706433/",
      "http://0x7f000001/",
      "http://[::ffff:7f00:1]/",
      "http://169.254.169.254/latest/meta-data/",
    ]) {
      const verdict = await guard.checkUrl(raw);
      assert.equal(verdict.ok, false, `${raw} must be blocked`);
    }
  });

  it("blocks non-http/https schemes on top-level navigation and allows data/blob on sub-requests", async () => {
    const guard = new SsrfGuard();
    for (const raw of ["file:///etc/passwd", "ftp://example.com/", "ws://example.com/"]) {
      const top = await guard.checkUrl(raw, { allowNonNetworkSchemes: false });
      assert.equal(top.ok, false, raw);
      assert.equal(top.kind, "scheme");
    }
    const dataTop = await guard.checkUrl("data:text/html,hi", { allowNonNetworkSchemes: false });
    assert.equal(dataTop.ok, false);
    const dataSub = await guard.checkUrl("data:image/png;base64,AA==", {
      allowNonNetworkSchemes: true,
    });
    assert.equal(dataSub.ok, true);
  });

  it("always blocks cloud metadata even when allowPrivate or allowlist is set", () => {
    const guard = new SsrfGuard({
      allow: parseAllowList("169.254.0.0/16"),
      allowPrivate: true,
    });
    assert.equal(guard.checkIp(null, "10.0.0.1").ok, true);
    assert.equal(guard.checkIp(null, "169.254.1.1").ok, true);
    const meta = guard.checkIp(null, "169.254.169.254");
    assert.equal(meta.ok, false);
    assert.equal(meta.kind, "metadata");
  });

  it("checks DNS resolutions and blocks if any resolved IP is private", async () => {
    const guard = new SsrfGuard({
      resolver: async (host) => {
        if (host === "public.example") return ["93.184.215.14"];
        if (host === "rebind.example") return ["93.184.215.14", "10.0.0.5"];
        if (host === "internal.example") return ["127.0.0.1"];
        return [];
      },
    });
    assert.equal((await guard.checkUrl("https://public.example/")).ok, true);
    assert.equal((await guard.checkUrl("https://rebind.example/")).ok, false);
    assert.equal((await guard.checkUrl("https://internal.example/")).ok, false);
    assert.equal((await guard.checkUrl("https://empty.example/")).ok, false);
  });

  it("supports CIDR and host allowlists", async () => {
    const guard = new SsrfGuard({
      allow: parseAllowList("10.20.0.0/16, 192.168.1.5, Intranet.Example."),
      resolver: async () => ["10.99.0.1"],
    });
    assert.equal(guard.checkIp(null, "10.20.3.4").ok, true);
    assert.equal(guard.checkIp(null, "10.21.0.1").ok, false);
    assert.equal(guard.checkIp(null, "192.168.1.5").ok, true);
    assert.equal((await guard.checkUrl("http://intranet.example/")).ok, true);
    assert.equal((await guard.checkUrl("http://other.example/")).ok, false);
  });

  it("rejects malformed CIDRs and canonicalises IPv4-mapped IPv6", () => {
    assert.throws(() => parseCidr("10.0.0.0/40"));
    assert.equal(canonicalIp("::ffff:127.0.0.1")?.canonical, "127.0.0.1");
  });
});
