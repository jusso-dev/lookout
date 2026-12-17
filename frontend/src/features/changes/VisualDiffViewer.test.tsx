import { fireEvent, screen, within } from "@testing-library/react";
import { expectNoSeriousA11yViolations } from "../../test/axe";
import { makeChange } from "../../test/fixtures";
import { renderWithProviders } from "../../test/render";
import { VisualDiffViewer } from "./VisualDiffViewer";

describe("VisualDiffViewer", () => {
  it("shows the plain-fetch empty state when watch uses http render mode", async () => {
    const change = makeChange({
      watch_render_mode: "http",
      to_render_mode: "http",
      from_has_screenshot: false,
      to_has_screenshot: false,
      has_visual_diff: false,
    });
    renderWithProviders(<VisualDiffViewer change={change} />);
    expect(
      screen.getByRole("heading", { name: "No screenshot, this watch uses plain fetch" }),
    ).toBeInTheDocument();
    await expectNoSeriousA11yViolations();
  });

  it("surfaces a degraded fallback banner when browser rendering fell back to plain fetch", async () => {
    const change = makeChange({
      watch_render_mode: "browser",
      to_render_mode: "http",
      to_render_fallback_reason: "browser sidecar unavailable: connection refused",
      from_has_screenshot: false,
      to_has_screenshot: false,
      has_visual_diff: false,
    });
    renderWithProviders(<VisualDiffViewer change={change} />);
    const region = screen.getByRole("region", { name: "Visual comparison" });
    const status = within(region).getByRole("status");
    expect(status).toHaveTextContent("Browser unavailable, used plain fetch.");
    expect(status).toHaveTextContent("browser sidecar unavailable: connection refused");
    await expectNoSeriousA11yViolations();
  });

  it("shows loading skeleton, keyboard-accessible slider, diff overlay, side-by-side, and diff image modes", async () => {
    const change = makeChange({
      watch_render_mode: "browser",
      to_render_mode: "browser",
      from_has_screenshot: true,
      to_has_screenshot: true,
      has_visual_diff: true,
      visual_change_pct: 12.5,
    });
    const { user } = renderWithProviders(<VisualDiffViewer change={change} />);
    const region = screen.getByRole("region", { name: "Visual comparison" });

    // Loading skeleton shown until both before and after screenshots load.
    expect(within(region).getByText("Loading screenshots")).toBeInTheDocument();
    expect(within(region).getByText("12.50% visual change")).toBeInTheDocument();

    const beforeImg = screen.getByAltText(/Before screenshot of Example home page/);
    const afterImg = screen.getByAltText(/After screenshot of Example home page/);
    fireEvent.load(beforeImg);
    fireEvent.load(afterImg);

    expect(within(region).queryByText("Loading screenshots")).toBeNull();

    // Slider accessibility attributes and keyboard/change control.
    const slider = screen.getByRole("slider", { name: "Before and after comparison slider" });
    expect(slider).toHaveAttribute("aria-valuemin", "0");
    expect(slider).toHaveAttribute("aria-valuemax", "100");
    expect(slider).toHaveAttribute("aria-valuenow", "50");
    expect(slider).toHaveAttribute("aria-valuetext", "50% before, 50% after");

    fireEvent.change(slider, { target: { value: "25" } });
    expect(slider).toHaveAttribute("aria-valuenow", "25");
    expect(slider).toHaveAttribute("aria-valuetext", "25% before, 75% after");
    expect(beforeImg).toHaveStyle({ clipPath: "inset(0 75% 0 0)" });

    // Diff overlay toggle.
    expect(screen.queryByAltText(/Highlighted visual diff/)).toBeNull();
    const overlayCheckbox = screen.getByRole("checkbox", { name: "Show diff overlay" });
    await user.click(overlayCheckbox);
    expect(
      screen.getByAltText("Highlighted visual diff showing 12.50% changed pixels"),
    ).toBeInTheDocument();
    await expectNoSeriousA11yViolations();

    // Side-by-side mode.
    const modeGroup = screen.getByRole("group", { name: "Visual diff view mode" });
    await user.click(within(modeGroup).getByRole("button", { name: "Side by side" }));
    expect(within(modeGroup).getByRole("button", { name: "Side by side" })).toHaveAttribute(
      "aria-pressed",
      "true",
    );
    expect(screen.queryByRole("slider")).toBeNull();
    expect(screen.getByAltText(/Before screenshot of Example home page/)).toBeInTheDocument();
    expect(screen.getByAltText(/After screenshot of Example home page/)).toBeInTheDocument();
    await expectNoSeriousA11yViolations();

    // Diff image mode.
    await user.click(within(modeGroup).getByRole("button", { name: "Diff image" }));
    expect(within(modeGroup).getByRole("button", { name: "Diff image" })).toHaveAttribute(
      "aria-pressed",
      "true",
    );
    expect(
      screen.getByAltText("Highlighted visual diff showing 12.50% changed pixels"),
    ).toBeInTheDocument();
    await expectNoSeriousA11yViolations();
  });

  it("shows a clean error alert if a screenshot fails to load", () => {
    const change = makeChange({
      watch_render_mode: "browser",
      to_render_mode: "browser",
      from_has_screenshot: true,
      to_has_screenshot: true,
      has_visual_diff: false,
    });
    renderWithProviders(<VisualDiffViewer change={change} />);
    const region = screen.getByRole("region", { name: "Visual comparison" });
    const afterImg = screen.getByAltText(/After screenshot of Example home page/);
    fireEvent.error(afterImg);
    expect(within(region).getByRole("alert")).toHaveTextContent("Could not load screenshot image.");
  });
});
