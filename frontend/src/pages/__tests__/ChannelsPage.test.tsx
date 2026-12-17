import { screen, within } from "@testing-library/react";
import { http, HttpResponse } from "msw";
import { db, seedDefault } from "../../test/db";
import { API } from "../../test/handlers";
import { server } from "../../test/server";
import { expectNoSeriousA11yViolations } from "../../test/axe";
import { renderApp } from "../../test/render";

const W1 = "11111111-1111-4111-8111-111111111111";

async function open() {
  const r = renderApp("/channels");
  await screen.findByRole("heading", { level: 1, name: "Alert channels" });
  return r;
}

describe("Channels page", () => {
  it("lists channels with severity, state and no secret values", async () => {
    seedDefault();
    await open();
    const table = await screen.findByRole("table", { name: "Alert channels" });
    const rows = within(table).getAllByRole("row").slice(1);
    expect(rows).toHaveLength(2);
    expect(rows[0]).toHaveTextContent("Ops webhook");
    expect(rows[0]).toHaveTextContent("every change");
    expect(rows[1]).toHaveTextContent("disabled");
    expect(rows[1]).toHaveTextContent("Severity: high");
    await expectNoSeriousA11yViolations();
  });

  it("has an empty state", async () => {
    await open();
    expect(await screen.findByRole("heading", { name: "No channels yet" })).toBeInTheDocument();
    await expectNoSeriousA11yViolations();
  });

  it("shows an error state with the API message when the secret key is missing", async () => {
    server.use(
      http.get(`${API}/channels`, () =>
        HttpResponse.json(
          {
            error: {
              code: "secret_key_missing",
              message: "LOOKOUT_SECRET_KEY is not set, so channel secrets cannot be stored or used",
            },
          },
          { status: 503, headers: { "X-Request-Id": "req-503" } },
        ),
      ),
    );
    await open();
    expect(
      await screen.findByRole("heading", { name: "Channel secrets cannot be stored" }),
    ).toBeInTheDocument();
    expect(screen.getByText(/LOOKOUT_SECRET_KEY is not set/)).toBeInTheDocument();
    expect(screen.getByText("req-503")).toBeInTheDocument();
  });

  it("adds a webhook with a generated secret that is never shown again", async () => {
    const { user } = await open();
    await user.click(screen.getByRole("button", { name: "Add channel" }));
    const dialog = await screen.findByRole("dialog", { name: "Add an alert channel" });
    await user.click(within(dialog).getByRole("button", { name: "Add channel" }));
    const summary = within(dialog).getByRole("heading", { name: "There is a problem" });
    expect(summary.parentElement).toHaveFocus();
    expect(within(dialog).getAllByText("Enter a signing secret").length).toBeGreaterThan(0);
    await expectNoSeriousA11yViolations();

    await user.type(
      within(dialog).getByRole("textbox", { name: /Webhook URL/ }),
      "https://hooks.example.com/new",
    );
    await user.click(within(dialog).getByRole("button", { name: "Generate a secret" }));
    const secret = within(dialog).getByLabelText<HTMLInputElement>(/Signing secret/);
    expect(secret.type).toBe("password");
    expect(secret.value).toMatch(/^[0-9a-f]{64}$/);
    await user.selectOptions(
      within(dialog).getByRole("combobox", { name: /Minimum severity/ }),
      "medium",
    );
    await user.click(within(dialog).getByRole("button", { name: "Add channel" }));

    expect(await screen.findByText("Added Webhook to hooks.example.com.")).toBeInTheDocument();
    expect(db.channels[0]).toMatchObject({ min_severity: "medium", secret_set: true });
    expect(db.secrets).toEqual([secret.value]);
    expect(document.body.textContent).not.toContain(secret.value);
  });

  it("maps server field errors onto the form", async () => {
    seedDefault();
    server.use(
      http.post(`${API}/channels`, () =>
        HttpResponse.json(
          {
            error: {
              code: "validation_failed",
              message: "1 field is invalid",
              details: { fields: { url: "address resolves to a private network" } },
            },
          },
          { status: 400 },
        ),
      ),
    );
    const { user } = await open();
    await user.click(screen.getByRole("button", { name: "Add channel" }));
    const dialog = await screen.findByRole("dialog");
    await user.type(
      within(dialog).getByRole("textbox", { name: /Webhook URL/ }),
      "http://10.0.0.1/",
    );
    await user.type(within(dialog).getByLabelText(/Signing secret/), "a".repeat(20));
    await user.click(within(dialog).getByRole("button", { name: "Add channel" }));
    const url = within(dialog).getByRole("textbox", { name: /Webhook URL/ });
    expect(
      await within(dialog).findAllByText("address resolves to a private network"),
    ).not.toHaveLength(0);
    expect(url).toHaveAttribute("aria-invalid", "true");
  });

  it("edits without touching the secret unless replaced", async () => {
    seedDefault();
    const { user } = await open();
    await user.click(await screen.findByRole("button", { name: "Edit Ops webhook" }));
    const dialog = await screen.findByRole("dialog", { name: "Edit Ops webhook" });
    expect(within(dialog).getByText("set")).toBeInTheDocument();
    expect(within(dialog).queryByLabelText(/signing secret/i, { selector: "input" })).toBeNull();
    await user.clear(within(dialog).getByRole("textbox", { name: /Name/ }));
    await user.type(within(dialog).getByRole("textbox", { name: /Name/ }), "Renamed");
    await user.click(within(dialog).getByRole("button", { name: "Save channel" }));
    expect(await screen.findByText("Saved Renamed.")).toBeInTheDocument();
    expect(db.secrets).toEqual([]);

    await user.click(screen.getByRole("button", { name: "Edit Renamed" }));
    const again = await screen.findByRole("dialog", { name: "Edit Renamed" });
    await user.click(within(again).getByRole("button", { name: "Replace secret" }));
    await user.type(within(again).getByLabelText(/New signing secret/), "b".repeat(24));
    await user.click(within(again).getByRole("button", { name: "Save channel" }));
    expect(await screen.findAllByText("Saved Renamed.")).toHaveLength(2);
    expect(db.secrets).toEqual(["b".repeat(24)]);
  });

  it("sends a test alert and shows success or the failure with its status code", async () => {
    seedDefault();
    db.channels[1]!.config = { url: "https://fail.example.com/" };
    const { user } = await open();
    await user.click(await screen.findByRole("button", { name: "Send test alert to Ops webhook" }));
    expect(await screen.findByText("test sent")).toBeInTheDocument();
    expect(screen.getByText("HTTP 204")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Send test alert to Paused webhook" }));
    expect(await screen.findByText("test failed")).toBeInTheDocument();
    expect(screen.getByText("receiver returned HTTP 500")).toBeInTheDocument();
  });

  it("adds an email channel with recipients and no secret", async () => {
    const { user } = await open();
    await user.click(screen.getByRole("button", { name: "Add channel" }));
    const dialog = await screen.findByRole("dialog", { name: "Add an alert channel" });
    await user.selectOptions(
      within(dialog).getByRole("combobox", { name: /Channel type/ }),
      "email",
    );
    await user.type(
      within(dialog).getByRole("textbox", { name: /Recipients/ }),
      "ops@example.test",
    );
    await user.click(within(dialog).getByRole("button", { name: "Add channel" }));
    expect(await screen.findByText("Added Email to ops@example.test.")).toBeInTheDocument();
    expect(db.channels[0]).toMatchObject({
      kind: "email",
      config: { to: ["ops@example.test"] },
      secret_set: false,
    });
    expect(screen.queryByText("no secret")).toBeNull();
    await expectNoSeriousA11yViolations();
  });

  it("adds Microsoft Teams and Discord channels with encrypted HTTPS webhook URLs", async () => {
    const { user } = await open();

    // Create Teams channel
    await user.click(screen.getByRole("button", { name: "Add channel" }));
    let dialog = await screen.findByRole("dialog", { name: "Add an alert channel" });
    await user.selectOptions(
      within(dialog).getByRole("combobox", { name: /Channel type/ }),
      "teams",
    );
    expect(within(dialog).queryByLabelText(/Signing secret/i)).toBeNull();
    await user.type(
      within(dialog).getByRole("textbox", { name: /Webhook URL/ }),
      "https://prod.logic.azure.com/workflows/abc",
    );
    await user.click(within(dialog).getByRole("button", { name: "Add channel" }));
    expect(await screen.findByText("Added Teams.")).toBeInTheDocument();
    expect(db.channels[0]).toMatchObject({
      kind: "teams",
      name: "Teams",
      config: { host: "prod.logic.azure.com" },
      secret_set: true,
    });

    // Create Discord channel
    await user.click(screen.getByRole("button", { name: "Add channel" }));
    dialog = await screen.findByRole("dialog", { name: "Add an alert channel" });
    await user.selectOptions(
      within(dialog).getByRole("combobox", { name: /Channel type/ }),
      "discord",
    );
    await user.type(
      within(dialog).getByRole("textbox", { name: /Webhook URL/ }),
      "https://discord.com/api/webhooks/123456/secret-token",
    );
    await user.type(within(dialog).getByRole("textbox", { name: /Name/ }), "SecOps Discord");
    await user.click(within(dialog).getByRole("button", { name: "Add channel" }));
    expect(await screen.findByText("Added SecOps Discord.")).toBeInTheDocument();
    expect(db.channels[1]).toMatchObject({
      kind: "discord",
      name: "SecOps Discord",
      config: { host: "discord.com" },
      secret_set: true,
    });
    expect(document.body.textContent).not.toContain("secret-token");

    // Edit Teams channel without exposing or replacing its webhook URL
    await user.click(screen.getByRole("button", { name: "Edit Teams" }));
    dialog = await screen.findByRole("dialog", { name: "Edit Teams" });
    expect(within(dialog).getByText("set")).toBeInTheDocument();
    expect(within(dialog).getByText("prod.logic.azure.com")).toBeInTheDocument();
    await user.click(within(dialog).getByRole("button", { name: "Replace webhook URL" }));
    await user.type(
      within(dialog).getByRole("textbox", { name: /New webhook URL/ }),
      "https://teams.example.com/workflows/rotated",
    );
    await user.click(within(dialog).getByRole("button", { name: "Save channel" }));
    expect(await screen.findByText("Saved Teams.")).toBeInTheDocument();
    expect(db.channels[0]?.config).toEqual({ host: "teams.example.com" });
    await expectNoSeriousA11yViolations();
  });

  it("deletes after confirmation", async () => {
    seedDefault();
    const { user } = await open();
    await user.click(await screen.findByRole("button", { name: "Delete Paused webhook" }));
    const dialog = await screen.findByRole("alertdialog", { name: "Delete Paused webhook?" });
    await user.click(within(dialog).getByRole("button", { name: "Delete channel" }));
    expect(await screen.findByText("Deleted Paused webhook.")).toBeInTheDocument();
    expect(db.channels).toHaveLength(1);
  });
});

describe("Watch channel picker", () => {
  it("shows mapped channels and saves a new selection", async () => {
    seedDefault();
    const { user } = renderApp(`/watches/${W1}`);
    const section = await screen.findByRole("region", { name: "Alert channels" });
    const ops = await within(section).findByRole("checkbox", { name: /Ops webhook/ });
    const paused = within(section).getByRole("checkbox", { name: /Paused webhook/ });
    expect(ops).toBeChecked();
    expect(paused).not.toBeChecked();
    const save = within(section).getByRole("button", { name: "Save channels" });
    expect(save).toBeDisabled();
    await user.click(paused);
    await user.click(save);
    expect(await screen.findByText("Alert channels saved.")).toBeInTheDocument();
    expect(db.watchChannels[W1]).toEqual([
      "aaaaaaa1-aaaa-4aaa-8aaa-aaaaaaaaaaa1",
      "aaaaaaa2-aaaa-4aaa-8aaa-aaaaaaaaaaa2",
    ]);
    await expectNoSeriousA11yViolations();
  });

  it("links to the channels page when there are none", async () => {
    seedDefault();
    db.channels = [];
    renderApp(`/watches/${W1}`);
    const section = await screen.findByRole("region", { name: "Alert channels" });
    expect(await within(section).findByRole("link", { name: "Add a channel" })).toBeInTheDocument();
  });
});
