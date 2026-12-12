import AxeBuilder from "@axe-core/playwright";
import { expect, type Page } from "@playwright/test";

export const W1 = "11111111-1111-4111-8111-111111111111";
export const C1 = "22222222-2222-4222-8222-222222222222";

/** Every route with data, as an operator sees it. */
export const ROUTES = [
  { path: "/", heading: "Review queue" },
  { path: "/watches", heading: "Watches" },
  { path: "/watches/new", heading: "Add watch" },
  { path: `/watches/${W1}`, heading: "Example home page" },
  { path: `/watches/${W1}/edit`, heading: /Edit/ },
  { path: `/changes/${C1}`, heading: /Change/ },
  { path: "/channels", heading: "Alert channels" },
  { path: "/storage", heading: "Storage" },
  { path: "/import-export", heading: "Import & export" },
  { path: "/settings", heading: "Settings" },
  { path: "/catalogue", heading: "Component catalogue" },
  { path: "/no-such-page", heading: "Page not found" },
] as const;

/** Load a route and wait for its level 1 heading (the mock API is ready by then). */
export async function visit(page: Page, path: string, heading: string | RegExp) {
  await page.goto(path);
  await expect(page.getByRole("heading", { level: 1, name: heading })).toBeVisible();
}

/** Fail on serious or critical WCAG 2.x A/AA violations, with a readable report. */
export async function expectAccessible(page: Page) {
  const results = await new AxeBuilder({ page })
    .withTags(["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"])
    .analyze();
  const serious = results.violations.filter(
    (v) => v.impact === "serious" || v.impact === "critical",
  );
  const report = serious
    .map((v) => `${v.id}: ${v.help}\n  ${v.nodes.map((n) => n.target.join(" ")).join("\n  ")}`)
    .join("\n");
  expect(serious, report).toEqual([]);
}

/** The page itself never scrolls sideways (scroll regions inside it may). */
export async function expectNoHorizontalScroll(page: Page) {
  const overflow = await page.evaluate(
    () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
  );
  expect(overflow, "page scrolls horizontally").toBeLessThanOrEqual(0);
}
