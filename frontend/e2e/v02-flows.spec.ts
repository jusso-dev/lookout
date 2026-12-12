import { expect, test } from "@playwright/test";
import { C1, W1, expectAccessible, visit } from "./fixtures";

test("v0.2 flows: tags, baseline, allowlist, schedule preview, retention, storage, and import wizard", async ({
  page,
}) => {
  // 1. Tags management and filtering on WatchesPage
  await visit(page, "/watches", "Watches");
  await page.getByRole("button", { name: "Manage tags" }).click();
  const tagDialog = page.getByRole("dialog", { name: "Manage tags" });
  await tagDialog.getByRole("textbox", { name: "New tag name" }).fill("E2E Tag");
  await tagDialog.getByRole("button", { name: "Colour violet" }).click();
  await tagDialog.getByRole("button", { name: "Create tag" }).click();
  await expect(page.getByText('Created tag "E2E Tag".')).toBeVisible();
  await tagDialog.getByRole("button", { name: "Done" }).click();

  // 2. Schedule preview on WatchForm
  await visit(page, `/watches/${W1}/edit`, /Edit/);
  await page.getByRole("tab", { name: /^Schedule/ }).click();
  await page.getByRole("combobox", { name: "Schedule type" }).selectOption("cron");
  await page.getByRole("textbox", { name: /Cron expression/ }).fill("0 9 * * 1-5");
  await page.getByRole("button", { name: "Preview next 5 runs" }).click();
  const schedPreview = page.getByRole("region", { name: "Schedule preview" });
  await expect(schedPreview.getByRole("listitem")).toHaveCount(5);
  await expectAccessible(page);

  // 3. Allow script host & set trusted baseline from ChangeDetailPage, then clear on WatchDetailPage
  await visit(page, `/changes/${C1}`, /Change/);
  await page.getByRole("button", { name: "Allow this host" }).click();
  await expect(
    page.getByText(/Added evil\.example to this watch's script allowlist/),
  ).toBeVisible();
  await page.getByRole("button", { name: "Set as trusted baseline" }).click();
  await expect(page.getByText("Snapshot set as trusted baseline.")).toBeVisible();

  await visit(page, `/watches/${W1}`, "Example home page");
  await expect(page.getByText("Trusted baseline active.")).toBeVisible();
  await page.getByRole("button", { name: "Clear baseline" }).click();
  await expect(page.getByText("Trusted baseline cleared.")).toBeVisible();

  // 4. Settings: AI status + Retention dry-run & prune + Storage
  await visit(page, "/settings", "Settings");
  await expect(page.getByRole("region", { name: "AI change analysis" })).toContainText("14 / 200");
  await page.getByRole("button", { name: "Preview prune (dry run)" }).click();
  await expect(page.getByText("Dry run preview")).toBeVisible();

  await visit(page, "/storage", "Storage");
  await expect(page.getByRole("region", { name: "Workspace totals" })).toContainText("8.3 MB");
  await expectAccessible(page);

  // 5. Import wizard (Bulk URLs dry run -> confirm -> results)
  await visit(page, "/import-export", "Import & export");
  const wizard = page.getByRole("region", { name: "Import wizard" });
  await wizard.getByRole("radio", { name: /Bulk URLs/ }).check();
  await wizard.getByRole("button", { name: "Continue" }).click();
  await wizard
    .getByRole("textbox", { name: /URLs \/ CSV \/ OPML content/ })
    .fill("https://bulk-e2e.example/");
  await wizard.getByRole("button", { name: "Preview import (dry run)" }).click();
  await expect(wizard.getByText("https://bulk-e2e.example/")).toBeVisible();
  await wizard.getByRole("button", { name: "Proceed to confirm" }).click();
  await wizard.getByRole("button", { name: "Run import" }).click();
  await expect(wizard.getByText("Import complete.")).toBeVisible();
  await expectAccessible(page);
});
