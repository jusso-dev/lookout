import { screen, within } from "@testing-library/react";
import { http, HttpResponse } from "msw";
import { db, seedDefault } from "../../test/db";
import { makeChange } from "../../test/fixtures";
import { server } from "../../test/server";
import { expectNoSeriousA11yViolations } from "../../test/axe";
import { renderApp } from "../../test/render";

const W1 = "11111111-1111-4111-8111-111111111111";
const W2 = "44444444-4444-4444-8444-444444444444";

describe("Watch detail", () => {
  it("shows settings, change history (unreviewed first) and recent errors", async () => {
    seedDefault();
    renderApp(`/watches/${W1}`);
    expect(
      await screen.findByRole("heading", { level: 1, name: "Example home page" }),
    ).toBeInTheDocument();
    const settings = screen.getByRole("region", { name: "Settings" });
    expect(within(settings).getByText("5 min")).toBeInTheDocument();
    expect(
      within(settings).getByRole("link", { name: /https:\/\/example\.com\// }),
    ).toHaveAttribute("target", "_blank");

    const history = await screen.findByRole("table", { name: "Change history" });
    const rows = within(history).getAllByRole("row").slice(1);
    expect(rows).toHaveLength(2);
    expect(rows[0]).toHaveTextContent("needs review");
    expect(rows[1]).toHaveTextContent("reviewed");

    const errors = screen.getByRole("region", { name: "Recent fetch errors" });
    expect(await within(errors).findByText("HTTP 503 Service Unavailable")).toBeInTheDocument();
    await expectNoSeriousA11yViolations();
  });

  it("shows a failing banner with the consecutive failure count", async () => {
    seedDefault();
    renderApp(`/watches/${W2}`);
    expect(await screen.findByText(/3 checks have failed in a row/)).toBeInTheDocument();
    expect(screen.getByText("connection refused")).toBeInTheDocument();
  });

  it("has empty states for no changes and no errors", async () => {
    seedDefault();
    db.changes = [];
    db.snapshots = [];
    renderApp(`/watches/${W1}`);
    expect(await screen.findByRole("heading", { name: "No changes yet" })).toBeInTheDocument();
    expect(await screen.findByText("No fetch errors in recent checks.")).toBeInTheDocument();
  });

  it("shows an error state for the change list with retry", async () => {
    seedDefault();
    server.use(
      http.get("*/api/v1/watches/:id/changes", () =>
        HttpResponse.json({ error: { code: "boom", message: "Changes failed" } }, { status: 500 }),
      ),
    );
    renderApp(`/watches/${W1}`);
    expect(await screen.findByText("Changes failed")).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Could not load changes" })).toBeInTheDocument();
  });

  it("loads older changes with the cursor", async () => {
    seedDefault();
    db.changes = Array.from({ length: 30 }, (_, i) =>
      makeChange({
        id: `00000000-0000-4000-8000-${String(i).padStart(12, "0")}`,
        created_at: new Date(Date.UTC(2026, 10, 1 + i)).toISOString(),
        reviewed_at: "2026-12-01T00:00:00Z",
      }),
    );
    const { user } = renderApp(`/watches/${W1}`);
    const table = await screen.findByRole("table", { name: "Change history" });
    expect(within(table).getAllByRole("row")).toHaveLength(26);
    await user.click(screen.getByRole("button", { name: "Load older changes" }));
    await vi.waitFor(() => {
      expect(
        within(screen.getByRole("table", { name: "Change history" })).getAllByRole("row"),
      ).toHaveLength(31);
    });
    expect(screen.queryByRole("button", { name: "Load older changes" })).toBeNull();
  });

  it("pauses optimistically and rolls back on error", async () => {
    seedDefault();
    let release: () => void = () => undefined;
    server.use(
      http.patch("*/api/v1/watches/:id", async () => {
        await new Promise<void>((r) => {
          release = r;
        });
        return HttpResponse.json({ error: { code: "x", message: "Nope" } }, { status: 500 });
      }),
    );
    const { user } = renderApp(`/watches/${W1}`);
    await screen.findByRole("heading", { level: 1, name: "Example home page" });
    await user.click(screen.getByRole("button", { name: "Pause" }));
    // Optimistic: status flips before the server answers.
    const settings = screen.getByRole("region", { name: "Settings" });
    expect(await within(settings).findByText("paused")).toBeInTheDocument();
    release();
    expect(await screen.findByText(/Could not pause the watch: Nope/)).toBeInTheDocument();
    expect(await within(settings).findByText("ok")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Pause" })).toBeInTheDocument();
  });

  it("pauses and resumes", async () => {
    seedDefault();
    const { user } = renderApp(`/watches/${W1}`);
    await screen.findByRole("heading", { level: 1, name: "Example home page" });
    await user.click(screen.getByRole("button", { name: "Pause" }));
    expect(await screen.findByRole("button", { name: "Resume" })).toBeInTheDocument();
    expect(db.watches[0]?.enabled).toBe(false);
    expect(screen.getByRole("button", { name: "Check now" })).toBeDisabled();
    await user.click(screen.getByRole("button", { name: "Resume" }));
    expect(await screen.findByRole("button", { name: "Pause" })).toBeInTheDocument();
    expect(db.watches[0]?.enabled).toBe(true);
  });

  it("queues a check now", async () => {
    seedDefault();
    const { user } = renderApp(`/watches/${W1}`);
    await screen.findByRole("heading", { level: 1, name: "Example home page" });
    await user.click(screen.getByRole("button", { name: "Check now" }));
    expect(await screen.findByText("Check queued.")).toBeInTheDocument();
    expect(db.checks).toEqual([W1]);
  });

  it("deletes after a confirmation naming the watch", async () => {
    seedDefault();
    const { user, router } = renderApp(`/watches/${W1}`);
    await screen.findByRole("heading", { level: 1, name: "Example home page" });
    await user.click(screen.getByRole("button", { name: "Delete" }));
    const dialog = screen.getByRole("alertdialog", { name: "Delete Example home page?" });
    expect(dialog).toHaveTextContent(/all of its history/);
    await expectNoSeriousA11yViolations();

    await user.click(within(dialog).getByRole("button", { name: "Cancel" }));
    expect(db.watches).toHaveLength(3);

    await user.click(screen.getByRole("button", { name: "Delete" }));
    await user.click(screen.getByRole("button", { name: "Delete watch" }));
    expect(await screen.findByRole("heading", { level: 1, name: "Watches" })).toBeInTheDocument();
    expect(router.state.location.pathname).toBe("/watches");
    expect(db.watches.find((w) => w.id === W1)).toBeUndefined();
    expect(screen.getByText("Deleted Example home page.")).toBeInTheDocument();
  });

  it("marks all loaded changes reviewed", async () => {
    seedDefault();
    db.changes.push(
      makeChange({
        id: "99999999-9999-4999-8999-999999999999",
        created_at: "2026-12-05T00:00:00Z",
      }),
    );
    const { user } = renderApp(`/watches/${W1}`);
    await user.click(await screen.findByRole("button", { name: "Mark all reviewed (2)" }));
    expect(await screen.findByText("Marked 2 changes reviewed.")).toBeInTheDocument();
    expect(db.changes.filter((c) => c.watch_id === W1).every((c) => c.reviewed_at)).toBe(true);
    await vi.waitFor(() => {
      expect(screen.queryByRole("button", { name: /Mark all reviewed/ })).toBeNull();
    });
  });

  it("shows selector warning banner with link to edit filters", async () => {
    seedDefault();
    db.watches[0] = { ...db.watches[0]!, selector_warning: true, include_empty_checks: 4 };
    renderApp(`/watches/${W1}`);
    expect(
      await screen.findByText(/Include selectors matched nothing for 4 checks in a row/),
    ).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Edit filters" })).toHaveAttribute(
      "href",
      `/watches/${W1}/edit?tab=filters`,
    );
  });

  it("shows degraded browser banner and visual settings when browser fallback occurred", async () => {
    seedDefault();
    db.watches[0] = {
      ...db.watches[0]!,
      render_mode: "browser",
      viewport_width: 1440,
      viewport_height: 900,
      wait_until: "networkidle",
      visual_threshold_pct: 2,
      mask_selectors: [".carousel"],
      last_render_fallback_reason: "browser sidecar disabled",
    };
    renderApp(`/watches/${W1}`);
    expect(await screen.findByText(/Browser unavailable, used plain fetch/)).toBeInTheDocument();
    expect(screen.getByText("browser sidecar disabled")).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Visual settings" })).toHaveAttribute(
      "href",
      `/watches/${W1}/edit?tab=visual`,
    );
    const settings = screen.getByRole("region", { name: "Settings" });
    expect(within(settings).getByText(/Browser \(1440×900/)).toBeInTheDocument();
    expect(within(settings).getByText(".carousel")).toBeInTheDocument();
    await expectNoSeriousA11yViolations();
  });

  it("sets and clears a trusted baseline from recent snapshots", async () => {
    seedDefault();
    const { user } = renderApp(`/watches/${W1}`);
    const snapshots = await screen.findByRole("region", { name: "Recent snapshots" });
    const setBtns = within(snapshots).getAllByRole("button", { name: "Set as trusted baseline" });
    await user.click(setBtns[0]!);
    expect(await screen.findByText("Snapshot set as trusted baseline.")).toBeInTheDocument();
    expect(await screen.findByText(/Trusted baseline active/)).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Clear baseline" }));
    expect(await screen.findByText("Trusted baseline cleared.")).toBeInTheDocument();
    expect(db.watches[0]?.baseline_snapshot_id).toBeNull();
  });

  it("toggles AI analysis, assigns tags, and displays retention & storage usage", async () => {
    seedDefault();
    const { user } = renderApp(`/watches/${W1}`);
    await screen.findByRole("heading", { level: 1, name: "Example home page" });

    // Retention & storage
    const ret = screen.getByRole("region", { name: "Retention & storage" });
    expect(await within(ret).findByText(/Keeps successful snapshots/)).toBeInTheDocument();
    expect(within(ret).getByText("Total stored")).toBeInTheDocument();

    // AI toggle
    const aiSwitch = screen.getByRole("switch", { name: /AI analysis for this watch/ });
    expect(aiSwitch).toHaveAttribute("aria-checked", "false");
    await user.click(aiSwitch);
    expect(await screen.findByText("AI analysis enabled for this watch.")).toBeInTheDocument();
    expect(db.watches[0]?.ai_enabled).toBe(true);

    // Tags picker
    const tagSec = screen.getByRole("region", { name: "Tags" });
    await user.click(within(tagSec).getByRole("checkbox", { name: "Staging" }));
    await user.click(within(tagSec).getByRole("button", { name: "Save tags" }));
    expect(await screen.findByText("Watch tags saved.")).toBeInTheDocument();
    expect(db.watchTags[W1]).toHaveLength(2);
    await expectNoSeriousA11yViolations();
  });
});
