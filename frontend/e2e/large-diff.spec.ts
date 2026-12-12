import { expect, test } from "@playwright/test";
import { C1, visit } from "./fixtures";

/*
 * #36: a 5,000-line diff stays smooth. Only a window of rows is in the DOM,
 * and scrolling through the whole diff keeps frames short. The trace is
 * kept on failure for inspection.
 */
test("a 5,000-line diff is windowed and scrolls smoothly", async ({ page }) => {
  await visit(page, `/changes/${C1}`, /Change/);
  await page.evaluate(() => {
    const lines = [];
    for (let i = 0; i < 5000; i++) {
      lines.push(i % 3 === 0 ? `-old line ${i}` : `+new line ${i} ${"x".repeat(i % 120)}`);
    }
    window.__lookoutMock!.db.changes[0]!.diff = `@@ -1,1667 +1,3333 @@\n${lines.join("\n")}\n`;
  });
  await page.reload();

  for (const mode of ["Inline", "Side by side"]) {
    await page.getByRole("radio", { name: mode }).check();
    const region = page.getByRole("region", { name: "Text diff" });
    await expect(region).toBeVisible();
    const rendered = await region.locator("tbody tr").count();
    expect(rendered, `${mode}: rows in the DOM`).toBeLessThan(300);

    const timing = await region.evaluate(async (el) => {
      const frames: number[] = [];
      let last = performance.now();
      const step = el.scrollHeight / 60;
      for (let i = 0; i < 60; i++) {
        el.scrollTop += step;
        await new Promise((r) => requestAnimationFrame(r));
        const now = performance.now();
        frames.push(now - last);
        last = now;
      }
      frames.sort((a, b) => a - b);
      return { p95: frames[Math.floor(frames.length * 0.95)] ?? 0, end: el.scrollTop };
    });
    // Generous bound for shared CI runners; jank shows up as hundreds of ms.
    expect(timing.p95, `${mode}: 95th percentile frame time (ms)`).toBeLessThan(100);
    await expect(region.getByText("new line 4999")).toBeVisible();
  }
});
