import { screen, within } from "@testing-library/react";
import { delay, http, HttpResponse } from "msw";
import { expectNoSeriousA11yViolations } from "../../test/axe";
import { db, seedDefault } from "../../test/db";
import { API } from "../../test/handlers";
import { renderApp } from "../../test/render";
import { server } from "../../test/server";

describe("Storage page", () => {
  it("shows a loading skeleton first", async () => {
    server.use(
      http.get(`${API}/storage`, async () => {
        await delay("infinite");
        return HttpResponse.json({});
      }),
    );
    renderApp("/storage");
    expect(await screen.findByText("Loading storage usage")).toBeInTheDocument();
  });

  it("shows an empty state when there are no watches", async () => {
    renderApp("/storage");
    expect(
      await screen.findByRole("heading", { name: "No stored watch data yet" }),
    ).toBeInTheDocument();
    await expectNoSeriousA11yViolations();
  });

  it("shows totals, database size, and top watches with links", async () => {
    seedDefault();
    renderApp("/storage");
    expect(await screen.findByRole("heading", { level: 1, name: "Storage" })).toBeInTheDocument();
    const totals = await screen.findByRole("region", { name: "Workspace totals" });
    expect(within(totals).getByText("Database size on disk")).toBeInTheDocument();
    expect(within(totals).getByText("8.3 MB")).toBeInTheDocument();

    const table = screen.getByRole("table", { name: "Largest watches by storage" });
    expect(within(table).getByRole("link", { name: "Example home page" })).toHaveAttribute(
      "href",
      "/watches/11111111-1111-4111-8111-111111111111",
    );
    await expectNoSeriousA11yViolations();
  });

  it("hides database size for non-admins when null", async () => {
    seedDefault();
    db.databaseBytes = null;
    renderApp("/storage");
    await screen.findByRole("region", { name: "Workspace totals" });
    expect(screen.queryByText("Database size on disk")).toBeNull();
  });

  it("shows an error state with retry", async () => {
    server.use(
      http.get(`${API}/storage`, () =>
        HttpResponse.json(
          { error: { code: "internal", message: "Storage query failed" } },
          { status: 500 },
        ),
      ),
    );
    renderApp("/storage");
    expect(await screen.findByText("Could not load storage usage")).toBeInTheDocument();
    expect(screen.getByText("Storage query failed")).toBeInTheDocument();
    await expectNoSeriousA11yViolations();
  });
});
