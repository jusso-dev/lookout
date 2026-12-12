import { screen, within } from "@testing-library/react";
import { http, HttpResponse, delay } from "msw";
import { db, seedDefault } from "../../test/db";
import { makeWatch } from "../../test/fixtures";
import { server } from "../../test/server";
import { expectNoSeriousA11yViolations } from "../../test/axe";
import { renderApp } from "../../test/render";

describe("Watches list", () => {
  it("shows a loading skeleton first", async () => {
    server.use(
      http.get("*/api/v1/watches", async () => {
        await delay("infinite");
        return HttpResponse.json({});
      }),
    );
    renderApp("/watches");
    expect(await screen.findByRole("status", { name: "" })).toBeDefined();
    expect(await screen.findByText("Loading watches")).toBeInTheDocument();
  });

  it("shows the empty state with a call to action", async () => {
    renderApp("/watches");
    expect(await screen.findByRole("heading", { name: "No watches yet" })).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Add your first watch" })).toHaveAttribute(
      "href",
      "/watches/new",
    );
    await expectNoSeriousA11yViolations();
  });

  it("shows an error with request id and retries", async () => {
    let fail = true;
    server.use(
      http.get("*/api/v1/watches", () =>
        fail
          ? HttpResponse.json(
              { error: { code: "internal", message: "Database unavailable" } },
              { status: 500, headers: { "X-Request-Id": "req-500" } },
            )
          : HttpResponse.json({ items: [makeWatch()], total: 1 }),
      ),
    );
    const { user } = renderApp("/watches");
    const alert = (await screen.findByText("Database unavailable")).closest<HTMLElement>(
      '[role="alert"]',
    )!;
    expect(alert).toHaveTextContent("Database unavailable");
    expect(alert).toHaveTextContent("req-500");
    fail = false;
    await user.click(within(alert).getByRole("button", { name: "Try again" }));
    expect(await screen.findByRole("link", { name: "Example home page" })).toBeInTheDocument();
  });

  it("lists watches with status chips, unreviewed counts and keyboard-reachable links", async () => {
    seedDefault();
    const { user } = renderApp("/watches");
    const table = await screen.findByRole("table", { name: "Watches" });
    const rows = within(table).getAllByRole("row").slice(1);
    expect(rows).toHaveLength(3);

    const first = rows[0]!;
    expect(within(first).getByRole("link", { name: "Example home page" })).toHaveAttribute(
      "href",
      "/watches/11111111-1111-4111-8111-111111111111",
    );
    expect(first).toHaveTextContent("Status: ok");
    expect(first).toHaveTextContent("5 min");
    expect(await within(first).findByText("1")).toBeInTheDocument();
    expect(first).toHaveTextContent("1 unreviewed");

    expect(rows[1]).toHaveTextContent("Status: failing");
    expect(rows[2]).toHaveTextContent("Status: paused");
    expect(rows[2]).toHaveTextContent("Never");

    // Unnamed watches fall back to the URL as the link text.
    expect(
      within(rows[1]!).getByRole("link", { name: /status\.example\.org/ }),
    ).toBeInTheDocument();

    // Keyboard: links are in the tab order.
    const link = within(first).getByRole("link", { name: "Example home page" });
    link.focus();
    await user.keyboard("{Enter}");
    expect(
      await screen.findByRole("heading", { level: 1, name: "Example home page" }),
    ).toBeInTheDocument();
  });

  it("passes axe when populated", async () => {
    seedDefault();
    renderApp("/watches");
    await screen.findByRole("table", { name: "Watches" });
    await expectNoSeriousA11yViolations();
  });

  it("paginates with offset", async () => {
    db.watches = Array.from({ length: 60 }, (_, i) =>
      makeWatch({
        id: `00000000-0000-4000-8000-${String(i).padStart(12, "0")}`,
        name: `Watch ${i}`,
      }),
    );
    const { user } = renderApp("/watches");
    await screen.findByText("Page 1 of 2");
    await user.click(screen.getByRole("button", { name: "Next" }));
    expect(await screen.findByRole("link", { name: "Watch 55" })).toBeInTheDocument();
    expect(screen.getByText("Page 2 of 2")).toBeInTheDocument();
  });

  it("shows tag badges, selector warning badge, filters by tag, and manages tags", async () => {
    const { t1 } = seedDefault();
    db.watches[0] = { ...db.watches[0]!, selector_warning: true, include_empty_checks: 3 };
    const { user } = renderApp("/watches");
    const table = await screen.findByRole("table", { name: "Watches" });
    expect(within(table).getByText("Production")).toBeInTheDocument();
    expect(within(table).getByText("selector empty")).toBeInTheDocument();

    // Filter by tag
    await user.selectOptions(screen.getByRole("combobox", { name: "Filter by tag" }), t1.id);
    await vi.waitFor(() => {
      expect(
        within(screen.getByRole("table", { name: "Watches" })).getAllByRole("row"),
      ).toHaveLength(2);
    });

    // Manage tags CRUD
    await user.click(screen.getByRole("button", { name: "Manage tags" }));
    const dialog = screen.getByRole("dialog", { name: "Manage tags" });
    await user.type(within(dialog).getByRole("textbox", { name: "New tag name" }), "Critical");
    await user.click(within(dialog).getByRole("button", { name: "Colour red" }));
    await user.click(within(dialog).getByRole("button", { name: "Create tag" }));
    expect(await screen.findByText('Created tag "Critical".')).toBeInTheDocument();

    // Rename & recolour
    await user.click(within(dialog).getByRole("button", { name: "Edit Critical" }));
    const renameInput = within(dialog).getByRole("textbox", { name: "Tag name" });
    await user.clear(renameInput);
    await user.type(renameInput, "Tier 1");
    await user.click(within(dialog).getByRole("button", { name: "Save" }));
    expect(await screen.findByText('Saved tag "Tier 1".')).toBeInTheDocument();

    // Delete with confirmation noting watches keep running
    await user.click(within(dialog).getByRole("button", { name: "Delete Tier 1" }));
    const confirm = screen.getByRole("alertdialog", { name: 'Delete tag "Tier 1"?' });
    expect(confirm).toHaveTextContent(/watches keep running/i);
    await user.click(within(confirm).getByRole("button", { name: "Delete tag" }));
    expect(await screen.findByText('Deleted tag "Tier 1".')).toBeInTheDocument();
    await expectNoSeriousA11yViolations();
  });
});
