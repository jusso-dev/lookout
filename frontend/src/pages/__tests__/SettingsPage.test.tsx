import { screen, within } from "@testing-library/react";
import { delay, http, HttpResponse } from "msw";
import { expectNoSeriousA11yViolations } from "../../test/axe";
import { db, seedDefault } from "../../test/db";
import { makeAiStatus } from "../../test/fixtures";
import { API } from "../../test/handlers";
import { renderApp } from "../../test/render";
import { server } from "../../test/server";

describe("Settings page (AI status, retention & prune)", () => {
  it("shows loading skeletons while fetching AI status and retention", async () => {
    server.use(
      http.get(`${API}/ai/status`, async () => {
        await delay("infinite");
        return HttpResponse.json({});
      }),
      http.get(`${API}/settings/retention`, async () => {
        await delay("infinite");
        return HttpResponse.json({});
      }),
    );
    renderApp("/settings");
    expect(await screen.findByText("Loading AI status")).toBeInTheDocument();
    expect(screen.getByText("Loading retention settings")).toBeInTheDocument();
  });

  it("shows AI status, budget exhausted warning, and docs link", async () => {
    db.aiStatus = makeAiStatus({
      calls_today: 200,
      budget_remaining: 0,
      budget_exhausted: true,
    });
    renderApp("/settings");
    const aiSec = await screen.findByRole("region", { name: "AI change analysis" });
    expect(await within(aiSec).findByText(/Daily AI call budget exhausted/)).toBeInTheDocument();
    expect(within(aiSec).getByText("200 / 200")).toBeInTheDocument();
    expect(within(aiSec).getByRole("link", { name: /AI data handling docs/ })).toHaveAttribute(
      "href",
      "https://github.com/jusso-dev/lookout/blob/main/docs/ai.md",
    );
    await expectNoSeriousA11yViolations();
  });

  it("edits global retention overrides, previews dry-run prune, and runs prune behind confirmation", async () => {
    seedDefault();
    const { user } = renderApp("/settings");
    const ret = await screen.findByRole("region", { name: "Retention & pruning" });
    expect(await within(ret).findByText(/No prune run recorded yet/)).toBeInTheDocument();

    const daysInput = within(ret).getByRole("textbox", { name: /Successful snapshots \(days\)/ });
    await user.type(daysInput, "45");
    expect(within(ret).getByText(/Keeps successful snapshots for 45 days/)).toBeInTheDocument();

    await user.click(within(ret).getByRole("button", { name: "Save retention settings" }));
    expect(await screen.findByText("Retention settings saved.")).toBeInTheDocument();
    expect(db.retentionOverrides.days).toBe(45);

    // Dry run prune
    await user.click(within(ret).getByRole("button", { name: "Preview prune (dry run)" }));
    expect(await within(ret).findByText("Dry run preview")).toBeInTheDocument();
    expect(within(ret).getByText(/Would remove 12 snapshots/)).toBeInTheDocument();

    // Real prune behind confirm dialog
    await user.click(within(ret).getByRole("button", { name: "Prune now" }));
    const dialog = screen.getByRole("alertdialog", { name: "Run prune now?" });
    await expectNoSeriousA11yViolations();
    await user.click(within(dialog).getByRole("button", { name: "Prune now" }));
    expect(await screen.findByText(/Prune complete: freed 512 KB/)).toBeInTheDocument();
    expect(await within(ret).findByText("Last prune run")).toBeInTheDocument();
  });

  it("shows error states when AI status or retention settings fail to load", async () => {
    server.use(
      http.get(`${API}/ai/status`, () =>
        HttpResponse.json({ error: { code: "boom", message: "AI check failed" } }, { status: 500 }),
      ),
      http.get(`${API}/settings/retention`, () =>
        HttpResponse.json(
          { error: { code: "boom", message: "Retention failed" } },
          { status: 500 },
        ),
      ),
    );
    renderApp("/settings");
    expect(await screen.findByText("Could not load AI status")).toBeInTheDocument();
    expect(await screen.findByText("Could not load retention settings")).toBeInTheDocument();
    await expectNoSeriousA11yViolations();
  });

  it("validates retention input client-side, opens Manage tags, and restricts viewers", async () => {
    seedDefault();
    const { user, unmount } = renderApp("/settings");
    const ret = await screen.findByRole("region", { name: "Retention & pruning" });
    const daysInput = await within(ret).findByRole("textbox", {
      name: /Successful snapshots \(days\)/,
    });
    await user.type(daysInput, "abc");
    await user.click(within(ret).getByRole("button", { name: "Save retention settings" }));
    expect(
      await within(ret).findByText(/Must be a whole number from 0 to 36,500/),
    ).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Manage tags" }));
    expect(screen.getByRole("dialog", { name: "Manage tags" })).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Done" }));
    unmount();

    db.session = { ...db.session, role: "viewer" };
    renderApp("/settings");
    await screen.findByRole("region", { name: "Retention & pruning" });
    expect(screen.queryByRole("button", { name: "Prune now" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Manage tags" })).toBeNull();
  });
});
