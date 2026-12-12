import { expect, test } from "@playwright/test";
import { expectAccessible, visit } from "./fixtures";

/*
 * Sign-in against the mock API: a signed-out visitor is sent to the login
 * page, signs in, lands where they were going, and every write after that
 * carries the session's CSRF token.
 */
test("sign in, return to the page and send CSRF on writes", async ({ page }) => {
  await visit(page, "/", "Review queue");
  await page.evaluate(() => {
    const m = window.__lookoutMock!;
    m.db.session = m.signedOut();
  });
  await page.goto("/channels");
  await expect(page.getByRole("heading", { level: 1, name: "Sign in to Lookout" })).toBeVisible();
  expect(new URL(page.url()).search).toBe("?next=%2Fchannels");
  await expectAccessible(page);

  await page.getByLabel("Email").fill("owner@example.com");
  await page.getByLabel("Password").fill("correct horse battery");
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Alert channels" })).toBeVisible();

  await page.goto("/watches/new");
  await expect(page.getByRole("heading", { level: 1, name: "Add watch" })).toBeVisible();
  await page.getByRole("textbox", { name: /URL/ }).fill("https://csrf.example.com/");
  await page.getByRole("button", { name: "Add watch" }).click();
  await expect(page.getByText(/Added/)).toBeVisible();
  const seen = await page.evaluate(() => window.__lookoutMock!.db.csrfSeen);
  expect(seen.length).toBeGreaterThan(0);
  expect(
    seen.every((t) => t === "csrf-test-token"),
    JSON.stringify(seen),
  ).toBe(true);
});

test("an expired session goes back to sign in", async ({ page }) => {
  await visit(page, "/watches", "Watches");
  await page.evaluate(() => {
    const m = window.__lookoutMock!;
    m.db.session = m.signedOut();
  });
  await page.getByRole("link", { name: "Account" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Sign in to Lookout" })).toBeVisible();
});
