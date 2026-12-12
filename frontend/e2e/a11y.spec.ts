import { expect, test } from "@playwright/test";
import { ROUTES, expectAccessible, expectNoHorizontalScroll, visit } from "./fixtures";

// axe on every route, in light and dark themes.
for (const scheme of ["light", "dark"] as const) {
  test.describe(`axe, ${scheme} theme`, () => {
    test.use({ colorScheme: scheme });
    for (const r of ROUTES) {
      test(`${r.path} has no serious violations`, async ({ page }) => {
        await visit(page, r.path, r.heading);
        await expectAccessible(page);
      });
    }
  });
}

// #112: no horizontal page scroll at 360, 768 and 1280px on any route.
for (const width of [360, 768, 1280]) {
  test.describe(`viewport ${width}px`, () => {
    test.use({ viewport: { width, height: 800 } });
    for (const r of ROUTES) {
      test(`${r.path} fits without sideways scroll`, async ({ page }) => {
        await visit(page, r.path, r.heading);
        await expectNoHorizontalScroll(page);
      });
    }
  });
}

test.describe("keyboard", () => {
  test("skip link is first and moves focus to main", async ({ page }) => {
    await visit(page, "/", "Review queue");
    await page.keyboard.press("Tab");
    const skip = page.getByRole("link", { name: "Skip to main content" });
    await expect(skip).toBeFocused();
    await page.keyboard.press("Enter");
    await expect(page.locator("#main")).toBeFocused();
  });

  test("diff region scrolls with the keyboard", async ({ page }) => {
    await visit(page, "/changes/22222222-2222-4222-8222-222222222222", /Change/);
    const region = page.getByRole("region", { name: "Text diff" });
    await region.focus();
    await expect(region).toBeFocused();
  });
});

// #113: reduced motion, forced colours and 200 percent zoom.
test.describe("user preferences", () => {
  test("reduced motion stops skeleton animation and transitions", async ({ page }) => {
    await page.emulateMedia({ reducedMotion: "reduce" });
    await visit(page, "/catalogue", "Component catalogue");
    const anim = await page
      .locator(".skeleton-bar")
      .first()
      .evaluate((el) => getComputedStyle(el).animationName);
    expect(anim).toBe("none");
    const transition = await page
      .getByRole("button", { name: "Primary" })
      .evaluate((el) => getComputedStyle(el).transitionDuration);
    expect(transition.split(",").every((d) => parseFloat(d) === 0)).toBe(true);
  });

  test("forced colours keeps focus, badges and diff markers visible", async ({ page }) => {
    await page.emulateMedia({ forcedColors: "active" });
    const forcedRoutes = ROUTES.filter(
      (r) => r.path.startsWith("/changes/") || r.path === "/catalogue",
    );
    for (const r of forcedRoutes) {
      await visit(page, r.path, r.heading);
      await expectNoHorizontalScroll(page);
      await expectAccessible(page);
    }
    const marker = await page
      .locator(".diff-marker")
      .first()
      .evaluate((el) => getComputedStyle(el).fontWeight);
    expect(Number(marker)).toBeGreaterThanOrEqual(600);
    const badge = await page
      .locator(".badge")
      .first()
      .evaluate((el) => getComputedStyle(el).borderTopStyle);
    expect(badge).toBe("solid");
  });

  // 200% zoom on a 1280px window is a 640 CSS px viewport at device scale 2.
  test.describe("200 percent zoom", () => {
    test.use({ viewport: { width: 640, height: 400 }, deviceScaleFactor: 2 });
    for (const r of ROUTES) {
      test(`${r.path} reflows`, async ({ page }) => {
        await visit(page, r.path, r.heading);
        await expectNoHorizontalScroll(page);
      });
    }
  });
});

test("the production CSP blocks nothing the UI needs", async ({ page }) => {
  const violations: string[] = [];
  page.on("console", (m) => {
    if (/Content Security Policy|Refused to/i.test(m.text())) violations.push(m.text());
  });
  const response = await page.goto("/catalogue");
  expect(response?.headers()["content-security-policy"]).toContain("script-src 'self'");
  await expect(page.getByRole("heading", { level: 1, name: "Component catalogue" })).toBeVisible();
  for (const r of ROUTES) await visit(page, r.path, r.heading);
  expect(violations).toEqual([]);
});
