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
  it("passes axe", async () => {
    await openNew();
    await expectNoSeriousA11yViolations();
  });

  it("shows inline errors and a focused summary that links to fields", async () => {
    const { user } = await openNew();
    await user.type(screen.getByRole("textbox", { name: /URL/ }), "ftp://example.com");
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

    const url = screen.getByRole("textbox", { name: /URL/ });
    expect(url).toHaveAttribute("aria-invalid", "true");
    expect(url).toHaveAccessibleDescription(/URL must start with https:\/\/ or http:\/\//);

    await user.click(links[0]!);
    expect(url).toHaveFocus();
    await expectNoSeriousA11yViolations();
    expect(db.watches).toHaveLength(0);
  });

  it("creates a watch with selectors, toasts and navigates to it", async () => {
    const { user } = await openNew();
    await user.type(screen.getByRole("textbox", { name: /URL/ }), "https://example.com/");
    await user.type(screen.getByRole("textbox", { name: /Name/ }), "Home");
    await user.selectOptions(screen.getByRole("combobox", { name: /Check interval/ }), "3600");
    await user.click(screen.getByRole("button", { name: "Add ignore selector" }));
    await user.type(screen.getByRole("textbox", { name: "Ignore selector 1" }), ".clock");
    await user.click(screen.getByRole("button", { name: "Add exclude selector" }));
    await user.type(screen.getByRole("textbox", { name: "Exclude selector 1" }), "nav");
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
    });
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
  it("prefills values, including a custom interval, and saves a PATCH", async () => {
    const { w1 } = seedDefault();
    db.watches[0] = { ...w1, interval_secs: 120, ignore_selectors: [".ad"] };
    const { user } = renderApp(`/watches/${w1.id}/edit`);
    await screen.findByRole("heading", { level: 1, name: "Edit Example home page" });
    expect(screen.getByRole("textbox", { name: /URL/ })).toHaveValue(w1.url);
    expect(screen.getByRole("combobox", { name: /Check interval/ })).toHaveValue("custom");
    expect(screen.getByRole("textbox", { name: "Custom interval" })).toHaveValue("2");
    expect(screen.getByRole("textbox", { name: "Ignore selector 1" })).toHaveValue(".ad");

    const name = screen.getByRole("textbox", { name: /Name/ });
    await user.clear(name);
    await user.type(name, "Renamed");
    await user.click(screen.getByRole("button", { name: "Save changes" }));
    expect(await screen.findByRole("heading", { level: 1, name: "Renamed" })).toBeInTheDocument();
    expect(db.watches[0]).toMatchObject({ name: "Renamed", interval_secs: 120 });
  });
});
