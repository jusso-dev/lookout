import { readFileSync } from "node:fs";
import AxeBuilder from "@axe-core/playwright";
import { expect, test, type APIRequestContext, type Page } from "@playwright/test";

const ECHO_URL = (process.env.E2E_ECHO_URL ?? "http://127.0.0.1:8090").replace(/\/+$/, "");
const MAILPIT_URL = (process.env.E2E_MAILPIT_URL ?? "http://127.0.0.1:8025").replace(/\/+$/, "");
const FIXTURE_NAME = "golden";
const WATCH_URL = `http://webhook-echo:8080/fixture/${FIXTURE_NAME}`;
const WEBHOOK_URL = "http://webhook-echo:8080/golden-hook";
const WEBHOOK_NAME = "Golden webhook";
const EMAIL_RECIPIENT = "ops@example.test";
const EMAIL_NAME = "Golden email";
const WATCH_NAME = "Golden watch";

const PAGE_V1 = `<!doctype html>
<html lang="en">
  <head><title>Acme Status</title></head>
  <body>
    <main>
      <h1>Acme Status</h1>
      <p>All systems operational. Release 1.0 is live.</p>
    </main>
  </body>
</html>`;

const PAGE_V2 = `<!doctype html>
<html lang="en">
  <head><title>Acme Status</title></head>
  <body>
    <main>
      <h1>Acme Status</h1>
      <p>All systems operational. Scheduled maintenance window Sunday 02:00 UTC.</p>
    </main>
  </body>
</html>`;

const PAGE_V3_DEFACED = `<!doctype html>
<html lang="en">
  <head>
    <title>Hacked by Nobody</title>
    <script src="https://evil.example/x.js"></script>
  </head>
  <body>
    <main>
      <h1>Hacked by Nobody</h1>
      <p>Your site has been defaced.</p>
    </main>
  </body>
</html>`;

interface EchoRequest {
  method: string;
  path: string;
  headers: Record<string, string>;
  body: string;
}

interface MailpitList {
  total: number;
  messages: {
    ID: string;
    Subject: string;
    To: { Address: string }[];
  }[];
}

function readCredentials(): { email: string; password: string } {
  const email = process.env.E2E_EMAIL ?? "smoke@example.com";
  const fromEnv = process.env.E2E_PASSWORD?.trim();
  if (fromEnv) return { email, password: fromEnv };
  const pwFile = process.env.E2E_PASSWORD_FILE;
  if (pwFile) {
    const pw = readFileSync(pwFile, "utf8").trim();
    if (pw) return { email, password: pw };
  }
  return { email, password: "correct horse battery staple" };
}

async function expectAccessible(page: Page) {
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

async function putFixture(request: APIRequestContext, html: string) {
  const res = await request.put(`${ECHO_URL}/fixture/${FIXTURE_NAME}`, {
    headers: { "Content-Type": "text/html; charset=utf-8" },
    data: html,
  });
  expect(res.ok(), `PUT fixture failed: ${res.status()}`).toBe(true);
}

async function signInOrSetup(page: Page) {
  const { email, password } = readCredentials();
  const sessionRes = await page.request.get("/api/v1/auth/session");
  expect(sessionRes.ok()).toBe(true);
  const session = (await sessionRes.json()) as {
    authenticated: boolean;
    auth_mode: string;
    setup_required: boolean;
  };
  if (session.authenticated || session.auth_mode === "none") {
    await page.goto("/");
    await expect(page.getByRole("heading", { level: 1, name: "Review queue" })).toBeVisible();
    await expectAccessible(page);
    return;
  }
  if (session.setup_required) {
    await page.goto("/setup");
    await expect(page.getByRole("heading", { level: 1, name: "Set up Lookout" })).toBeVisible();
    await expectAccessible(page);
    await page.getByLabel("Email").fill(email);
    await page.getByLabel("Password", { exact: true }).fill(password);
    await page.getByLabel("Confirm password").fill(password);
    await page.getByRole("button", { name: "Create account" }).click();
    await expect(page.getByRole("heading", { level: 1, name: "Review queue" })).toBeVisible();
    await expectAccessible(page);
    return;
  }
  await page.goto("/login");
  await expect(page.getByRole("heading", { level: 1, name: "Sign in to Lookout" })).toBeVisible();
  await expectAccessible(page);
  await page.getByLabel("Email").fill(email);
  await page.getByLabel("Password").fill(password);
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Review queue" })).toBeVisible();
  await expectAccessible(page);
}

/*
 * Full-stack golden path against Docker Compose (#148):
 * sign in, create webhook + email channels, create a watch, establish baseline,
 * detect a clean change and review it, detect a critical defacement, verify
 * real alert delivery to webhook-echo AND Mailpit, verify offline /api/docs,
 * then pause and delete the watch and channels.
 */
test("full-stack golden path: clean change, defacement, webhook + email alerts, API docs", async ({
  page,
  request,
}) => {
  // Reset echo server and Mailpit before starting.
  const clearReqs = await request.delete(`${ECHO_URL}/requests`);
  expect(clearReqs.ok()).toBe(true);
  const clearMail = await request.delete(`${MAILPIT_URL}/api/v1/messages`);
  expect(clearMail.ok()).toBe(true);
  await putFixture(request, PAGE_V1);

  await signInOrSetup(page);

  // Create webhook and email alert channels via the UI.
  await page.getByRole("link", { name: "Channels" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Alert channels" })).toBeVisible();

  await page.getByRole("button", { name: "Add channel" }).click();
  let dialog = page.getByRole("dialog", { name: "Add an alert channel" });
  await dialog.getByRole("textbox", { name: /Webhook URL/ }).fill(WEBHOOK_URL);
  await dialog.getByRole("textbox", { name: /Name/ }).fill(WEBHOOK_NAME);
  await dialog.getByRole("button", { name: "Generate a secret" }).click();
  await dialog.getByRole("button", { name: "Add channel" }).click();
  await expect(page.getByText(`Added ${WEBHOOK_NAME}.`)).toBeVisible();

  await page.getByRole("button", { name: "Add channel" }).click();
  dialog = page.getByRole("dialog", { name: "Add an alert channel" });
  await dialog.getByRole("combobox", { name: /Channel type/ }).selectOption("email");
  await dialog.getByRole("textbox", { name: /Recipients/ }).fill(EMAIL_RECIPIENT);
  await dialog.getByRole("textbox", { name: /Name/ }).fill(EMAIL_NAME);
  await dialog.getByRole("button", { name: "Add channel" }).click();
  await expect(page.getByText(`Added ${EMAIL_NAME}.`)).toBeVisible();
  await expectAccessible(page);

  // Create a watch via the UI.
  await page.goto("/watches/new");
  await expect(page.getByRole("heading", { level: 1, name: "Add watch" })).toBeVisible();
  await page.getByRole("textbox", { name: /URL/ }).fill(WATCH_URL);
  await page.getByRole("textbox", { name: /Name/ }).fill(WATCH_NAME);
  await page.getByRole("button", { name: "Add watch" }).click();
  await expect(page.getByRole("heading", { level: 1, name: WATCH_NAME })).toBeVisible();
  const watchId = page.url().split("/").pop() ?? "";
  expect(watchId).toMatch(/^[0-9a-f-]{36}$/);

  // Attach both channels to the watch.
  const picker = page.getByRole("region", { name: "Alert channels" });
  await picker.getByRole("checkbox", { name: new RegExp(`^${WEBHOOK_NAME}\\b`) }).check();
  await picker.getByRole("checkbox", { name: new RegExp(`^${EMAIL_NAME}\\b`) }).check();
  await picker.getByRole("button", { name: "Save channels" }).click();
  await expect(page.getByText("Alert channels saved.")).toBeVisible();

  // Trigger baseline check and wait for the worker to store snapshot v1.
  await page.getByRole("button", { name: "Check now" }).click();
  await expect
    .poll(
      async () => {
        const res = await page.request.get(`/api/v1/watches/${watchId}/snapshots?limit=10`);
        if (!res.ok()) return 0;
        const body = (await res.json()) as {
          items: { status_code?: number | null; error?: string | null }[];
        };
        return body.items.filter((s) => s.status_code === 200 && !s.error).length;
      },
      { timeout: 30_000, intervals: [500, 1000] },
    )
    .toBeGreaterThanOrEqual(1);

  // Routine clean change (v2).
  await putFixture(request, PAGE_V2);
  await page.getByRole("button", { name: "Check now" }).click();
  await expect
    .poll(
      async () => {
        const res = await page.request.get(`/api/v1/watches/${watchId}/changes?limit=10`);
        if (!res.ok()) return 0;
        const body = (await res.json()) as { items: unknown[] };
        return body.items.length;
      },
      { timeout: 30_000, intervals: [500, 1000] },
    )
    .toBe(1);

  await page.reload();
  const history = page.getByRole("region", { name: "Change history" });
  await expect(history.getByText("needs review")).toBeVisible();
  await history.getByRole("link").first().click();

  await expect(page.getByRole("heading", { level: 1, name: /Change/ })).toBeVisible();
  const diff = page.getByRole("region", { name: "Text diff" });
  await expect(diff).toContainText("Scheduled maintenance window");
  await expectAccessible(page);

  await page.getByRole("button", { name: "Mark reviewed" }).click();
  await expect(page.getByRole("button", { name: "Mark not reviewed" })).toBeVisible();

  await page.getByRole("link", { name: `Back to ${WATCH_NAME}` }).click();
  await expect(page.getByRole("heading", { level: 1, name: WATCH_NAME })).toBeVisible();

  // Clear webhook + mailpit so we assert specifically on the critical defacement alert.
  await request.delete(`${ECHO_URL}/requests`);
  await request.delete(`${MAILPIT_URL}/api/v1/messages`);

  // Defacement (v3): changed title, defacement phrase, and new external script -> critical.
  await putFixture(request, PAGE_V3_DEFACED);
  await page.getByRole("button", { name: "Check now" }).click();
  await expect
    .poll(
      async () => {
        const res = await page.request.get(`/api/v1/watches/${watchId}/changes?limit=10`);
        if (!res.ok()) return 0;
        const body = (await res.json()) as { items: unknown[] };
        return body.items.length;
      },
      { timeout: 30_000, intervals: [500, 1000] },
    )
    .toBe(2);

  await page.reload();
  const updatedHistory = page.getByRole("region", { name: "Change history" });
  await expect(updatedHistory.getByText("critical")).toBeVisible();
  await updatedHistory.getByRole("link").first().click();

  await expect(page.getByRole("heading", { level: 1, name: /Change/ })).toBeVisible();
  await expect(page.getByText("Severity: critical")).toBeVisible();
  const signals = page.getByRole("region", { name: "Signals" });
  await expect(signals).toContainText("defacement_phrase");
  await expect(signals).toContainText("new_script_src");
  await expect(page.getByRole("region", { name: "Text diff" })).toContainText("Hacked by Nobody");
  await expectAccessible(page);

  // Verify the critical alert reached BOTH webhook-echo AND Mailpit.
  await expect
    .poll(
      async () => {
        const res = await request.get(`${ECHO_URL}/requests`);
        if (!res.ok()) return false;
        const reqs = (await res.json()) as EchoRequest[];
        return reqs.some((r) => {
          if (r.method !== "POST" || r.path !== "/golden-hook") return false;
          if (!r.headers["x-lookout-signature"]) return false;
          try {
            const payload = JSON.parse(r.body) as {
              severity?: string;
              watch_id?: string;
            };
            return payload.severity === "critical" && payload.watch_id === watchId;
          } catch {
            return false;
          }
        });
      },
      { timeout: 30_000, intervals: [500, 1000] },
    )
    .toBe(true);

  await expect
    .poll(
      async () => {
        const res = await request.get(`${MAILPIT_URL}/api/v1/messages`);
        if (!res.ok()) return false;
        const data = (await res.json()) as MailpitList;
        return data.messages.some(
          (m) =>
            m.To.some((addr) => addr.Address === EMAIL_RECIPIENT) &&
            m.Subject.includes("critical") &&
            m.Subject.includes(WATCH_NAME),
        );
      },
      { timeout: 30_000, intervals: [500, 1000] },
    )
    .toBe(true);

  // Visit offline /api/docs via the footer link and verify it renders cleanly.
  const docsErrors: string[] = [];
  const onConsole = (msg: { type: () => string; text: () => string }) => {
    if (msg.type() === "error") docsErrors.push(msg.text());
  };
  const onPageError = (err: Error) => {
    docsErrors.push(err.message);
  };
  page.on("console", onConsole);
  page.on("pageerror", onPageError);
  await page.getByRole("contentinfo").getByRole("link", { name: "API docs" }).click();
  await expect(page).toHaveURL(/\/api\/docs\/?$/);
  await expect(page.locator("#api-title")).toHaveText("Lookout API");
  await expect(page.locator("#endpoints-root")).toContainText("/api/v1/watches");
  expect(docsErrors).toEqual([]);
  page.off("console", onConsole);
  page.off("pageerror", onPageError);

  // Pause and delete the watch, then remove the two test channels.
  await page.goto(`/watches/${watchId}`);
  await expect(page.getByRole("heading", { level: 1, name: WATCH_NAME })).toBeVisible();
  await page.getByRole("button", { name: "Pause" }).click();
  await expect(page.getByText("Watch paused.")).toBeVisible();
  await expect(page.getByRole("button", { name: "Resume" })).toBeVisible();

  await page.getByRole("button", { name: "Delete" }).click();
  const confirmWatch = page.getByRole("alertdialog", { name: `Delete ${WATCH_NAME}?` });
  await confirmWatch.getByRole("button", { name: "Delete watch" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Watches" })).toBeVisible();
  await expect(page.getByText(`Deleted ${WATCH_NAME}.`)).toBeVisible();

  await page.getByRole("link", { name: "Channels" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Alert channels" })).toBeVisible();
  for (const name of [WEBHOOK_NAME, EMAIL_NAME]) {
    await page.getByRole("button", { name: `Delete ${name}` }).click();
    const confirmChan = page.getByRole("alertdialog", { name: `Delete ${name}?` });
    await confirmChan.getByRole("button", { name: "Delete channel" }).click();
    await expect(page.getByText(`Deleted ${name}.`)).toBeVisible();
  }
});
