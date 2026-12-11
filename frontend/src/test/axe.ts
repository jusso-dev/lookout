import axe from "axe-core";
import { expect } from "vitest";

/**
 * Run axe on a container and fail on serious or critical violations.
 * Colour contrast is skipped because jsdom has no layout or computed
 * colours; token contrast is checked in theme/contrast.test.ts instead.
 */
export async function expectNoSeriousA11yViolations(container: Element = document.body) {
  const results = await axe.run(container, {
    rules: { "color-contrast": { enabled: false } },
    resultTypes: ["violations"],
  });
  const serious = results.violations.filter(
    (v) => v.impact === "serious" || v.impact === "critical",
  );
  const report = serious
    .map(
      (v) =>
        `${v.id} (${String(v.impact)}): ${v.help}\n  ${v.nodes.map((n) => n.target.join(" ")).join("\n  ")}`,
    )
    .join("\n");
  expect(serious, report).toHaveLength(0);
}
