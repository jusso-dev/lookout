import { expect, test } from "@playwright/test";
import { C1, expectAccessible, visit } from "./fixtures";

/*
 * Golden path from Epic 2 against the mock API: add a watch, see a change
 * in history, read the diff, mark it reviewed, pause the watch, delete it.
 * The mock backend lives in the page, so each test starts from fresh data.
 */
test("add a watch, review a change, pause and delete", async ({ page }) => {
  await visit(page, "/watches/new", "Add watch");
  await page.getByRole("textbox", { name: /URL/ }).fill("https://shop.example.com/");
  await page.getByRole("textbox", { name: /Name/ }).fill("Shop");

  // Filter preview before saving.
  await page.getByRole("tab", { name: /^Filters/ }).click();
  await page.getByRole("button", { name: "Add ignore selector" }).click();
  await page.getByRole("textbox", { name: "Ignore selector 1" }).fill(".clock");
  const preview = page.getByRole("region", { name: "Filter preview" });
  await preview.getByRole("button", { name: "Preview filters" }).click();
  await expect(preview.getByLabel("Text the watch would compare")).toContainText("Example Domain");

  await page.getByRole("button", { name: "Add watch" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Shop" })).toBeVisible();
  await expect(page.getByText("Added Shop.")).toBeVisible();

  // The worker finds a change on the new watch (simulated in the mock db).
  const watchId = page.url().split("/").pop() ?? "";
  await page.evaluate((id) => {
    const m = window.__lookoutMock!;
    m.db.changes.unshift(
      m.makeChange({
        id: "eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee",
        watch_id: id,
        created_at: new Date().toISOString(),
      }),
    );
  }, watchId);
  await page.reload();
  const history = page.getByRole("region", { name: "Change history" });
  await expect(history.getByText("needs review")).toBeVisible();
  await history.getByRole("link").first().click();

  await expect(page.getByRole("heading", { level: 1, name: /Change/ })).toBeVisible();
  const diff = page.getByRole("region", { name: "Text diff" });
  await expect(diff).toContainText("Hacked by nobody");
  await expectAccessible(page);

  await page.getByRole("button", { name: "Mark reviewed" }).click();
  await expect(page.getByRole("button", { name: "Mark not reviewed" })).toBeVisible();

  await page.getByRole("link", { name: "Back to Shop" }).click();
  await page.getByRole("button", { name: "Pause" }).click();
  await expect(page.getByText("Watch paused.")).toBeVisible();
  await expect(page.getByRole("button", { name: "Resume" })).toBeVisible();

  await page.getByRole("button", { name: "Delete" }).click();
  const confirm = page.getByRole("alertdialog", { name: "Delete Shop?" });
  await expect(confirm.getByRole("button", { name: "Cancel" })).toBeFocused();
  await confirm.getByRole("button", { name: "Delete watch" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Watches" })).toBeVisible();
  await expect(page.getByText("Deleted Shop.")).toBeVisible();
});

test("change view: side by side, AI analysis, snapshots and alerts", async ({ page }) => {
  await visit(page, `/changes/${C1}`, /Change/);
  await page.evaluate(() => {
    const c = window.__lookoutMock!.db.changes[0]!;
    Object.assign(c, {
      ai_status: "done",
      ai_verdict: "likely_defacement",
      ai_confidence: 0.92,
      ai_summary: "The heading was replaced with a defacement message.",
      ai_reasons: ["Defacement phrase", "New third-party script"],
    });
  });
  await page.reload();

  const ai = page.getByRole("region", { name: /AI analysis/ });
  await expect(ai.getByText("AI-generated")).toBeVisible();
  await expect(ai.getByText("Likely defacement")).toBeVisible();
  await expect(ai.getByText("92% confidence")).toBeVisible();

  await page.getByRole("radio", { name: "Side by side" }).check();
  await expect(page.getByRole("columnheader", { name: "Old content" })).toBeAttached();
  await page.reload();
  await expect(page.getByRole("radio", { name: "Side by side" })).toBeChecked();

  await page.getByRole("button", { name: "Show snapshots" }).click();
  await page.getByRole("radio", { name: "Rendered (no scripts)" }).check();
  const frame = page.frameLocator("iframe.snapshot-frame");
  await expect(frame.getByRole("heading", { name: "Hacked by nobody" })).toBeVisible();
  // Nothing in the hostile snapshot ran, in the frame or the app.
  expect(await page.evaluate(() => (window as { __pwned?: number }).__pwned)).toBeUndefined();

  const alerts = page.getByRole("region", { name: "Alerts" });
  await expect(alerts.getByText("receiver returned HTTP 500")).toBeVisible();
  await expectAccessible(page);
});

test("channels: add, test and map to a watch", async ({ page }) => {
  await visit(page, "/channels", "Alert channels");
  await page.getByRole("button", { name: "Add channel" }).click();
  const dialog = page.getByRole("dialog", { name: "Add a webhook channel" });
  await dialog.getByRole("textbox", { name: /Webhook URL/ }).fill("https://hooks.example.org/x");
  await dialog.getByRole("button", { name: "Generate a secret" }).click();
  await expectAccessible(page);
  await dialog.getByRole("button", { name: "Add channel" }).click();
  await expect(page.getByText("Added Webhook to hooks.example.org.")).toBeVisible();

  await page
    .getByRole("button", { name: "Send test alert to Webhook to hooks.example.org" })
    .click();
  await expect(page.getByText("test sent")).toBeVisible();

  await page.getByRole("link", { name: "Watches" }).click();
  await page.getByRole("link", { name: "Example home page" }).click();
  const picker = page.getByRole("region", { name: "Alert channels" });
  await picker.getByRole("checkbox", { name: /^Webhook to hooks\.example\.org\b/ }).check();
  await picker.getByRole("button", { name: "Save channels" }).click();
  await expect(page.getByText("Alert channels saved.")).toBeVisible();
});
