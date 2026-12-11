import { PREVIEW_CSP, previewDocument } from "./preview";
import { suggestSelector } from "./suggest";

describe("previewDocument", () => {
  it("puts a script-blocking CSP before any snapshot content", () => {
    const doc = previewDocument("<script>alert(1)</script>");
    expect(doc.indexOf("Content-Security-Policy")).toBeLessThan(doc.indexOf("<script>"));
    expect(PREVIEW_CSP).toContain("default-src 'none'");
    expect(PREVIEW_CSP).not.toContain("script-src");
    expect(PREVIEW_CSP).toContain("form-action 'none'");
  });
});

describe("suggestSelector", () => {
  it("uses an id, then a class, else nothing", () => {
    expect(suggestSelector('<div id="clock" class="x">')).toBe("#clock");
    expect(suggestSelector('<span class="counter big">')).toBe(".counter");
    expect(suggestSelector("plain text")).toBe("");
  });
});
