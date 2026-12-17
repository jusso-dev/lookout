import { screen, within } from "@testing-library/react";
import { http, HttpResponse, delay } from "msw";
import { db, seedDefault } from "../../test/db";
import { server } from "../../test/server";
import { expectNoSeriousA11yViolations } from "../../test/axe";
import { renderApp } from "../../test/render";

async function openNew() {
  const r = renderApp("/watches/new");
  await screen.findByRole("heading", { level: 1, name: "Add watch" });
  return r;
}

describe("Add watch form", () => {
  it("passes axe across tabs", async () => {
    const { user } = await openNew();
    await expectNoSeriousA11yViolations();
    for (const tab of [
      /^Filters/,
      /^Visual/,
      /^Schedule/,
      /^Request/,
      /^Triggers/,
      /^Defacement/,
    ]) {
      await user.click(screen.getByRole("tab", { name: tab }));
      await expectNoSeriousA11yViolations();
    }
  });

  it("shows inline errors and a focused summary that jumps across tabs", async () => {
    const { user } = await openNew();
    await user.type(screen.getByRole("textbox", { name: /URL/ }), "ftp://example.com");
    await user.click(screen.getByRole("tab", { name: /^Schedule/ }));
    await user.selectOptions(screen.getByRole("combobox", { name: /Check interval/ }), "custom");
    await user.type(screen.getByRole("textbox", { name: "Custom interval" }), "30");
    await user.selectOptions(screen.getByRole("combobox", { name: "Unit" }), "seconds");
    await user.click(screen.getByRole("button", { name: "Add watch" }));

    const summary = screen.getByRole("heading", { name: "There is a problem" }).parentElement!;
    expect(summary).toHaveFocus();
    const links = within(summary).getAllByRole("link");
    expect(links.map((l) => l.textContent)).toEqual([
      "URL must start with https:// or http://",
      "Interval must be at least 60 seconds",
    ]);

    // Clicking the URL link from the Schedule tab switches back to General and focuses URL.
    await user.click(links[0]!);
    const url = await screen.findByRole("textbox", { name: /URL/ });
    expect(url).toHaveAttribute("aria-invalid", "true");
    expect(url).toHaveAccessibleDescription(/URL must start with https:\/\/ or http:\/\//);
    await vi.waitFor(() => {
      expect(url).toHaveFocus();
    });
    await expectNoSeriousA11yViolations();
    expect(db.watches).toHaveLength(0);
  });

  it("creates a watch with selectors, tags, schedule, triggers, allowlist, AI, and retention", async () => {
    seedDefault();
    db.watches = [];
    const { user } = await openNew();
    await user.type(screen.getByRole("textbox", { name: /URL/ }), "https://example.com/");
    await user.type(screen.getByRole("textbox", { name: /Name/ }), "Home");
    await user.click(await screen.findByRole("checkbox", { name: "Production" }));

    await user.click(screen.getByRole("tab", { name: /^Filters/ }));
    await user.click(screen.getByRole("button", { name: "Add ignore selector" }));
    await user.type(screen.getByRole("textbox", { name: "Ignore selector 1" }), ".clock");
    await user.click(screen.getByRole("button", { name: "Add exclude selector" }));
    await user.type(screen.getByRole("textbox", { name: "Exclude selector 1" }), "nav");

    await user.click(screen.getByRole("tab", { name: /^Schedule/ }));
    await user.selectOptions(screen.getByRole("combobox", { name: /Check interval/ }), "3600");

    await user.click(screen.getByRole("tab", { name: /^Triggers/ }));
    await user.click(screen.getByRole("button", { name: "Add appears text" }));
    await user.type(screen.getByRole("textbox", { name: "Appears text 1" }), "In stock");
    await user.type(screen.getByRole("textbox", { name: /Minimum change percent/ }), "15");

    await user.click(screen.getByRole("tab", { name: /^Defacement/ }));
    await user.click(screen.getByRole("button", { name: "Add allowed script host" }));
    await user.type(
      screen.getByRole("textbox", { name: "Allowed script host 1" }),
      "cdn.example.com",
    );
    await user.selectOptions(
      await screen.findByRole("combobox", { name: "Severity override for title_changed" }),
      "none",
    );
    await user.click(screen.getByRole("switch", { name: /AI change analysis/ }));
    await user.type(screen.getByRole("textbox", { name: /Keep snapshots for/ }), "30");
    await user.type(screen.getByRole("textbox", { name: /Maximum snapshots/ }), "50");

    await user.click(screen.getByRole("button", { name: "Add watch" }));

    expect(await screen.findByRole("heading", { level: 1, name: "Home" })).toBeInTheDocument();
    expect(screen.getByText("Added Home.")).toBeInTheDocument();
    expect(db.watches).toHaveLength(1);
    expect(db.watches[0]).toMatchObject({
      url: "https://example.com/",
      name: "Home",
      interval_secs: 3600,
      ignore_selectors: [".clock"],
      exclude_selectors: ["nav"],
      include_selectors: [],
      enabled: true,
      script_allowlist: ["cdn.example.com"],
      severity_overrides: { title_changed: "none" },
      ai_enabled: true,
      retention_days: 30,
      retention_snapshots: 50,
      trigger_rules: { appears: ["In stock"], min_change_percent: 15 },
    });
    expect(db.watchTags[db.watches[0]!.id]).toHaveLength(1);
  });

  it("previews cron schedules with next 5 runs in the chosen time zone", async () => {
    const { user } = await openNew();
    await user.click(screen.getByRole("tab", { name: /^Schedule/ }));
    await user.selectOptions(screen.getByRole("combobox", { name: "Schedule type" }), "cron");
    await user.type(screen.getByRole("textbox", { name: /Cron expression/ }), "0 9 * * 1-5");
    await user.selectOptions(
      screen.getByRole("combobox", { name: "Time zone" }),
      "Australia/Sydney",
    );
    await user.click(screen.getByRole("checkbox", { name: /Restrict to active hours/ }));
    await user.click(screen.getByRole("button", { name: "Preview next 5 runs" }));

    const region = screen.getByRole("region", { name: "Schedule preview" });
    expect(await within(region).findByText(/Cron schedule \(0 9 \* \* 1-5\)/)).toBeInTheDocument();
    expect(within(region).getAllByRole("listitem")).toHaveLength(5);
    await expectNoSeriousA11yViolations();
  });

  it("maps server validation errors onto fields", async () => {
    server.use(
      http.post("*/api/v1/watches", () =>
        HttpResponse.json(
          {
            error: {
              code: "validation_failed",
              message: "Invalid watch",
              details: { fields: { url: "Host resolves to a private address" } },
            },
          },
          { status: 400 },
        ),
      ),
    );
    const { user } = await openNew();
    await user.type(screen.getByRole("textbox", { name: /URL/ }), "https://10.0.0.1/");
    await user.click(screen.getByRole("button", { name: "Add watch" }));
    const url = screen.getByRole("textbox", { name: /URL/ });
    expect(
      await screen.findByRole("link", { name: "Host resolves to a private address" }),
    ).toBeInTheDocument();
    expect(url).toHaveAccessibleDescription(/Host resolves to a private address/);
  });

  it("shows non-field server errors with the request id", async () => {
    server.use(
      http.post("*/api/v1/watches", () =>
        HttpResponse.json(
          { error: { code: "conflict", message: "A watch for this URL already exists" } },
          { status: 409, headers: { "X-Request-Id": "req-409" } },
        ),
      ),
    );
    const { user } = await openNew();
    await user.type(screen.getByRole("textbox", { name: /URL/ }), "https://example.com/");
    await user.click(screen.getByRole("button", { name: "Add watch" }));
    expect(
      await screen.findByRole("link", {
        name: "A watch for this URL already exists (request id req-409)",
      }),
    ).toBeInTheDocument();
  });

  it("makes double submit impossible", async () => {
    let posts = 0;
    server.use(
      http.post("*/api/v1/watches", async () => {
        posts++;
        await delay(50);
        return HttpResponse.json({ error: { code: "x", message: "nope" } }, { status: 500 });
      }),
    );
    const { user } = await openNew();
    await user.type(screen.getByRole("textbox", { name: /URL/ }), "https://example.com/");
    const submit = screen.getByRole("button", { name: "Add watch" });
    await user.click(submit);
    expect(submit).toBeDisabled();
    expect(submit).toHaveAttribute("aria-busy", "true");
    await user.click(submit);
    await user.keyboard("{Enter}");
    await screen.findByRole("link", { name: /^nope \(request id / });
    expect(posts).toBe(1);
    expect(submit).toBeEnabled();
  });
});

describe("Edit watch form", () => {
  it("prefills values, including custom interval, selectors, and stored headers/body indicators", async () => {
    const { w1 } = seedDefault();
    db.watches[0] = {
      ...w1,
      interval_secs: 120,
      ignore_selectors: [".ad"],
      request: {
        method: "POST",
        user_agent: "CustomAgent/1",
        timeout_secs: 45,
        header_names: ["authorization"],
        body_set: true,
      },
    };
    const { user } = renderApp(`/watches/${w1.id}/edit`);
    await screen.findByRole("heading", { level: 1, name: "Edit Example home page" });
    expect(screen.getByRole("textbox", { name: /URL/ })).toHaveValue(w1.url);

    await user.click(screen.getByRole("tab", { name: /^Schedule/ }));
    expect(screen.getByRole("combobox", { name: /Check interval/ })).toHaveValue("custom");
    expect(screen.getByRole("textbox", { name: "Custom interval" })).toHaveValue("2");

    await user.click(screen.getByRole("tab", { name: /^Filters/ }));
    expect(screen.getByRole("textbox", { name: "Ignore selector 1" })).toHaveValue(".ad");

    await user.click(screen.getByRole("tab", { name: /^Request/ }));
    expect(screen.getByRole("textbox", { name: "Header 1 name" })).toHaveValue("authorization");
    expect(screen.getAllByText("set", { selector: ".badge" })).toHaveLength(2);
    await user.click(screen.getByRole("button", { name: "Add header" }));
    await user.type(screen.getByRole("textbox", { name: "Header 2 name" }), "X-Test");
    await user.type(screen.getByLabelText("Header 2 value"), "abc");

    await user.click(screen.getByRole("tab", { name: /^General/ }));
    const name = screen.getByRole("textbox", { name: /Name/ });
    await user.clear(name);
    await user.type(name, "Renamed");
    await user.click(screen.getByRole("button", { name: "Save changes" }));
    expect(await screen.findByRole("heading", { level: 1, name: "Renamed" })).toBeInTheDocument();
    expect(db.watches[0]).toMatchObject({ name: "Renamed", interval_secs: 120 });
    const saved = db.watches.at(0);
    expect(saved?.request.header_names).toEqual(["authorization", "x-test"]);
  });

  it("configures visual browser rendering, custom viewport, threshold, and validates mask selectors", async () => {
    seedDefault();
    db.watches = [];
    const { user } = await openNew();
    await user.type(screen.getByRole("textbox", { name: /URL/ }), "https://visual.example.com/");
    await user.click(screen.getByRole("tab", { name: /^Visual/ }));
    await user.selectOptions(screen.getByRole("combobox", { name: "Render mode" }), "browser");
    await user.selectOptions(screen.getByRole("combobox", { name: "Viewport preset" }), "custom");
    const widthInput = screen.getByRole("textbox", { name: "Viewport width (px)" });
    const heightInput = screen.getByRole("textbox", { name: "Viewport height (px)" });
    await user.clear(widthInput);
    await user.type(widthInput, "1366");
    await user.clear(heightInput);
    await user.type(heightInput, "768");
    await user.selectOptions(screen.getByRole("combobox", { name: "Wait strategy" }), "load");
    const threshold = screen.getByRole("textbox", { name: "Visual change threshold (%)" });
    await user.clear(threshold);
    await user.type(threshold, "2.5");
    await user.click(screen.getByRole("button", { name: "Add mask selector" }));
    const mask1 = screen.getByRole("textbox", { name: "Mask selector 1" });
    await user.type(mask1, "xpath://div");
    await user.click(screen.getByRole("button", { name: "Add watch" }));
    expect(await screen.findByRole("link", { name: /must be a CSS selector/ })).toBeInTheDocument();

    await user.clear(mask1);
    await user.type(mask1, ".carousel");
    await expectNoSeriousA11yViolations();
    await user.click(screen.getByRole("button", { name: "Add watch" }));
    expect(
      await screen.findByRole("heading", { level: 1, name: "https://visual.example.com/" }),
    ).toBeInTheDocument();
    expect(db.watches[0]).toMatchObject({
      render_mode: "browser",
      viewport_width: 1366,
      viewport_height: 768,
      wait_until: "load",
      visual_threshold_pct: 2.5,
      mask_selectors: [".carousel"],
    });
  });

  it("creates a new tag inline in TagPicker and configures JSON filters, custom TZ, and POST body", async () => {
    seedDefault();
    db.watches = [];
    const { user } = await openNew();
    await user.type(screen.getByRole("textbox", { name: /URL/ }), "https://api.example.com/status");

    // Inline tag create-on-type
    const tagSearch = screen.getByRole("textbox", { name: "Tags" });
    await user.type(tagSearch, "API");
    await user.click(screen.getByRole("button", { name: "Colour blue" }));
    await user.click(screen.getByRole("button", { name: "Create tag" }));
    expect(await screen.findByText('Created tag "API".')).toBeInTheDocument();

    // JSON extract mode + ignore_text/regex/whitespace/case
    await user.click(screen.getByRole("tab", { name: /^Filters/ }));
    await user.selectOptions(screen.getByRole("combobox", { name: "Extract mode" }), "json");
    await user.type(screen.getByRole("textbox", { name: "JSONPath" }), "$.status");
    await user.click(screen.getByRole("button", { name: "Add ignore text" }));
    await user.type(screen.getByRole("textbox", { name: "Ignore text 1" }), "now");
    await user.click(screen.getByRole("button", { name: "Add ignore regex" }));
    await user.type(screen.getByRole("textbox", { name: "Ignore regex 1" }), "\\d+");
    await user.click(screen.getByRole("checkbox", { name: /Ignore whitespace/ }));
    await user.click(screen.getByRole("checkbox", { name: /Ignore letter case/ }));

    // Custom time zone + active hours weekday toggle
    await user.click(screen.getByRole("tab", { name: /^Schedule/ }));
    await user.selectOptions(screen.getByRole("combobox", { name: "Time zone" }), "__custom__");
    await user.type(
      screen.getByRole("textbox", { name: "Custom IANA time zone" }),
      "Europe/Dublin",
    );
    await user.click(screen.getByRole("checkbox", { name: /Restrict to active hours/ }));
    await user.click(screen.getByRole("checkbox", { name: "Saturday" }));
    await user.click(screen.getByRole("button", { name: "Preview next 5 runs" }));
    expect(
      await within(screen.getByRole("region", { name: "Schedule preview" })).findByText(
        /Europe\/Dublin/,
      ),
    ).toBeInTheDocument();

    // POST body + User-Agent + timeout
    await user.click(screen.getByRole("tab", { name: /^Request/ }));
    await user.selectOptions(screen.getByRole("combobox", { name: "HTTP method" }), "POST");
    await user.type(screen.getByRole("textbox", { name: "Custom User-Agent" }), "LookoutBot/2");
    await user.type(screen.getByRole("textbox", { name: /Fetch timeout/ }), "15");
    const bodyBox = screen.getByRole("textbox", { name: "POST body" });
    await user.click(bodyBox);
    await user.paste('{"ping":true}');

    await user.click(screen.getByRole("button", { name: "Add watch" }));
    expect(
      await screen.findByRole("heading", { level: 1, name: "https://api.example.com/status" }),
    ).toBeInTheDocument();
    expect(db.watches[0]).toMatchObject({
      extract_mode: "json",
      json_path: "$.status",
      ignore_text: ["now"],
      ignore_regex: ["\\d+"],
      ignore_whitespace: true,
      ignore_case: true,
    });
    expect(db.watches[0]?.request).toMatchObject({
      method: "POST",
      user_agent: "LookoutBot/2",
      timeout_secs: 15,
      body_set: true,
    });
  });
});
