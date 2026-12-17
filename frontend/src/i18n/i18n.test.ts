import { readdirSync, readFileSync, statSync } from "node:fs";
import { dirname, join, relative } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { formatConfidence } from "../lib/ai";
import {
  formatBytes,
  formatDateTime,
  formatDateTimeInZone,
  formatInterval,
  formatRelative,
} from "../lib/format";
import {
  browserLocale,
  CATALOGUES,
  channelKindLabel,
  DEFAULT_LOCALE,
  enAU,
  formatNumber,
  formatPercent,
  plural,
  resolveCatalogue,
  resolveLocale,
  roleLabel,
  severityLabel,
  t,
  type MessageKey,
} from "./index";

const SRC_ROOT = dirname(dirname(fileURLToPath(import.meta.url)));

function collectSourceFiles(dir: string): string[] {
  const out: string[] = [];
  for (const entry of readdirSync(dir)) {
    const full = join(dir, entry);
    const stat = statSync(full);
    if (stat.isDirectory()) {
      if (entry === "test" || entry === "mocks" || entry === "__tests__") {
        continue;
      }
      out.push(...collectSourceFiles(full));
    } else if (
      (entry.endsWith(".ts") || entry.endsWith(".tsx")) &&
      !entry.endsWith(".test.ts") &&
      !entry.endsWith(".test.tsx") &&
      entry !== "en-AU.ts" &&
      entry !== "generated.ts" &&
      entry !== "vite-env.d.ts"
    ) {
      out.push(full);
    }
  }
  return out;
}

describe("i18n catalogue and helpers", () => {
  it("resolves exact, case-insensitive, language-prefix and fallback locales", () => {
    expect(DEFAULT_LOCALE).toBe("en-AU");
    expect(CATALOGUES["en-AU"]).toBe(enAU);
    expect(resolveLocale("en-AU")).toBe("en-AU");
    expect(resolveLocale("en-au")).toBe("en-AU");
    expect(resolveLocale("en-GB")).toBe("en-AU");
    expect(resolveLocale("fr-FR")).toBe("en-AU");
    expect(resolveCatalogue("en-AU")).toBe(enAU);
    expect(resolveCatalogue("en-au")).toBe(enAU);
    expect(resolveCatalogue("en-GB")).toBe(enAU);
    expect(resolveCatalogue("fr-FR")).toBe(enAU);
    expect(browserLocale()).toBeTruthy();
  });

  it("looks up keys and interpolates placeholders safely", () => {
    expect(t("app.name")).toBe("Lookout");
    expect(t("app.documentTitle", { title: "Watches" })).toBe("Watches · Lookout");
    expect(t("app.footerVersion", { version: "0.2.0" })).toBe("Lookout UI 0.2.0");
    // Unsupplied placeholder stays intact rather than turning into "undefined".
    expect(t("app.footerVersion", {})).toBe("Lookout UI {version}");
  });

  it("selects singular and plural forms using the matched catalogue locale", () => {
    expect(plural(1, "watches.countSingular", "watches.countPlural", undefined, "en-AU")).toBe(
      "1 watch",
    );
    expect(plural(0, "watches.countSingular", "watches.countPlural", undefined, "en-AU")).toBe(
      "0 watches",
    );
    expect(plural(1234, "watches.countSingular", "watches.countPlural", undefined, "en-AU")).toBe(
      "1,234 watches",
    );
    expect(plural(1234, "watches.countSingular", "watches.countPlural", undefined, "de-DE")).toBe(
      "1.234 watches",
    );
    // Non-English browser locales falling back to en-AU keep English singular/plural grammar.
    expect(plural(1, "watches.countSingular", "watches.countPlural", undefined, "ja-JP")).toBe(
      "1 watch",
    );
    expect(plural(0, "watches.countSingular", "watches.countPlural", undefined, "fr-FR")).toBe(
      "0 watches",
    );
  });

  it("translates known role, severity, and channel kind labels with raw fallback", () => {
    expect(roleLabel("owner")).toBe("Owner");
    expect(roleLabel("editor")).toBe("Editor");
    expect(roleLabel("viewer")).toBe("Viewer");
    expect(roleLabel("custom")).toBe("custom");
    expect(severityLabel("high")).toBe("high");
    expect(severityLabel("unknown")).toBe("unknown");
    expect(channelKindLabel("webhook")).toBe("Webhook");
    expect(channelKindLabel("email")).toBe("Email");
    expect(channelKindLabel("slack")).toBe("Slack");
    expect(channelKindLabel("pagerduty")).toBe("pagerduty");
  });

  it("formats numbers, percentages, bytes, intervals and dates using Intl with locale", () => {
    expect(formatNumber(12345, undefined, "en-AU")).toBe("12,345");
    expect(formatNumber(12345, undefined, "de-DE")).toBe("12.345");
    expect(formatPercent(0.82, "en-AU")).toBe("82%");
    expect(formatConfidence(0.91, "en-AU")).toBe("91%");
    expect(formatBytes(1536, "en-AU")).toBe("1.5 KB");
    expect(formatBytes(1536, "de-DE")).toBe("1,5 KB");
    expect(formatInterval(86400, "en-AU")).toBe("1 day");
    expect(formatInterval(172800, "en-AU")).toBe("2 days");

    const iso = "2026-12-13T09:00:00Z";
    expect(formatDateTime(iso, "en-AU")).toMatch(/2026/);
    expect(formatDateTime("invalid", "en-AU")).toBe("invalid");
    expect(formatDateTimeInZone(iso, "Australia/Sydney", "en-AU")).toMatch(/2026/);
    expect(formatRelative("2026-12-13T09:00:02Z", Date.parse(iso), "en-AU")).toBe("just now");
  });

  it("has non-empty trimmed strings for every key in en-AU", () => {
    for (const [key, value] of Object.entries(enAU)) {
      expect(value.length, `empty string for ${key}`).toBeGreaterThan(0);
      expect(value.trim(), `untrimmed value for ${key}`).toBe(value);
    }
  });

  it("verifies every catalogue key is referenced and no missing keys or raw toLocaleString exist", () => {
    const files = collectSourceFiles(SRC_ROOT);
    const allKeys = new Set<string>(Object.keys(enAU));
    const referencedKeys = new Set<string>();
    const missingKeys: string[] = [];
    const rawLocaleStringFiles: string[] = [];

    const directCallPattern = /\bt\(\s*["']([^"']+)["']/g;
    const pluralCallPattern = /\bplural\([^,]+,\s*["']([^"']+)["']\s*,\s*["']([^"']+)["']/g;
    const anyQuotedPattern = /["']([a-zA-Z0-9]+(?:\.[a-zA-Z0-9_]+)+)["']/g;

    for (const file of files) {
      const src = readFileSync(file, "utf8");
      const rel = relative(SRC_ROOT, file);

      if (src.includes(".toLocaleString(")) {
        rawLocaleStringFiles.push(rel);
      }

      for (const m of src.matchAll(directCallPattern)) {
        const key = m[1];
        if (!key) continue;
        if (!allKeys.has(key)) missingKeys.push(`${rel}: ${key}`);
        else referencedKeys.add(key);
      }

      for (const m of src.matchAll(pluralCallPattern)) {
        for (const key of [m[1], m[2]]) {
          if (!key) continue;
          if (!allKeys.has(key)) missingKeys.push(`${rel}: ${key}`);
          else referencedKeys.add(key);
        }
      }

      for (const m of src.matchAll(anyQuotedPattern)) {
        const candidate = m[1];
        if (candidate && allKeys.has(candidate)) {
          referencedKeys.add(candidate);
        }
      }
    }

    const unusedKeys = (Object.keys(enAU) as MessageKey[]).filter((k) => !referencedKeys.has(k));

    expect(missingKeys, "unknown i18n keys referenced in source").toEqual([]);
    expect(unusedKeys, "unused keys in en-AU catalogue").toEqual([]);
    expect(rawLocaleStringFiles, "files still calling .toLocaleString() directly").toEqual([]);
  });
});
