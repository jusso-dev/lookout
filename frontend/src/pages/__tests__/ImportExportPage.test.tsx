import { screen, within } from "@testing-library/react";
import { http, HttpResponse } from "msw";
import { expectNoSeriousA11yViolations } from "../../test/axe";
import { db, seedDefault } from "../../test/db";
import { makeImportReport } from "../../test/fixtures";
import { API } from "../../test/handlers";
import { renderApp } from "../../test/render";
import { server } from "../../test/server";

describe("Import & Export page", () => {
  it("exports selected workspace sections and shows secret note", async () => {
    seedDefault();
    const { user } = renderApp("/import-export");
    const exportSec = await screen.findByRole("region", { name: "Export workspace" });
    expect(within(exportSec).getByText(/never exported/i)).toBeInTheDocument();
    expect(within(exportSec).getByRole("checkbox", { name: /Watches/ })).toBeChecked();
    expect(within(exportSec).getByRole("checkbox", { name: /Change history/ })).not.toBeChecked();

    await user.click(within(exportSec).getByRole("button", { name: "Download export" }));
    expect(await screen.findByText(/Export downloaded/)).toBeInTheDocument();
    await expectNoSeriousA11yViolations();
  });

  it("runs the 5-step Lookout JSON import wizard with status filtering and report view", async () => {
    seedDefault();
    const { user } = renderApp("/import-export");
    const wizard = await screen.findByRole("region", { name: "Import wizard" });
    await user.click(within(wizard).getByRole("button", { name: "Continue" }));

    const doc = JSON.stringify({
      format: "lookout-export",
      schema_version: 1,
      watches: [
        { name: "New Site", url: "https://newsite.example/" },
        { name: "Existing", url: "https://example.com/" },
      ],
      history: [{ id: "h1" }],
    });
    const paste = within(wizard).getByRole("textbox", { name: /Or paste JSON directly/ });
    await user.click(paste);
    await user.paste(doc);
    await user.click(within(wizard).getByRole("button", { name: "Preview import (dry run)" }));

    // Step 3: Preview with warnings and filterable table
    expect(await within(wizard).findByText(/Dry run complete/)).toBeInTheDocument();
    expect(within(wizard).getByText(/not imported/i)).toBeInTheDocument();
    expect(within(wizard).getByText("New Site")).toBeInTheDocument();
    expect(within(wizard).getByText("Existing")).toBeInTheDocument();
    await expectNoSeriousA11yViolations();

    // Filter to skipped only
    await user.selectOptions(
      within(wizard).getByRole("combobox", { name: "Filter items by status" }),
      "skipped",
    );
    expect(within(wizard).queryByText("New Site")).toBeNull();
    expect(within(wizard).getByText("Existing")).toBeInTheDocument();

    // Step 4: Confirm
    await user.click(within(wizard).getByRole("button", { name: "Proceed to confirm" }));
    expect(within(wizard).getByText(/Confirm import/)).toBeInTheDocument();
    await user.click(within(wizard).getByRole("button", { name: "Run import" }));

    // Step 5: Results
    expect(await within(wizard).findByText(/Import complete\./)).toBeInTheDocument();
    expect(within(wizard).getByRole("button", { name: "Download report" })).toBeInTheDocument();
    expect(within(wizard).getByRole("link", { name: "Go to watches" })).toHaveAttribute(
      "href",
      "/watches",
    );
    expect(db.watches.some((w) => w.url === "https://newsite.example/")).toBe(true);
  });

  it("handles empty dry-run preview ('Nothing to import') and 413/422 errors", async () => {
    const { user } = renderApp("/import-export");
    const wizard = await screen.findByRole("region", { name: "Import wizard" });
    await user.click(within(wizard).getByRole("button", { name: "Continue" }));

    // Invalid JSON -> 422
    const paste = within(wizard).getByRole("textbox", { name: /Or paste JSON directly/ });
    await user.click(paste);
    await user.paste("not json");
    await user.click(within(wizard).getByRole("button", { name: "Preview import (dry run)" }));
    expect(await within(wizard).findByText(/Invalid import file/)).toBeInTheDocument();

    // 413 payload too large
    server.use(
      http.post(`${API}/import`, () =>
        HttpResponse.json(
          { error: { code: "payload_too_large", message: "imports are limited to 50 MiB" } },
          { status: 413 },
        ),
      ),
    );
    await user.click(within(wizard).getByRole("button", { name: "Preview import (dry run)" }));
    expect(await within(wizard).findByText(/File is too large/)).toBeInTheDocument();

    // Empty export -> "Nothing to import"
    server.resetHandlers();
    await user.clear(paste);
    await user.click(paste);
    await user.paste('{"format":"lookout-export","schema_version":1,"watches":[]}');
    await user.click(within(wizard).getByRole("button", { name: "Preview import (dry run)" }));
    expect(
      await within(wizard).findByRole("heading", { name: "Nothing to import" }),
    ).toBeInTheDocument();
    expect(within(wizard).getByRole("button", { name: "Proceed to confirm" })).toBeDisabled();
  });

  it("supports Bulk URLs import and viewing recent import job reports", async () => {
    db.importJobs = [makeImportReport()];
    const { user } = renderApp("/import-export");

    // Recent jobs list
    const jobsSec = await screen.findByRole("region", { name: "Recent import jobs" });
    await user.click(await within(jobsSec).findByRole("button", { name: "View report" }));
    const dialog = screen.getByRole("dialog", { name: "Import job report" });
    expect(await within(dialog).findByText("Imported site")).toBeInTheDocument();
    await user.click(within(dialog).getByRole("button", { name: "Close" }));

    // Bulk URLs source
    const wizard = screen.getByRole("region", { name: "Import wizard" });
    await user.click(within(wizard).getByRole("radio", { name: /Bulk URLs/ }));
    await user.click(within(wizard).getByRole("button", { name: "Continue" }));
    const content = within(wizard).getByRole("textbox", { name: /URLs \/ CSV \/ OPML content/ });
    await user.click(content);
    await user.paste("https://bulk1.example/\nftp://bad.example/\n");
    await user.click(within(wizard).getByRole("button", { name: "Preview import (dry run)" }));
    expect(await within(wizard).findByText("https://bulk1.example/")).toBeInTheDocument();
    expect(within(wizard).getByText("url: must be http or https")).toBeInTheDocument();
    await expectNoSeriousA11yViolations();
  });

  it("hides import wizard for viewer role", async () => {
    db.session = { ...db.session, role: "viewer" };
    renderApp("/import-export");
    expect(
      await screen.findByText(/Only workspace editors and owners can import configuration/),
    ).toBeInTheDocument();
  });

  it("runs changedetection.io import, supports Back navigation, and downloads reports", async () => {
    const { user } = renderApp("/import-export");
    const wizard = await screen.findByRole("region", { name: "Import wizard" });
    await user.click(within(wizard).getByRole("radio", { name: /url-watches/ }));
    await user.click(within(wizard).getByRole("button", { name: "Continue" }));

    // Empty submit shows validation banner
    await user.click(within(wizard).getByRole("button", { name: "Preview import (dry run)" }));
    expect(
      await within(wizard).findByText(/Choose a file or paste export JSON/),
    ).toBeInTheDocument();

    // Back to step 1 and forward again
    await user.click(within(wizard).getByRole("button", { name: "Back" }));
    await user.click(within(wizard).getByRole("button", { name: "Continue" }));

    await user.selectOptions(
      within(wizard).getByRole("combobox", { name: "Conflict policy" }),
      "rename",
    );
    const paste = within(wizard).getByRole("textbox", { name: /Or paste JSON directly/ });
    await user.click(paste);
    await user.paste('{"watching": {}}');
    await user.click(within(wizard).getByRole("button", { name: "Preview import (dry run)" }));
    expect(await within(wizard).findByText("Migrated shop")).toBeInTheDocument();

    await user.click(within(wizard).getByRole("button", { name: "Proceed to confirm" }));
    await user.click(within(wizard).getByRole("button", { name: "Back to preview" }));
    await user.click(within(wizard).getByRole("button", { name: "Proceed to confirm" }));
    await user.click(within(wizard).getByRole("button", { name: "Run import" }));

    expect(await within(wizard).findByText(/Import complete\./)).toBeInTheDocument();
    await user.click(within(wizard).getByRole("button", { name: "Download report" }));
    await user.click(within(wizard).getByRole("button", { name: "Start another import" }));
    expect(within(wizard).getByText("Choose an import source")).toBeInTheDocument();

    // Recent jobs list now has entries; click Download
    const jobsSec = screen.getByRole("region", { name: "Recent import jobs" });
    const downloadBtns = await within(jobsSec).findAllByRole("button", { name: "Download" });
    await user.click(downloadBtns[0]!);
  });

  it("toggles export sections and shows error toast when export fails", async () => {
    server.use(
      http.get(`${API}/export`, () =>
        HttpResponse.json({ error: { code: "boom", message: "Export failed" } }, { status: 500 }),
      ),
    );
    const { user } = renderApp("/import-export");
    const exportSec = await screen.findByRole("region", { name: "Export workspace" });
    await user.click(within(exportSec).getByRole("checkbox", { name: /Change history/ }));
    await user.click(within(exportSec).getByRole("checkbox", { name: /Tags/ }));
    await user.click(within(exportSec).getByRole("button", { name: "Download export" }));
    expect(
      await screen.findByText(/Could not export workspace: Export failed/),
    ).toBeInTheDocument();
  });

  it("exports change history as CSV or JSON with watch and date filters", async () => {
    seedDefault();
    const { user } = renderApp("/import-export");
    const changeSec = await screen.findByRole("region", { name: "Export change history" });

    // Switch to JSON, pick watch, uncheck diffs, download.
    await user.selectOptions(within(changeSec).getByRole("combobox", { name: "Format" }), "json");
    const firstWatch = db.watches[0]!;
    await user.selectOptions(
      within(changeSec).getByRole("combobox", { name: "Watch" }),
      firstWatch.id,
    );
    await user.click(within(changeSec).getByRole("checkbox", { name: /Include unified diffs/ }));
    await user.click(within(changeSec).getByRole("button", { name: "Download change history" }));
    expect(await screen.findByText(/Change history downloaded/)).toBeInTheDocument();
    await expectNoSeriousA11yViolations();

    // Invalid date range disables download and shows inline validation error.
    await user.type(within(changeSec).getByLabelText("From date (UTC)"), "2026-06-10");
    await user.type(within(changeSec).getByLabelText("To date (UTC)"), "2026-06-01");
    expect(
      within(changeSec).getByText("End date must be on or after start date"),
    ).toBeInTheDocument();
    expect(
      within(changeSec).getByRole("button", { name: "Download change history" }),
    ).toBeDisabled();

    // Fix date range and verify error toast on failure.
    await user.clear(within(changeSec).getByLabelText("To date (UTC)"));
    await user.type(within(changeSec).getByLabelText("To date (UTC)"), "2026-06-20");
    server.use(
      http.get(`${API}/changes/export`, () =>
        HttpResponse.json({ error: { code: "boom", message: "History failed" } }, { status: 500 }),
      ),
    );
    await user.click(within(changeSec).getByRole("button", { name: "Download change history" }));
    expect(
      await screen.findByText(/Could not export change history: History failed/),
    ).toBeInTheDocument();
  });
});
