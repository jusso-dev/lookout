import {
  formatBytes,
  formatDateTimeInZone,
  formatInterval,
  formatRelative,
  hostOf,
} from "./format";

describe("formatInterval", () => {
  it.each([
    [60, "1 min"],
    [90, "90 s"],
    [300, "5 min"],
    [3600, "1 h"],
    [7200, "2 h"],
    [86400, "1 day"],
    [172800, "2 days"],
  ])("%i seconds -> %s", (secs, out) => {
    expect(formatInterval(secs)).toBe(out);
  });
});

describe("formatRelative", () => {
  const now = Date.parse("2026-12-11T10:00:00Z");
  it("handles past, future and near-now times", () => {
    expect(formatRelative("2026-12-11T09:57:00Z", now, "en")).toBe("3 minutes ago");
    expect(formatRelative("2026-12-11T12:00:00Z", now, "en")).toBe("in 2 hours");
    expect(formatRelative("2026-12-11T10:00:03Z", now, "en")).toBe("just now");
  });
  it("returns the input for invalid dates", () => {
    expect(formatRelative("nope", now)).toBe("nope");
  });
});

describe("hostOf", () => {
  it("extracts host or falls back", () => {
    expect(hostOf("https://a.example:8443/x")).toBe("a.example:8443");
    expect(hostOf("not a url")).toBe("not a url");
  });
});

describe("formatBytes", () => {
  it.each([
    [0, "0 B"],
    [-5, "0 B"],
    [512, "512 B"],
    [1536, "1.5 KB"],
    [5 * 1024 * 1024, "5 MB"],
  ])("%i -> %s", (n, expected) => {
    expect(formatBytes(n)).toBe(expected);
  });
});

describe("formatDateTimeInZone", () => {
  it("formats in the requested IANA zone and falls back on invalid zones", () => {
    const out = formatDateTimeInZone("2026-12-13T09:00:00Z", "Australia/Sydney", "en-AU");
    expect(out).toMatch(/2026/);
    const fallback = formatDateTimeInZone("2026-12-13T09:00:00Z", "Mars/Base", "en-US");
    expect(fallback).toMatch(/UTC/);
    expect(formatDateTimeInZone("not-a-date", "UTC")).toBe("not-a-date");
  });
});
