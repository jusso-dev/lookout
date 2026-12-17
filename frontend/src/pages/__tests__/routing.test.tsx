import { screen, waitFor, within } from "@testing-library/react";
import { http, HttpResponse } from "msw";
import { seedDefault } from "../../test/db";
import { server } from "../../test/server";
import { expectNoSeriousA11yViolations } from "../../test/axe";
import { renderApp } from "../../test/render";

describe("app shell and routing", () => {
  it("renders the shell landmarks, skip link and nav", async () => {
    seedDefault();
    renderApp("/");
    expect(
      await screen.findByRole("heading", { level: 1, name: "Review queue" }),
    ).toBeInTheDocument();
    expect(screen.getByRole("banner")).toBeInTheDocument();
    expect(screen.getByRole("main")).toHaveAttribute("id", "main");
    const footer = screen.getByRole("contentinfo");
    expect(footer).toHaveTextContent(/Lookout UI/);
    expect(footer).toHaveTextContent(/API v1/);
    expect(within(footer).getByRole("link", { name: "API docs" })).toHaveAttribute(
      "href",
      "/api/docs",
    );
    const skip = screen.getByRole("link", { name: "Skip to main content" });
    expect(skip).toHaveAttribute("href", "#main");
    const nav = screen.getByRole("navigation", { name: "Main" });
    expect(within(nav).getByRole("link", { name: "Review queue" })).toHaveAttribute(
      "aria-current",
      "page",
    );
    await expectNoSeriousA11yViolations();
  });

  it("skip link is the first tab stop", async () => {
    const { user } = renderApp("/");
    await screen.findByRole("heading", { level: 1 });
    await user.tab();
    expect(screen.getByRole("link", { name: "Skip to main content" })).toHaveFocus();
  });

  it("shows an accessible 404 for unknown routes", async () => {
    renderApp("/definitely/not/here");
    expect(
      await screen.findByRole("heading", { level: 1, name: "Page not found" }),
    ).toBeInTheDocument();
    expect(screen.getByRole("navigation", { name: "Main" })).toBeInTheDocument();
    expect(document.title).toBe("Page not found · Lookout");
    await expectNoSeriousA11yViolations();
  });

  it("shows the 404 page when the API says a watch does not exist", async () => {
    renderApp("/watches/00000000-0000-4000-8000-000000000000");
    expect(
      await screen.findByRole("heading", { level: 1, name: "Page not found" }),
    ).toBeInTheDocument();
  });

  it("moves focus to main after navigation", async () => {
    seedDefault();
    const { user } = renderApp("/");
    await screen.findByRole("heading", { level: 1, name: "Review queue" });
    await user.click(screen.getByRole("link", { name: "Watches" }));
    await screen.findByRole("heading", { level: 1, name: "Watches" });
    await waitFor(() => {
      expect(screen.getByRole("main")).toHaveFocus();
    });
  });

  it("clears a stuck body pointer-events lock on navigation", async () => {
    seedDefault();
    const { user } = renderApp("/");
    await screen.findByRole("heading", { level: 1, name: "Review queue" });
    document.body.style.pointerEvents = "none";
    // Keyboard still works when pointer events are blocked, as in a real stuck overlay.
    screen.getByRole("link", { name: "Watches" }).focus();
    await user.keyboard("{Enter}");
    await screen.findByRole("heading", { level: 1, name: "Watches" });
    expect(document.body.style.pointerEvents).toBe("");
  });

  it("error boundary shows the message and keeps the shell", async () => {
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    seedDefault();
    // Return a payload that makes the page throw during render.
    server.use(
      http.get("*/api/v1/changes", () => HttpResponse.json({ items: null, next_cursor: null })),
    );
    renderApp("/");
    expect(
      await screen.findByRole("heading", { level: 1, name: "Something went wrong" }),
    ).toBeInTheDocument();
    expect(screen.getByRole("navigation", { name: "Main" })).toBeInTheDocument();
  });

  it("switches theme manually and persists the choice", async () => {
    const { user } = renderApp("/");
    await screen.findByRole("heading", { level: 1 });
    const select = screen.getByRole("combobox", { name: "Theme" });
    await user.selectOptions(select, "dark");
    expect(document.documentElement.dataset.theme).toBe("dark");
    expect(window.localStorage.getItem("lookout.theme")).toBe("dark");
    await user.selectOptions(select, "system");
    expect(document.documentElement.dataset.theme).toBeUndefined();
    expect(window.localStorage.getItem("lookout.theme")).toBeNull();
  });
});
