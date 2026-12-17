import { screen, within } from "@testing-library/react";
import { http, HttpResponse } from "msw";
import { db, HOSTILE_BODY, seedDefault } from "../../test/db";
import { API } from "../../test/handlers";
import { server } from "../../test/server";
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
    expect(items[0]).toHaveTextContent("vs previous");
    expect(items[1]).toHaveTextContent("new_script_src");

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
    expect(screen.getByText("Likely defacement")).toBeInTheDocument();
  });

  it("shows 404 for a missing change", async () => {
    renderApp("/changes/00000000-0000-4000-8000-000000000000");
    expect(
      await screen.findByRole("heading", { level: 1, name: "Page not found" }),
    ).toBeInTheDocument();
  });

  describe("side-by-side and large diffs", () => {
    it("switches to side by side and remembers it per browser", async () => {
      seedDefault();
      const { user, unmount } = renderApp(`/changes/${C1}`);
      await user.click(await screen.findByRole("radio", { name: "Side by side" }));
      const table = within(screen.getByRole("region", { name: "Text diff" })).getByRole("table");
      expect(within(table).getByRole("columnheader", { name: "Old content" })).toBeInTheDocument();
      // The removed and added heading share a row: old on the left, new on the right.
      const pair = within(table)
        .getAllByRole("row")
        .find((r) => r.textContent.includes("Welcome"))!;
      expect(pair).toHaveTextContent("Removed: -<h1>Welcome</h1>");
      expect(pair).toHaveTextContent("Added: +<h1>Hacked by nobody</h1>");
      expect(window.localStorage.getItem("lookout.diffMode")).toBe("split");
      await expectNoSeriousA11yViolations();
      unmount();

      renderApp(`/changes/${C1}`);
      expect(await screen.findByRole("radio", { name: "Side by side" })).toBeChecked();
      await user.click(screen.getByRole("radio", { name: "Inline" }));
      expect(window.localStorage.getItem("lookout.diffMode")).toBeNull();
    });

    // Windowing logic only: jsdom is slow at drawing thousands of rows, so
    // the 5,000-line smoothness check lives in e2e/large-diff.spec.ts.
    it("windows a long diff instead of drawing every row", async () => {
      seedDefault();
      const n = 1500;
      const lines = Array.from({ length: n }, (_, i) => `+added line ${i}`).join("\n");
      db.changes[0] = makeChange({ diff: `@@ -0,0 +1,${n} @@\n${lines}\n` });
      const { user } = renderApp(`/changes/${C1}`);
      const region = await screen.findByRole("region", { name: "Text diff" });
      const table = within(region).getByRole("table");
      expect(table).toHaveAttribute("aria-rowcount", String(n + 2));
      expect(table.querySelectorAll("tbody tr").length).toBeLessThan(200);
      expect(screen.getByText("added line 0")).toBeInTheDocument();
      expect(screen.queryByText(`added line ${n - 1}`)).toBeNull();
      await user.click(screen.getByRole("button", { name: "Draw every line" }));
      expect(table.querySelectorAll("tbody tr.diff-line")).toHaveLength(n);
      expect(table.querySelector("tbody tr:last-child")).toHaveTextContent(`added line ${n - 1}`);
    });
  });

  describe("AI analysis", () => {
    it("shows verdict as text with confidence, reasons and an AI-generated label", async () => {
      seedDefault();
      db.changes[0] = makeChange({
        ai_status: "done",
        ai_verdict: "benign_churn",
        ai_confidence: 0.734,
        ai_summary: "Only the date in the footer changed.",
        ai_reasons: ["Footer timestamp", "<b>not bold</b>"],
      });
      renderApp(`/changes/${C1}`, { config: { aiEnabled: true } });
      const panel = await screen.findByRole("region", { name: /AI analysis/ });
      expect(within(panel).getByText("AI-generated")).toBeInTheDocument();
      expect(within(panel).getByText("Benign churn")).toBeInTheDocument();
      expect(within(panel).getByText("73% confidence")).toBeInTheDocument();
      expect(within(panel).getByText("<b>not bold</b>")).toBeInTheDocument();
      expect(panel.querySelector("b")).toBeNull();
      // Heuristic severity is untouched by a benign verdict.
      expect(screen.getByRole("heading", { level: 1 }).closest(".page-header")).toHaveTextContent(
        "Severity: high",
      );
      await expectNoSeriousA11yViolations();
    });

    it.each([
      ["pending", /Analysing this change/],
      ["failed", /The AI provider failed/],
      ["budget_exhausted", /daily AI budget is used up/],
      ["skipped", /AI analysis is off for this watch/],
    ])("shows the %s state", async (status, text) => {
      seedDefault();
      db.changes[0] = makeChange({ ai_status: status, ai_error: "timeout after 30s" });
      renderApp(`/changes/${C1}`, { config: { aiEnabled: true } });
      expect(await screen.findByText(text)).toBeInTheDocument();
    });

    it("re-runs analysis after a failure", async () => {
      seedDefault();
      db.changes[0] = makeChange({ ai_status: "failed", ai_error: "HTTP 500 from provider" });
      const { user } = renderApp(`/changes/${C1}`, { config: { aiEnabled: true } });
      expect(await screen.findByText("HTTP 500 from provider")).toBeInTheDocument();
      await user.click(screen.getByRole("button", { name: "Try again" }));
      expect(await screen.findByText(/Analysing this change/)).toBeInTheDocument();
    });

    it("explains how to turn AI on when it is off", async () => {
      seedDefault();
      renderApp(`/changes/${C1}`);
      expect(await screen.findByText(/AI analysis is off for this instance/)).toBeInTheDocument();
      expect(screen.queryByRole("region", { name: /Suggested ignore selectors/ })).toBeNull();
    });

    it("suggests validated ignore selectors and accepts or dismisses them onto the watch", async () => {
      seedDefault();
      db.watches[0] = { ...db.watches[0]!, ai_enabled: true };
      const { user } = renderApp(`/changes/${C1}`, { config: { aiEnabled: true } });
      const section = await screen.findByRole("region", { name: /Suggested ignore selectors/ });
      await user.click(
        await within(section).findByRole("button", { name: "Suggest ignore selectors" }),
      );

      expect(await within(section).findByText(".live-clock")).toBeInTheDocument();
      expect(within(section).getByText(/Updated 10:05 UTC/)).toBeInTheDocument();
      expect(
        within(section).getByText(/1 invalid or overly broad suggestion was dropped/),
      ).toBeInTheDocument();
      await expectNoSeriousA11yViolations();

      // Dismiss second suggestion
      await user.click(
        within(section).getByRole("button", {
          name: "Dismiss selector [data-testid='promo-banner']",
        }),
      );
      expect(within(section).queryByText("[data-testid='promo-banner']")).toBeNull();

      // Accept first suggestion -> adds to watch ignore_selectors
      await user.click(
        within(section).getByRole("button", { name: "Accept selector .live-clock" }),
      );
      expect(
        await screen.findByText(
          /Added ignore selector \.live-clock\. It applies from the next check/,
        ),
      ).toBeInTheDocument();
      expect(db.watches[0].ignore_selectors).toEqual([".live-clock"]);
      expect(await within(section).findByText("Added")).toBeInTheDocument();
    });

    it("shows budget exhausted and error states for selector suggestions", async () => {
      seedDefault();
      db.watches[0] = { ...db.watches[0]!, ai_enabled: true };
      server.use(
        http.post(`${API}/watches/:id/selector-suggestions`, () =>
          HttpResponse.json(
            {
              error: {
                code: "ai_budget_exhausted",
                message: "daily AI call budget reached",
              },
            },
            { status: 429 },
          ),
        ),
      );
      const { user } = renderApp(`/changes/${C1}`, { config: { aiEnabled: true } });
      const section = await screen.findByRole("region", { name: /Suggested ignore selectors/ });
      await user.click(
        await within(section).findByRole("button", { name: "Suggest ignore selectors" }),
      );
      expect(await within(section).findByText(/daily AI budget is used up/)).toBeInTheDocument();
    });
  });

  describe("snapshot preview", () => {
    it("shows hostile snapshot text as text and sandboxes the rendered view", async () => {
      seedDefault();
      const { user } = renderApp(`/changes/${C1}`);
      await user.click(await screen.findByRole("button", { name: "Show snapshots" }));
      const pre = await screen.findByLabelText("Snapshot after the change");
      expect(pre.tagName).toBe("PRE");
      expect(pre.textContent).toBe(HOSTILE_BODY);
      expect(document.querySelector("main script, main form, main img")).toBeNull();

      await user.click(screen.getByRole("radio", { name: "Rendered (no scripts)" }));
      const frame = await screen.findByTitle("Snapshot after the change, rendered without scripts");
      expect(frame).toHaveAttribute("sandbox", "");
      const doc = frame.getAttribute("srcdoc") ?? "";
      expect(doc.startsWith('<!doctype html><meta http-equiv="Content-Security-Policy"')).toBe(
        true,
      );
      expect(doc).toContain("default-src 'none'");
      expect((window as unknown as { __pwned?: number }).__pwned).toBeUndefined();

      await user.click(screen.getByRole("tab", { name: /Before/ }));
      await user.click(screen.getByRole("radio", { name: "Text" }));
      expect(await screen.findByLabelText("Snapshot before the change")).toHaveTextContent(
        "<h1>Welcome</h1>",
      );
      await expectNoSeriousA11yViolations();
    });

    it("shows an error with a retry when the body cannot load", async () => {
      seedDefault();
      server.use(
        http.get(`${API}/snapshots/:id/body`, () =>
          HttpResponse.json(
            { error: { code: "not_found", message: "snapshot not found" } },
            { status: 404 },
          ),
        ),
      );
      const { user } = renderApp(`/changes/${C1}`);
      await user.click(await screen.findByRole("button", { name: "Show snapshots" }));
      expect(await screen.findByText("Could not load the snapshot")).toBeInTheDocument();
      expect(screen.getByRole("button", { name: "Try again" })).toBeInTheDocument();
    });
  });

  describe("alert deliveries", () => {
    it("lists attempts, status and the last error", async () => {
      seedDefault();
      renderApp(`/changes/${C1}`);
      const section = await screen.findByRole("region", { name: "Alerts" });
      await within(section).findByText("Ops webhook");
      expect(within(section).getByText("Paused webhook")).toBeInTheDocument();
      expect(within(section).getByText("receiver returned HTTP 500")).toBeInTheDocument();
      expect(within(section).getByText("gave up")).toBeInTheDocument();
      expect(within(section).getByText("6")).toBeInTheDocument();
      await expectNoSeriousA11yViolations();
    });

    it("says when no alerts were sent", async () => {
      seedDefault();
      db.deliveries = [];
      renderApp(`/changes/${C1}`);
      expect(await screen.findByText(/No alerts for this change/)).toBeInTheDocument();
    });
  });

  describe("ignore a region", () => {
    it("adds an ignore selector to the watch after previewing it", async () => {
      seedDefault();
      db.changes[0] = makeChange({
        diff: '@@ -1 +1 @@\n-<span class="clock">10:00</span>\n+<span class="clock">10:05</span>\n',
      });
      const { user } = renderApp(`/changes/${C1}`);
      await user.click(await screen.findByRole("button", { name: "Ignore a region" }));
      const dialog = await screen.findByRole("dialog", { name: "Ignore a region on this page" });
      const input = await within(dialog).findByRole("textbox", { name: /CSS selector/ });
      expect(input).toHaveValue(".clock");
      await user.click(within(dialog).getByRole("button", { name: "Preview with this selector" }));
      expect(await within(dialog).findByText(/characters compared/)).toBeInTheDocument();
      await expectNoSeriousA11yViolations();
      await user.click(within(dialog).getByRole("button", { name: "Add ignore selector" }));
      expect(await screen.findByText(/It applies from the next check/)).toBeInTheDocument();
      expect(db.watches[0]?.ignore_selectors).toEqual([".clock"]);
    });

    it("shows the server's validation error next to the field", async () => {
      seedDefault();
      const { user } = renderApp(`/changes/${C1}`);
      await user.click(await screen.findByRole("button", { name: "Ignore a region" }));
      const dialog = await screen.findByRole("dialog");
      const input = await within(dialog).findByRole("textbox", { name: /CSS selector/ });
      await user.clear(input);
      await user.click(within(dialog).getByRole("button", { name: "Add ignore selector" }));
      expect(await within(dialog).findByText("Enter a CSS selector")).toBeInTheDocument();
      await user.type(input, "div:has(p)");
      await user.click(within(dialog).getByRole("button", { name: "Add ignore selector" }));
      expect(await within(dialog).findByText(/:has\(\) is too slow/)).toBeInTheDocument();
      expect(db.watches[0]?.ignore_selectors).toEqual([]);
    });
  });

  describe("trusted baseline, signal comparison, and allow this host", () => {
    it("displays vs baseline comparison label and lets operators allow script hosts", async () => {
      seedDefault();
      db.changes[0] = makeChange({
        signals: [
          {
            rule_id: "new_script_src",
            severity: "high",
            message: "New script from cdn.evil.example (https://cdn.evil.example/a.js)",
            details: { hosts: ["cdn.evil.example"], urls: ["https://cdn.evil.example/a.js"] },
            compared_to: "baseline",
          },
        ],
      });
      const { user } = renderApp(`/changes/${C1}`);
      const signals = await screen.findByRole("region", { name: "Signals" });
      expect(within(signals).getByText("vs baseline")).toBeInTheDocument();
      const allowBtn = await within(signals).findByRole("button", { name: "Allow this host" });
      await user.click(allowBtn);
      expect(
        await screen.findByText(/Added cdn\.evil\.example to this watch's script allowlist/),
      ).toBeInTheDocument();
      expect(db.watches[0]?.script_allowlist).toEqual(["cdn.evil.example"]);
      expect(
        await within(signals).findByRole("button", { name: "Allowed (cdn.evil.example)" }),
      ).toBeDisabled();
    });

    it("hides allow-host and set-baseline buttons for viewers", async () => {
      seedDefault();
      db.session = { ...db.session, role: "viewer" };
      renderApp(`/changes/${C1}`);
      await screen.findByRole("region", { name: "Signals" });
      expect(screen.queryByRole("button", { name: /Allow/ })).toBeNull();
      expect(screen.queryByRole("button", { name: /Set as trusted baseline/ })).toBeNull();
    });

    it("sets the change's to_snapshot_id as trusted baseline", async () => {
      seedDefault();
      const { user } = renderApp(`/changes/${C1}`);
      const btn = await screen.findByRole("button", { name: "Set as trusted baseline" });
      await user.click(btn);
      expect(await screen.findByText("Snapshot set as trusted baseline.")).toBeInTheDocument();
      expect(db.watches[0]?.baseline_snapshot_id).toBe("99999999-9999-4999-8999-999999999992");
      expect(await screen.findByRole("button", { name: "Trusted baseline" })).toBeDisabled();
    });
  });

  describe("visual comparison", () => {
    it("renders visual comparison alongside text diff when screenshots are present", async () => {
      seedDefault();
      db.changes[0] = makeChange({
        watch_render_mode: "browser",
        to_render_mode: "browser",
        from_has_screenshot: true,
        to_has_screenshot: true,
        has_visual_diff: true,
        visual_change_pct: 8.4,
      });
      renderApp(`/changes/${C1}`);
      const visual = await screen.findByRole("region", { name: "Visual comparison" });
      expect(within(visual).getByText("8.40% visual change")).toBeInTheDocument();
      expect(
        within(visual).getByRole("slider", { name: "Before and after comparison slider" }),
      ).toBeInTheDocument();
      expect(screen.getByRole("region", { name: "Text diff" })).toBeInTheDocument();
      await expectNoSeriousA11yViolations();
    });
  });
});
