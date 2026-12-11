import { screen, within } from "@testing-library/react";
import { db, seedDefault } from "../../test/db";
import { makeChange } from "../../test/fixtures";
import { expectNoSeriousA11yViolations } from "../../test/axe";
import { renderApp } from "../../test/render";

const C1 = "22222222-2222-4222-8222-222222222222";

describe("Change detail", () => {
  it("renders signals, severity, snapshot timestamps and the diff", async () => {
    seedDefault();
    renderApp(`/changes/${C1}`);
    expect(await screen.findByRole("heading", { level: 1, name: /Change/ })).toBeInTheDocument();
    const header = screen.getByRole("heading", { level: 1 }).closest(".page-header")!;
    expect(header).toHaveTextContent("Severity: high");
    expect(header).toHaveTextContent("needs review");

    const signals = screen.getByRole("region", { name: "Signals" });
    const items = within(signals).getAllByRole("listitem");
    expect(items[0]).toHaveTextContent("defacement_phrase");
    expect(items[1]).toHaveTextContent("new_script_source");

    const diff = screen.getByRole("region", { name: "Text diff" });
    const table = within(diff).getByRole("table");
    expect(table).toHaveAccessibleName(/2 lines added, 1 lines removed/);
    const rows = within(table).getAllByRole("row").slice(1);
    // Hunk header + 5 lines
    expect(rows).toHaveLength(6);
    const cells = (i: number) =>
      within(rows[i]!)
        .getAllByRole("cell")
        .map((c) => c.textContent);
    expect(cells(2)).toEqual(["2", "", "Removed: -<h1>Welcome</h1>"]);
    expect(cells(3)).toEqual(["", "2", "Added: +<h1>Hacked by nobody</h1>"]);
    expect(rows[3]).toHaveClass("diff-add");
    await expectNoSeriousA11yViolations();
  });

  it("never injects diff content as HTML", async () => {
    seedDefault();
    db.changes[0] = makeChange({
      diff: '@@ -1 +1 @@\n-<b>ok</b>\n+<img src=x onerror="window.__pwned=1"><script>window.__pwned=1</script>\n',
    });
    renderApp(`/changes/${C1}`);
    const diff = await screen.findByRole("region", { name: "Text diff" });
    expect(diff.querySelector("img, script, b")).toBeNull();
    expect(diff).toHaveTextContent('<img src=x onerror="window.__pwned=1">');
    expect((window as unknown as { __pwned?: number }).__pwned).toBeUndefined();
  });

  it("keeps horizontal scroll inside a focusable diff region", async () => {
    seedDefault();
    renderApp(`/changes/${C1}`);
    const region = await screen.findByRole("region", { name: "Text diff" });
    expect(region).toHaveClass("diff-scroll");
    expect(region).toHaveAttribute("tabindex", "0");
  });

  it("collapses long unchanged context and expands on request", async () => {
    seedDefault();
    const ctx = Array.from({ length: 40 }, (_, i) => ` line ${i}`).join("\n");
    db.changes[0] = makeChange({ diff: `@@ -1,41 +1,41 @@\n${ctx}\n-old\n+new\n` });
    const { user } = renderApp(`/changes/${C1}`);
    const btn = await screen.findByRole("button", { name: "Show 37 unchanged lines" });
    expect(screen.queryByText("line 0")).toBeNull();
    await user.click(btn);
    expect(screen.getByText("line 0")).toBeInTheDocument();
  });

  it("shows an empty-diff state", async () => {
    seedDefault();
    db.changes[0] = makeChange({ diff: "" });
    renderApp(`/changes/${C1}`);
    expect(await screen.findByRole("heading", { name: "No line changes" })).toBeInTheDocument();
  });

  it("toggles reviewed state", async () => {
    seedDefault();
    const { user } = renderApp(`/changes/${C1}`);
    await user.click(await screen.findByRole("button", { name: "Mark reviewed" }));
    expect(await screen.findByRole("button", { name: "Mark not reviewed" })).toBeInTheDocument();
    expect(db.changes[0]?.reviewed_at).not.toBeNull();
    expect(screen.getByText("Marked as reviewed.")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Mark not reviewed" }));
    expect(await screen.findByRole("button", { name: "Mark reviewed" })).toBeInTheDocument();
    expect(db.changes[0]?.reviewed_at).toBeNull();
  });

  it("shows AI fields only when AI is enabled", async () => {
    seedDefault();
    db.changes[0] = makeChange({
      ai_summary: "Heading replaced with a defacement banner.",
      ai_verdict: "likely_defacement",
    });
    const off = renderApp(`/changes/${C1}`);
    await screen.findByRole("region", { name: "Signals" });
    expect(screen.queryByText(/defacement banner/)).toBeNull();
    off.unmount();

    renderApp(`/changes/${C1}`, { config: { aiEnabled: true } });
    expect(
      await screen.findByText("Heading replaced with a defacement banner."),
    ).toBeInTheDocument();
    expect(screen.getByText("likely_defacement")).toBeInTheDocument();
  });

  it("shows 404 for a missing change", async () => {
    renderApp("/changes/00000000-0000-4000-8000-000000000000");
    expect(
      await screen.findByRole("heading", { level: 1, name: "Page not found" }),
    ).toBeInTheDocument();
  });
});
