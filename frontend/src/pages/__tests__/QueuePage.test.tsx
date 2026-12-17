import { screen, within } from "@testing-library/react";
import { db, seedDefault } from "../../test/db";
import { expectNoSeriousA11yViolations } from "../../test/axe";
import { renderApp } from "../../test/render";

describe("Review queue", () => {
  it("lists unreviewed changes across watches by default", async () => {
    seedDefault();
    renderApp("/");
    const table = await screen.findByRole("table", { name: "Review queue" });
    const rows = within(table).getAllByRole("row").slice(1);
    expect(rows).toHaveLength(2);
    expect(rows[0]).toHaveTextContent("Example home page");
    expect(
      within(rows[1]!).getByRole("link", { name: /status\.example\.org/ }),
    ).toBeInTheDocument();
    await expectNoSeriousA11yViolations();
  });

  it("filters to reviewed and all", async () => {
    seedDefault();
    const { user, router } = renderApp("/");
    await screen.findByRole("table", { name: "Review queue" });
    await user.selectOptions(screen.getByRole("combobox", { name: "Show" }), "reviewed");
    await vi.waitFor(() => {
      expect(
        within(screen.getByRole("table", { name: "Review queue" })).getAllByRole("row"),
      ).toHaveLength(2);
    });
    expect(router.state.location.search).toBe("?show=reviewed");
    await user.selectOptions(screen.getByRole("combobox", { name: "Show" }), "all");
    await vi.waitFor(() => {
      expect(
        within(screen.getByRole("table", { name: "Review queue" })).getAllByRole("row"),
      ).toHaveLength(4);
    });
  });

  it("shows an empty state when nothing needs review", async () => {
    seedDefault();
    db.changes = db.changes.map((c) => ({ ...c, reviewed_at: "2026-12-11T00:00:00Z" }));
    renderApp("/");
    expect(await screen.findByRole("heading", { name: "Nothing to review" })).toBeInTheDocument();
  });

  it("exports change history as CSV from the review queue", async () => {
    seedDefault();
    const { user } = renderApp("/");
    await screen.findByRole("table", { name: "Review queue" });
    await user.click(screen.getByRole("button", { name: "Export CSV" }));
    expect(await screen.findByText(/Change history downloaded/)).toBeInTheDocument();
  });
});
