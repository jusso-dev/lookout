import { collapseContext, parseUnifiedDiff, type DiffLine } from "./parse";

describe("parseUnifiedDiff", () => {
  it("parses headers, hunks, line numbers and counts", () => {
    const diff = [
      "--- a",
      "+++ b",
      "@@ -10,3 +10,4 @@ section",
      " same",
      "-old",
      "+new",
      "+extra",
      " tail",
      "\\ No newline at end of file",
    ].join("\n");
    const p = parseUnifiedDiff(diff);
    expect(p.headers).toEqual(["--- a", "+++ b"]);
    expect(p.hunks).toHaveLength(1);
    expect(p.hunks[0]?.section).toBe("section");
    expect(p.added).toBe(2);
    expect(p.removed).toBe(1);
    const lines = p.hunks[0]?.lines ?? [];
    expect(lines.map((l) => [l.kind, l.oldNo, l.newNo])).toEqual([
      ["context", 10, 10],
      ["del", 11, null],
      ["add", null, 11],
      ["add", null, 12],
      ["context", 12, 13],
      ["meta", null, null],
    ]);
  });

  it("handles diffs without hunk headers and CRLF", () => {
    const p = parseUnifiedDiff("-a\r\n+b\r\n c\r\n");
    expect(p.hunks).toHaveLength(1);
    expect(p.hunks[0]?.lines.map((l) => l.text)).toEqual(["a", "b", "c"]);
    expect(p.hunks[0]?.lines[1]?.newNo).toBe(1);
  });

  it("returns an empty result for empty input", () => {
    expect(parseUnifiedDiff("").totalLines).toBe(0);
  });

  it("keeps markup as literal text", () => {
    const p = parseUnifiedDiff("+<img src=x onerror=alert(1)>");
    expect(p.hunks[0]?.lines[0]?.text).toBe("<img src=x onerror=alert(1)>");
  });
});

describe("collapseContext", () => {
  const ctx = (n: number): DiffLine => ({ kind: "context", text: `c${n}`, oldNo: n, newNo: n });
  const add: DiffLine = { kind: "add", text: "x", oldNo: null, newNo: 99 };

  it("collapses long unchanged runs but keeps context around changes", () => {
    const lines = [
      ...Array.from({ length: 20 }, (_, i) => ctx(i)),
      add,
      ...Array.from({ length: 20 }, (_, i) => ctx(i + 20)),
    ];
    const rows = collapseContext(lines, 3, 4);
    const collapsed = rows.filter((r) => r.type === "collapsed");
    expect(collapsed).toHaveLength(2);
    // Leading run: all but last 3 hidden. Trailing run: all but first 3 hidden.
    expect(collapsed[0]?.type === "collapsed" && collapsed[0].lines).toHaveLength(17);
    expect(collapsed[1]?.type === "collapsed" && collapsed[1].lines).toHaveLength(17);
    expect(rows.filter((r) => r.type === "line")).toHaveLength(7);
  });

  it("does not collapse short runs", () => {
    const lines = [ctx(1), ctx(2), add, ctx(3)];
    expect(collapseContext(lines).every((r) => r.type === "line")).toBe(true);
  });
});
