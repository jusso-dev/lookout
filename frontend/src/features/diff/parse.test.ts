import {
  buildRows,
  collapseContext,
  firstChangedLine,
  parseUnifiedDiff,
  rowAt,
  type DiffLine,
} from "./parse";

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

describe("buildRows", () => {
  const diff = ["@@ -1,3 +1,4 @@", " a", "-b", "-c", "+B", "+C", "+D", " e"].join("\n");

  it("pairs removals with additions in split mode", () => {
    const rows = buildRows(parseUnifiedDiff(diff), "split", new Set());
    const pairs = rows.filter((r) => r.type === "pair");
    expect(pairs.map((p) => [p.left?.text ?? null, p.right?.text ?? null])).toEqual([
      ["a", "a"],
      ["b", "B"],
      ["c", "C"],
      [null, "D"],
      ["e", "e"],
    ]);
  });

  it("keeps one row per line in inline mode with unique keys", () => {
    const rows = buildRows(parseUnifiedDiff(diff), "inline", new Set());
    expect(rows.map((r) => r.type)).toEqual([
      "hunk",
      "line",
      "line",
      "line",
      "line",
      "line",
      "line",
      "line",
    ]);
    expect(new Set(rows.map((r) => r.key)).size).toBe(rows.length);
  });

  it("collapses long context and expands by key", () => {
    const ctx = Array.from({ length: 20 }, (_, i) => ` l${i}`);
    const p = parseUnifiedDiff(["@@ -1,21 +1,21 @@", ...ctx, "-x", "+y"].join("\n"));
    const rows = buildRows(p, "split", new Set());
    const collapsed = rows.find((r) => r.type === "collapsed");
    expect(collapsed).toMatchObject({ count: 17 });
    const open = buildRows(p, "split", new Set([collapsed!.key]));
    expect(open.some((r) => r.type === "collapsed")).toBe(false);
    expect(open.filter((r) => r.type === "pair")).toHaveLength(21);
  });
});

describe("rowAt", () => {
  it("binary-searches row starts", () => {
    const offsets = [0, 10, 20, 50, 60];
    expect(rowAt(offsets, 0)).toBe(0);
    expect(rowAt(offsets, 15)).toBe(1);
    expect(rowAt(offsets, 49)).toBe(2);
    expect(rowAt(offsets, 1000)).toBe(4);
    expect(rowAt([], 5)).toBe(0);
  });
});

describe("firstChangedLine", () => {
  it("prefers the first added line, else the first removed", () => {
    expect(firstChangedLine("@@ -1 +1 @@\n-old\n+new\n")).toBe("new");
    expect(firstChangedLine("@@ -1 +0,0 @@\n-gone\n")).toBe("gone");
    expect(firstChangedLine("")).toBe("");
  });
});
