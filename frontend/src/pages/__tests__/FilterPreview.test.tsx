import { screen, within } from "@testing-library/react";
import { http, HttpResponse } from "msw";
import { seedDefault } from "../../test/db";
import { API } from "../../test/handlers";
import { server } from "../../test/server";
import { expectNoSeriousA11yViolations } from "../../test/axe";
import { renderApp } from "../../test/render";

async function openNew() {
  const r = renderApp("/watches/new");
  await screen.findByRole("heading", { level: 1, name: "Add watch" });
  await r.user.click(screen.getByRole("tab", { name: /^Filters/ }));
  const panel = screen.getByRole("region", { name: "Filter preview" });
  return { ...r, panel };
}

describe("Filter preview in the watch form", () => {
  it("starts idle with an explanation", async () => {
    const { panel } = await openNew();
    expect(within(panel).getByText(/Fetches the page once/)).toBeInTheDocument();
  });

  it("asks to fix the URL before calling the API", async () => {
    const { user, panel } = await openNew();
    await user.click(within(panel).getByRole("button", { name: "Preview filters" }));
    expect(within(panel).getByRole("alert")).toHaveTextContent(/Fix the form first/);
    await user.click(screen.getByRole("tab", { name: /^General/ }));
    expect(screen.getByRole("textbox", { name: /URL/ })).toHaveAttribute("aria-invalid", "true");
  });

  it("shows text, match counts and warnings, and flags a stale preview", async () => {
    const r = renderApp("/watches/new");
    await screen.findByRole("heading", { level: 1, name: "Add watch" });
    await r.user.type(screen.getByRole("textbox", { name: /URL/ }), "https://example.com/");
    await r.user.click(screen.getByRole("tab", { name: /^Filters/ }));
    const panel = screen.getByRole("region", { name: "Filter preview" });
    await r.user.click(screen.getByRole("button", { name: "Add include selector" }));
    await r.user.type(screen.getByRole("textbox", { name: "Include selector 1" }), "main");
    await r.user.click(screen.getByRole("button", { name: "Add ignore selector" }));
    await r.user.type(screen.getByRole("textbox", { name: "Ignore selector 1" }), ".missing");
    await r.user.click(within(panel).getByRole("button", { name: "Preview filters" }));

    const text = await within(panel).findByLabelText("Text the watch would compare");
    expect(text).toHaveTextContent("Example Domain");
    expect(text).toHaveTextContent("<script>not run</script>");
    expect(panel.querySelector("script")).toBeNull();
    const table = within(panel).getByRole("table", { name: "Matches per selector" });
    expect(within(table).getByRole("row", { name: /main/ })).toHaveTextContent("1");
    expect(within(table).getByRole("row", { name: /\.missing/ })).toHaveTextContent("0 (none)");
    expect(within(panel).getByText('Selector ".missing" matched nothing.')).toBeInTheDocument();
    await expectNoSeriousA11yViolations();

    await r.user.type(screen.getByRole("textbox", { name: "Include selector 1" }), " article");
    expect(within(panel).getByText(/selectors changed since this preview/)).toBeInTheDocument();
  });

  it("shows a fetch failure with retry", async () => {
    const r = renderApp("/watches/new");
    await screen.findByRole("heading", { level: 1, name: "Add watch" });
    await r.user.type(screen.getByRole("textbox", { name: /URL/ }), "https://unreachable.example/");
    await r.user.click(screen.getByRole("tab", { name: /^Filters/ }));
    const panel = screen.getByRole("region", { name: "Filter preview" });
    await r.user.click(within(panel).getByRole("button", { name: "Preview filters" }));
    expect(await within(panel).findByText("The preview failed")).toBeInTheDocument();
    expect(within(panel).getByText(/connection refused/)).toBeInTheDocument();
    expect(within(panel).getByRole("button", { name: "Try again" })).toBeInTheDocument();
  });

  it("shows server field errors", async () => {
    server.use(
      http.post(`${API}/filters/preview`, () =>
        HttpResponse.json(
          {
            error: {
              code: "validation_failed",
              message: "1 field is invalid",
              details: { fields: { url: "address is in a blocked range" } },
            },
          },
          { status: 400 },
        ),
      ),
    );
    const r = renderApp("/watches/new");
    await screen.findByRole("heading", { level: 1, name: "Add watch" });
    await r.user.type(screen.getByRole("textbox", { name: /URL/ }), "http://169.254.169.254/");
    await r.user.click(screen.getByRole("tab", { name: /^Filters/ }));
    const panel = screen.getByRole("region", { name: "Filter preview" });
    await r.user.click(within(panel).getByRole("button", { name: "Preview filters" }));
    expect(await within(panel).findByText(/address is in a blocked range/)).toBeInTheDocument();
  });

  it("works on the edit form with the watch's selectors", async () => {
    seedDefault();
    const { user } = renderApp("/watches/11111111-1111-4111-8111-111111111111/edit?tab=filters");
    const panel = await screen.findByRole("region", { name: "Filter preview" });
    await user.click(within(panel).getByRole("button", { name: "Preview filters" }));
    expect(await within(panel).findByText(/characters compared/)).toBeInTheDocument();
  });

  it("says too many previews are running on 429", async () => {
    server.use(
      http.post(`${API}/filters/preview`, () =>
        HttpResponse.json(
          { error: { code: "too_many_previews", message: "too many previews are running" } },
          { status: 429 },
        ),
      ),
    );
    const r = renderApp("/watches/new");
    await screen.findByRole("heading", { level: 1, name: "Add watch" });
    await r.user.type(screen.getByRole("textbox", { name: /URL/ }), "https://example.com/");
    await r.user.click(screen.getByRole("tab", { name: /^Filters/ }));
    const panel = screen.getByRole("region", { name: "Filter preview" });
    await r.user.click(within(panel).getByRole("button", { name: "Preview filters" }));
    expect(await within(panel).findByText("Too many previews are running")).toBeInTheDocument();
  });
});
