import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { contrastRatio, parseTokens } from "./contrast";

// Vitest runs from frontend/; `?raw` CSS imports are stubbed when css is off.
const css = readFileSync(resolve(process.cwd(), "src/styles/tokens.css"), "utf8");
const tokens = parseTokens(css);

/**
 * Every foreground/background pair the UI actually uses, with its WCAG AA
 * target: 4.5 for text, 3 for UI components and focus indicators.
 */
const PAIRS: [fg: string, bg: string, min: number][] = [
  ["color-text", "color-bg", 4.5],
  ["color-text", "color-surface", 4.5],
  ["color-text", "color-surface-2", 4.5],
  ["color-text-muted", "color-bg", 4.5],
  ["color-text-muted", "color-surface", 4.5],
  ["color-accent", "color-bg", 4.5],
  ["color-accent", "color-surface", 4.5],
  ["color-on-accent", "color-accent", 4.5],
  ["color-on-accent", "color-accent-hover", 4.5],
  ["color-accent-hover", "color-bg", 4.5],
  ["color-on-danger", "color-danger", 4.5],
  ["color-danger", "color-bg", 4.5],
  ["color-danger", "color-danger-bg", 4.5],
  ["color-success", "color-success-bg", 4.5],
  ["color-success", "color-bg", 4.5],
  ["color-warning", "color-warning-bg", 4.5],
  ["color-warning", "color-bg", 4.5],
  ["color-info", "color-info-bg", 4.5],
  ["color-text", "color-danger-bg", 4.5],
  ["color-text", "color-warning-bg", 4.5],
  ["color-diff-add-text", "color-diff-add-bg", 4.5],
  ["color-diff-del-text", "color-diff-del-bg", 4.5],
  ["color-text-muted", "color-diff-hunk-bg", 4.5],
  ["color-focus", "color-bg", 3],
  ["color-focus", "color-surface", 3],
  ["color-border-strong", "color-bg", 3],
];

describe("token contrast", () => {
  it("parses every colour token", () => {
    expect(tokens.size).toBeGreaterThan(20);
  });

  for (const theme of ["light", "dark"] as const) {
    it.each(PAIRS)(`${theme}: %s on %s >= %d:1`, (fg, bg, min) => {
      const f = tokens.get(fg);
      const b = tokens.get(bg);
      if (!f || !b) throw new Error(`missing token ${fg} or ${bg}`);
      expect(contrastRatio(f[theme], b[theme])).toBeGreaterThanOrEqual(min);
    });
  }
});
