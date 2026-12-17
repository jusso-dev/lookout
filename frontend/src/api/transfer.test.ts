import { http, HttpResponse } from "msw";
import {
  downloadImportReport,
  exportChangeHistory,
  exportWorkspace,
  parseTransferError,
  triggerBrowserDownload,
  uploadImportFile,
} from "./transfer";
import { API } from "../test/handlers";
import { db, seedDefault } from "../test/db";
import { makeImportReport } from "../test/fixtures";
import { server } from "../test/server";

describe("parseTransferError", () => {
  it("parses legacy { error: { code, message, details } } payloads", () => {
    const err = parseTransferError(
      422,
      JSON.stringify({
        error: {
          code: "invalid_import",
          message: "not a lookout-export file",
          details: { fields: { content: "bad" } },
        },
      }),
      "req-1",
    );
    expect(err.status).toBe(422);
    expect(err.code).toBe("invalid_import");
    expect(err.message).toBe("not a lookout-export file");
    expect(err.fieldErrors()).toEqual({ content: "bad" });
    expect(err.requestId).toBe("req-1");
  });

  it("parses RFC 9457 application/problem+json payloads", () => {
    const err = parseTransferError(
      413,
      JSON.stringify({
        type: "https://lookout.example/problems/payload_too_large",
        title: "Payload Too Large",
        status: 413,
        detail: "imports are limited to 52428800 bytes",
        fields: { file: "too big" },
      }),
      "req-2",
    );
    expect(err.status).toBe(413);
    expect(err.code).toBe("payload_too_large");
    expect(err.message).toBe("imports are limited to 52428800 bytes");
    expect(err.fieldErrors()).toEqual({ file: "too big" });
  });

  it("falls back for non-JSON error responses", () => {
    const err = parseTransferError(502, "Bad Gateway", "req-3");
    expect(err.code).toBe("http_502");
    expect(err.message).toContain("502");
  });
});

describe("transfer API helpers", () => {
  it("exports workspace with include query and filename", async () => {
    seedDefault();
    const res = await exportWorkspace("/api/v1", ["watches", "tags"]);
    expect(res.filename).toMatch(/^lookout-export-.*\.json$/);
    expect(res.blob.size).toBeGreaterThan(0);
  });

  it("exports change history as CSV and JSON with filters", async () => {
    seedDefault();
    const csvRes = await exportChangeHistory("/api/v1", {
      format: "csv",
      watchId: db.watches[0]?.id,
      since: "2026-01-01T00:00:00Z",
      until: "2026-12-31T23:59:59Z",
      includeDiff: true,
    });
    expect(csvRes.filename).toMatch(/^lookout-changes-.*\.csv$/);
    expect(csvRes.blob.size).toBeGreaterThan(0);

    const jsonRes = await exportChangeHistory("/api/v1", {
      format: "json",
      reviewed: false,
      includeDiff: false,
    });
    expect(jsonRes.filename).toMatch(/^lookout-changes-.*\.json$/);
    expect(jsonRes.blob.size).toBeGreaterThan(0);

    server.use(
      http.get(`${API}/changes/export`, () =>
        HttpResponse.json(
          { error: { code: "invalid_query", message: "bad date range" } },
          { status: 400 },
        ),
      ),
    );
    await expect(exportChangeHistory("/api/v1", { format: "csv" })).rejects.toMatchObject({
      status: 400,
      code: "invalid_query",
    });

    server.use(http.get(`${API}/changes/export`, () => HttpResponse.error()));
    await expect(exportChangeHistory("/api/v1", { format: "json" })).rejects.toMatchObject({
      status: 0,
      code: "network_error",
    });
  });

  it("uploads an import file with CSRF token and retries once on csrf_failed", async () => {
    let attempts = 0;
    const seenTokens: (string | null)[] = [];
    server.use(
      http.post(`${API}/import`, ({ request }) => {
        attempts += 1;
        seenTokens.push(request.headers.get("X-CSRF-Token"));
        if (attempts === 1) {
          return HttpResponse.json(
            { error: { code: "csrf_failed", message: "bad csrf" } },
            { status: 403 },
          );
        }
        return HttpResponse.json(makeImportReport({ dry_run: true }), { status: 200 });
      }),
    );
    const report = await uploadImportFile(
      "/api/v1",
      "lookout",
      JSON.stringify({ format: "lookout-export", schema_version: 1, watches: [] }),
      { dryRun: true, conflictPolicy: "skip" },
    );
    expect(attempts).toBe(2);
    expect(report.dry_run).toBe(true);
    expect(seenTokens).toEqual(["csrf-test-token", "csrf-test-token"]);
  });

  it("downloads an import job report attachment", async () => {
    const job = makeImportReport();
    db.importJobs = [job];
    const res = await downloadImportReport("/api/v1", job.id);
    expect(res.filename).toBe(`lookout-import-${job.id}.json`);
    expect(res.blob.size).toBeGreaterThan(0);
  });

  it("handles HTTP errors and network failures across export, upload, and report download", async () => {
    server.use(
      http.get(`${API}/export`, () =>
        HttpResponse.json(
          { error: { code: "invalid_query", message: "unknown section" } },
          { status: 400 },
        ),
      ),
      http.get(`${API}/import/jobs/:id`, () => HttpResponse.error()),
      http.post(`${API}/import/changedetection`, () => HttpResponse.error()),
    );
    await expect(exportWorkspace("/api/v1", ["watches"])).rejects.toMatchObject({
      status: 400,
      code: "invalid_query",
    });
    await expect(downloadImportReport("/api/v1", "missing")).rejects.toMatchObject({
      status: 0,
      code: "network_error",
    });
    await expect(
      uploadImportFile("/api/v1", "changedetection", new Blob(["{}"]), {
        dryRun: true,
        conflictPolicy: "skip",
      }),
    ).rejects.toMatchObject({ status: 0, code: "network_error" });
  });

  it("triggers a browser download when URL.createObjectURL is available", () => {
    const createSpy = vi.spyOn(URL, "createObjectURL").mockReturnValue("blob:test");
    const revokeSpy = vi.spyOn(URL, "revokeObjectURL").mockImplementation(() => undefined);
    const clickSpy = vi
      .spyOn(HTMLAnchorElement.prototype, "click")
      .mockImplementation(() => undefined);
    triggerBrowserDownload(new Blob(["{}"], { type: "application/json" }), "export.json");
    expect(createSpy).toHaveBeenCalledOnce();
    expect(clickSpy).toHaveBeenCalledOnce();
    expect(revokeSpy).toHaveBeenCalledWith("blob:test");
  });
});
