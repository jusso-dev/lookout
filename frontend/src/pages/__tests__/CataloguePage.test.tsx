import { screen } from "@testing-library/react";
import { expectNoSeriousA11yViolations } from "../../test/axe";
import { renderApp } from "../../test/render";

describe("Component catalogue", () => {
  it("renders every specimen with no serious axe violations", async () => {
    const { user } = renderApp("/catalogue");
    expect(
      await screen.findByRole("heading", { level: 1, name: "Component catalogue" }),
    ).toBeInTheDocument();
    for (const name of [
      "Buttons",
      "Links",
      "Badges",
      "Form fields",
      "Error summary",
      "Tabs",
      "Table",
      "Loading, empty and error states",
      "Dialogs and toasts",
      "Signals",
      "AI analysis states",
      "Diff viewer",
    ]) {
      expect(screen.getByRole("heading", { level: 2, name })).toBeInTheDocument();
    }
    await expectNoSeriousA11yViolations();

    await user.click(screen.getByRole("button", { name: "Open dialog" }));
    expect(await screen.findByRole("dialog", { name: "Example dialog" })).toBeInTheDocument();
    await expectNoSeriousA11yViolations();
    // Two full axe passes over every specimen plus the app shell. That takes
    // about 1 s locally but can pass 5 s on shared CI runners under jsdom.
  }, 20_000);

  it("is linked from settings", async () => {
    renderApp("/settings");
    expect(await screen.findByRole("link", { name: "Component catalogue" })).toHaveAttribute(
      "href",
      "/catalogue",
    );
  });
});
