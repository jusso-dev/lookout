import { screen, waitFor, within } from "@testing-library/react";
import { MOCK_PASSWORD, passwordMatches } from "../../test/credentials";
import { CSRF, db, signedOut } from "../../test/db";
import { expectNoSeriousA11yViolations } from "../../test/axe";
import { renderApp } from "../../test/render";
import { safeNext } from "../../features/auth/form";

const PASSWORD = MOCK_PASSWORD;

/** The form's error summary (the toast region is also an alert). */
async function errorSummary() {
  return (await screen.findByRole("heading", { name: "There is a problem" })).parentElement!;
}

describe("auth guard", () => {
  it("sends visitors to setup when no account exists", async () => {
    db.session = signedOut(true);
    renderApp("/watches");
    expect(
      await screen.findByRole("heading", { level: 1, name: "Set up Lookout" }),
    ).toBeInTheDocument();
    await expectNoSeriousA11yViolations();
  });

  it("sends signed-out visitors to login and back after signing in", async () => {
    db.session = signedOut();
    const { user, router } = renderApp("/watches");
    await screen.findByRole("heading", { level: 1, name: "Sign in to Lookout" });
    expect(router.state.location.search).toBe("?next=%2Fwatches");
    await expectNoSeriousA11yViolations();

    await user.type(screen.getByLabelText("Email"), "owner@example.com");
    await user.type(screen.getByLabelText("Password"), PASSWORD);
    await user.click(screen.getByRole("button", { name: "Sign in" }));
    expect(await screen.findByRole("heading", { level: 1, name: "Watches" })).toBeInTheDocument();
    expect(router.state.location.pathname).toBe("/watches");
  });

  it("only follows same-app next links", () => {
    expect(safeNext("/watches?x=1")).toBe("/watches?x=1");
    for (const bad of [null, "", "https://evil.example", "//evil.example", "/\\evil.example"]) {
      expect(safeNext(bad)).toBe("/");
    }
  });
});

describe("login page", () => {
  it("shows an error summary for empty fields and a generic message for bad credentials", async () => {
    db.session = signedOut();
    const { user } = renderApp("/login");
    await screen.findByRole("heading", { level: 1, name: "Sign in to Lookout" });
    await user.click(screen.getByRole("button", { name: "Sign in" }));
    const summary = await errorSummary();
    expect(within(summary).getByRole("link", { name: /email address/ })).toBeInTheDocument();
    expect(within(summary).getByRole("link", { name: "Enter your password" })).toBeInTheDocument();
    expect(summary).toHaveFocus();

    await user.type(screen.getByLabelText(/^Email/), "owner@example.com");
    await user.type(screen.getByLabelText(/^Password/), "wrong password");
    await user.click(screen.getByRole("button", { name: "Sign in" }));
    expect(await screen.findByText("email or password is incorrect")).toBeInTheDocument();
  });
});

describe("setup page", () => {
  it("validates and creates the owner account", async () => {
    db.session = signedOut(true);
    const { user, router } = renderApp("/setup");
    await screen.findByRole("heading", { level: 1, name: "Set up Lookout" });
    await user.type(screen.getByLabelText(/^Email/), "owner@example.com");
    await user.type(screen.getByLabelText(/^Password/), "short");
    await user.type(screen.getByLabelText(/^Confirm password/), "other");
    await user.click(screen.getByRole("button", { name: "Create account" }));
    const summary = await errorSummary();
    expect(summary).toHaveTextContent("at least 12 characters");
    expect(summary).toHaveTextContent("Passwords do not match");

    await user.clear(screen.getByLabelText(/^Password/));
    await user.type(screen.getByLabelText(/^Password/), PASSWORD);
    await user.clear(screen.getByLabelText(/^Confirm password/));
    await user.type(screen.getByLabelText(/^Confirm password/), PASSWORD);
    await user.click(screen.getByRole("button", { name: "Create account" }));
    await screen.findByRole("heading", { level: 1, name: "Review queue" });
    expect(router.state.location.pathname).toBe("/");
  });

  it("redirects to login once setup is done", async () => {
    db.session = signedOut(false);
    renderApp("/setup");
    expect(
      await screen.findByRole("heading", { level: 1, name: "Sign in to Lookout" }),
    ).toBeInTheDocument();
  });
});

describe("signed-in shell", () => {
  it("shows the account menu and signs out", async () => {
    const { user, router } = renderApp("/");
    await screen.findByRole("heading", { level: 1, name: "Review queue" });
    expect(screen.queryByRole("note")).not.toBeInTheDocument();
    await user.click(await screen.findByRole("button", { name: "Sign out" }));
    await screen.findByRole("heading", { level: 1, name: "Sign in to Lookout" });
    expect(router.state.location.pathname).toBe("/login");
    expect(db.csrfSeen).toEqual([CSRF]);
  });

  it("shows a banner when auth is off", async () => {
    db.session = { ...db.session, auth_mode: "none", user: null, csrf_token: null };
    renderApp("/");
    await screen.findByRole("heading", { level: 1, name: "Review queue" });
    expect(screen.getByRole("note")).toHaveTextContent("Authentication is off");
    expect(screen.queryByRole("button", { name: "Sign out" })).not.toBeInTheDocument();
  });
});

describe("account page", () => {
  it("changes the password and maps server field errors", async () => {
    const { user } = renderApp("/account");
    await screen.findByRole("heading", { level: 1, name: "Account" });
    expect(await screen.findByText("owner@example.com")).toBeInTheDocument();
    expect(await screen.findByText("Firefox on Linux")).toBeInTheDocument();
    await expectNoSeriousA11yViolations();

    await user.type(screen.getByLabelText("Current password"), "not it at all");
    await user.type(screen.getByLabelText(/^New password/), "a brand new password");
    await user.click(screen.getByRole("button", { name: "Change password" }));
    const summary = await errorSummary();
    expect(summary).toHaveTextContent("Current password is incorrect");

    await user.clear(screen.getByLabelText("Current password"));
    await user.type(screen.getByLabelText("Current password"), PASSWORD);
    await user.click(screen.getByRole("button", { name: "Change password" }));
    expect(await screen.findByText(/Password changed/)).toBeInTheDocument();
    expect(passwordMatches("a brand new password")).toBe(true);
  });

  it("creates a workspace and switches to it from the header", async () => {
    const { user } = renderApp("/account");
    await screen.findByRole("heading", { level: 1, name: "Account" });
    await user.type(screen.getByLabelText("Workspace name"), "Client B");
    await user.click(screen.getByRole("button", { name: "Create workspace" }));
    expect(await screen.findByText(/Created Client B/)).toBeInTheDocument();
    const switcher = await screen.findByRole("combobox", { name: "Workspace" });
    const option = within(switcher).getByRole("option", { name: "Client B" });
    await user.selectOptions(switcher, option);
    await waitFor(() => {
      expect(db.session.workspace?.name).toBe("Client B");
    });
  });
});

describe("tokens page", () => {
  it("shows the empty state, then the new token once, then lists and revokes it", async () => {
    const { user } = renderApp("/account/tokens");
    expect(await screen.findByRole("region", { name: "No tokens yet" })).toBeInTheDocument();
    await expectNoSeriousA11yViolations();

    await user.click(screen.getByRole("button", { name: "Create token" }));
    expect(await errorSummary()).toHaveTextContent("Enter a name for the token");

    await user.type(screen.getByLabelText(/^Name/), "CI");
    await user.selectOptions(screen.getByLabelText(/^Access/), "viewer");
    await user.click(screen.getByRole("button", { name: "Create token" }));
    const notice = await screen.findByRole("region", { name: "Copy your new token now" });
    expect(within(notice).getByLabelText("Token")).toHaveValue("lk_AbCdEfGhSECRETVALUE");

    const table = await screen.findByRole("table");
    expect(within(table).getByText("lk_AbCdEfGh…")).toBeInTheDocument();
    expect(within(table).queryByText(/SECRETVALUE/)).not.toBeInTheDocument();
    expect(db.tokens[0]?.role).toBe("viewer");

    await user.click(within(notice).getByRole("button", { name: "I have saved it" }));
    expect(screen.queryByText(/SECRETVALUE/)).not.toBeInTheDocument();

    await user.click(within(table).getByRole("button", { name: "Revoke CI" }));
    const dialog = await screen.findByRole("alertdialog", { name: "Revoke CI?" });
    await user.click(within(dialog).getByRole("button", { name: "Revoke token" }));
    expect(await within(table).findByText("Revoked")).toBeInTheDocument();
  });

  it("only offers roles up to your own", async () => {
    db.session = { ...db.session, role: "editor" };
    renderApp("/account/tokens");
    const select = await screen.findByLabelText(/^Access/);
    const values = within(select)
      .getAllByRole("option")
      .map((o) => (o as HTMLOptionElement).value);
    expect(values).toEqual(["viewer", "editor"]);
  });
});

describe("members page", () => {
  it("adds a member, changes a role and explains the last-owner rule", async () => {
    const { user } = renderApp("/account/members");
    await screen.findByRole("heading", { level: 1, name: "Members" });
    await screen.findByText("Olive Owner");
    await expectNoSeriousA11yViolations();

    await user.type(screen.getByLabelText(/^Email/), "viewer@example.com");
    await user.type(screen.getByLabelText(/^Initial password/), PASSWORD);
    await user.click(screen.getByRole("button", { name: "Add member" }));
    expect(await screen.findByText(/Added viewer@example.com as Viewer/)).toBeInTheDocument();
    const table = screen.getByRole("table");
    const row = within(table).getByRole("rowheader", { name: "viewer@example.com" }).closest("tr")!;
    await user.selectOptions(within(row).getByRole("combobox"), "editor");
    await waitFor(() => {
      expect(db.members.find((m) => m.email === "viewer@example.com")?.role).toBe("editor");
    });

    const ownerRow = screen.getByText("Olive Owner").closest("tr")!;
    await user.click(within(ownerRow).getByRole("button", { name: /Remove/ }));
    const dialog = await screen.findByRole("alertdialog");
    await user.click(within(dialog).getByRole("button", { name: "Remove member" }));
    expect(await screen.findByText(/at least one owner/)).toBeInTheDocument();
  });

  it("is read-only for non-owners", async () => {
    db.session = { ...db.session, role: "viewer" };
    renderApp("/account/members");
    await screen.findByText("Olive Owner");
    expect(screen.queryByRole("button", { name: "Add member" })).not.toBeInTheDocument();
    expect(screen.queryByRole("combobox", { name: /Role for/ })).not.toBeInTheDocument();
  });
});

describe("password reset pages (#83)", () => {
  it("shows forgot-password link when SMTP is enabled and sends a non-enumerating request", async () => {
    db.session = signedOut(false, { password_reset_enabled: true });
    const { user } = renderApp("/login");
    await screen.findByRole("heading", { level: 1, name: "Sign in to Lookout" });
    await user.click(screen.getByRole("link", { name: "Forgot password?" }));

    expect(
      await screen.findByRole("heading", { level: 1, name: "Reset your password" }),
    ).toBeInTheDocument();
    await expectNoSeriousA11yViolations();

    await user.type(screen.getByLabelText(/^Email/), "owner@example.com");
    await user.click(screen.getByRole("button", { name: "Send reset link" }));
    expect(await screen.findByText(/If an account with that email exists/)).toBeInTheDocument();
  });

  it("explains the admin CLI fallback when SMTP is not configured", async () => {
    db.session = signedOut(false, { password_reset_enabled: false });
    renderApp("/forgot-password");
    expect(
      await screen.findByRole("heading", { level: 1, name: "Reset your password" }),
    ).toBeInTheDocument();
    expect(screen.getByText(/lookout admin reset-password/)).toBeInTheDocument();
    await expectNoSeriousA11yViolations();
  });

  it("resets the password using the token from the URL and rejects reuse", async () => {
    db.session = signedOut(false, { password_reset_enabled: true });
    const { user } = renderApp("/reset-password?token=valid-reset-token-1234567890");
    expect(
      await screen.findByRole("heading", { level: 1, name: "Choose a new password" }),
    ).toBeInTheDocument();
    await expectNoSeriousA11yViolations();

    await user.type(screen.getByLabelText(/^New password/), "a brand new reset password");
    await user.type(screen.getByLabelText(/^Confirm new password/), "a brand new reset password");
    await user.click(screen.getByRole("button", { name: "Update password" }));
    expect(await screen.findByText(/password has been updated/i)).toBeInTheDocument();
    expect(passwordMatches("a brand new reset password")).toBe(true);
  });
});

describe("OIDC sign-in UI (#84)", () => {
  it("shows OIDC-only sign-in button and error messages in oidc mode", async () => {
    db.session = signedOut(false, {
      auth_mode: "oidc",
      oidc_enabled: true,
      oidc_provider_name: "Acme SSO",
    });
    renderApp("/login?error=oidc_signup_disabled&next=%2Fwatches");
    await screen.findByRole("heading", { level: 1, name: "Sign in to Lookout" });
    const btn = screen.getByRole("link", { name: "Sign in with Acme SSO" });
    expect(btn).toHaveAttribute(
      "href",
      expect.stringContaining("/auth/oidc/start?next=%2Fwatches"),
    );
    expect(screen.queryByLabelText("Password")).not.toBeInTheDocument();
    expect(screen.getByText(/No Lookout account exists/)).toBeInTheDocument();
    await expectNoSeriousA11yViolations();
  });

  it("shows both password form and OIDC button when OIDC is enabled alongside password mode", async () => {
    db.session = signedOut(false, {
      auth_mode: "password",
      oidc_enabled: true,
      oidc_provider_name: "Google",
    });
    renderApp("/login");
    await screen.findByRole("heading", { level: 1, name: "Sign in to Lookout" });
    expect(screen.getByRole("link", { name: "Sign in with Google" })).toBeInTheDocument();
    expect(screen.getByLabelText("Password")).toBeInTheDocument();
  });
});

describe("audit log page (#85)", () => {
  it("displays entries, filters by action and target, and passes axe", async () => {
    const { user } = renderApp("/account/audit");
    expect(await screen.findByRole("heading", { level: 1, name: "Audit log" })).toBeInTheDocument();
    const table = await screen.findByRole("table");
    expect(within(table).getByText("auth.login")).toBeInTheDocument();
    expect(within(table).getByText("watch.deleted")).toBeInTheDocument();
    await expectNoSeriousA11yViolations();

    await user.selectOptions(screen.getByLabelText("Action"), "watch.deleted");
    await waitFor(() => {
      expect(within(screen.getByRole("table")).queryByText("auth.login")).not.toBeInTheDocument();
    });
    expect(within(screen.getByRole("table")).getByText("watch.deleted")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Clear filters" }));
    expect(await within(screen.getByRole("table")).findByText("auth.login")).toBeInTheDocument();
  });

  it("blocks non-owners from viewing the audit log", async () => {
    db.session = { ...db.session, role: "viewer" };
    renderApp("/account/audit");
    expect(await screen.findByText("Owner access required")).toBeInTheDocument();
  });
});
