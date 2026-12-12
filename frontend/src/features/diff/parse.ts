export type DiffLineKind = "add" | "del" | "context" | "meta";

export interface DiffLine {
  kind: DiffLineKind;
  /** Line text without the leading +, - or space marker. */
  text: string;
  oldNo: number | null;
  newNo: number | null;
}

export interface DiffHunk {
  header: string;
  /** Optional section text after the second @@. */
  section: string;
  lines: DiffLine[];
}

export interface ParsedDiff {
  /** File header lines (diff --git, ---, +++, index). Shown muted, not as content. */
  headers: string[];
  hunks: DiffHunk[];
  added: number;
  removed: number;
  totalLines: number;
}

const HUNK_RE = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@ ?(.*)$/;

/**
 * Parse unified diff text. Tolerates diffs with no file headers and with no
 * hunk headers at all (then line numbers start at 1). Output is plain data;
 * the renderer only ever puts `text` into text nodes.
 */
export function parseUnifiedDiff(input: string): ParsedDiff {
  const result: ParsedDiff = { headers: [], hunks: [], added: 0, removed: 0, totalLines: 0 };
  if (!input) return result;

  const rawLines = input.replace(/\r\n?/g, "\n").split("\n");
  if (rawLines.length > 0 && rawLines[rawLines.length - 1] === "") rawLines.pop();

  let current: DiffHunk | null = null;
  let oldNo = 1;
  let newNo = 1;
  let inPreamble = true;

  const ensureHunk = (): DiffHunk => {
    if (!current) {
      current = { header: "", section: "", lines: [] };
      result.hunks.push(current);
    }
    return current;
  };

  for (const raw of rawLines) {
    const hunkMatch = HUNK_RE.exec(raw);
    if (hunkMatch) {
      inPreamble = false;
      oldNo = Number(hunkMatch[1]);
      newNo = Number(hunkMatch[3]);
      current = { header: raw, section: hunkMatch[5] ?? "", lines: [] };
      result.hunks.push(current);
      continue;
    }

    if (
      inPreamble &&
      (raw.startsWith("diff ") ||
        raw.startsWith("index ") ||
        raw.startsWith("--- ") ||
        raw.startsWith("+++ "))
    ) {
      result.headers.push(raw);
      continue;
    }
    inPreamble = false;

    const hunk = ensureHunk();
    const marker = raw.charAt(0);
    const text = raw.slice(1);
    if (marker === "+") {
      hunk.lines.push({ kind: "add", text, oldNo: null, newNo: newNo++ });
      result.added++;
    } else if (marker === "-") {
      hunk.lines.push({ kind: "del", text, oldNo: oldNo++, newNo: null });
      result.removed++;
    } else if (marker === "\\") {
      hunk.lines.push({ kind: "meta", text: raw, oldNo: null, newNo: null });
    } else {
      // " " context, or an unmarked line from a lenient producer.
      hunk.lines.push({
        kind: "context",
        text: marker === " " ? text : raw,
        oldNo: oldNo++,
        newNo: newNo++,
      });
    }
    result.totalLines++;
  }
  return result;
}

export type DiffRow =
  | { type: "line"; line: DiffLine; key: string }
  | { type: "collapsed"; lines: DiffLine[]; key: string };

/**
 * Collapse runs of unchanged context longer than `2 * keep + minHidden`,
 * keeping `keep` lines either side of each change.
 */
export function collapseContext(
  lines: DiffLine[],
  keep = 3,
  minHidden = 4,
  keyPrefix = "",
): DiffRow[] {
  const rows: DiffRow[] = [];
  let i = 0;
  while (i < lines.length) {
    const line = lines[i];
    if (!line) break;
    if (line.kind !== "context") {
      rows.push({ type: "line", line, key: `${keyPrefix}${i}` });
      i++;
      continue;
    }
    let j = i;
    while (j < lines.length && lines[j]?.kind === "context") j++;
    const run = lines.slice(i, j);
    const atStart = i === 0;
    const atEnd = j === lines.length;
    const head = atStart ? 0 : keep;
    const tail = atEnd ? 0 : keep;
    if (run.length - head - tail >= minHidden) {
      run.slice(0, head).forEach((l, k) => {
        rows.push({ type: "line", line: l, key: `${keyPrefix}${i + k}` });
      });
      rows.push({
        type: "collapsed",
        lines: run.slice(head, run.length - tail),
        key: `${keyPrefix}c${i + head}`,
      });
      run.slice(run.length - tail).forEach((l, k) => {
        const idx = j - tail + k;
        rows.push({ type: "line", line: l, key: `${keyPrefix}${idx}` });
      });
    } else {
      run.forEach((l, k) => {
        rows.push({ type: "line", line: l, key: `${keyPrefix}${i + k}` });
      });
    }
    i = j;
  }
  return rows;
}

export type DiffMode = "inline" | "split";

/** One rendered row. Pure data, so the windowing maths can be tested. */
export type ViewRow =
  | { type: "hunk"; key: string; header: string }
  | { type: "collapsed"; key: string; count: number }
  /** Inline mode, or a full-width note in split mode. */
  | { type: "line"; key: string; line: DiffLine }
  /** Split mode: old on the left, new on the right; either side may be empty. */
  | { type: "pair"; key: string; left: DiffLine | null; right: DiffLine | null };

/**
 * Pair a run of lines for side-by-side view: context sits on both sides,
 * a block of removals lines up with the block of additions that follows it.
 */
export function pairLines(
  lines: readonly { line: DiffLine; key: string }[],
): Extract<ViewRow, { type: "pair" | "line" }>[] {
  const out: Extract<ViewRow, { type: "pair" | "line" }>[] = [];
  let i = 0;
  while (i < lines.length) {
    const cur = lines[i];
    if (!cur) break;
    if (cur.line.kind === "context") {
      out.push({ type: "pair", key: cur.key, left: cur.line, right: cur.line });
      i++;
      continue;
    }
    if (cur.line.kind === "meta") {
      out.push({ type: "line", key: cur.key, line: cur.line });
      i++;
      continue;
    }
    const dels: { line: DiffLine; key: string }[] = [];
    for (let d = lines[i]; d?.line.kind === "del"; d = lines[++i]) dels.push(d);
    const adds: { line: DiffLine; key: string }[] = [];
    for (let a = lines[i]; a?.line.kind === "add"; a = lines[++i]) adds.push(a);
    const n = Math.max(dels.length, adds.length);
    for (let k = 0; k < n; k++) {
      const d = dels[k];
      const a = adds[k];
      out.push({
        type: "pair",
        key: d?.key ?? a?.key ?? `${i}:${k}`,
        left: d?.line ?? null,
        right: a?.line ?? null,
      });
    }
  }
  return out;
}

/**
 * Flatten a parsed diff into display rows for a mode, with unchanged runs
 * collapsed unless their key is in `expanded`.
 */
export function buildRows(
  parsed: ParsedDiff,
  mode: DiffMode,
  expanded: ReadonlySet<string>,
): ViewRow[] {
  const rows: ViewRow[] = [];
  parsed.hunks.forEach((h, hi) => {
    if (h.header) rows.push({ type: "hunk", key: `h${hi}`, header: h.header });
    let pending: { line: DiffLine; key: string }[] = [];
    const flush = () => {
      if (pending.length === 0) return;
      if (mode === "split") rows.push(...pairLines(pending));
      else for (const p of pending) rows.push({ type: "line", key: p.key, line: p.line });
      pending = [];
    };
    for (const r of collapseContext(h.lines, 3, 4, `${hi}:`)) {
      if (r.type === "line") {
        pending.push({ line: r.line, key: r.key });
      } else if (expanded.has(r.key)) {
        r.lines.forEach((line, k) => pending.push({ line, key: `${r.key}-${k}` }));
      } else {
        flush();
        rows.push({ type: "collapsed", key: r.key, count: r.lines.length });
      }
    }
    flush();
  });
  return rows;
}

/** Index of the row containing pixel offset `y`, given cumulative row starts. */
export function rowAt(offsets: readonly number[], y: number): number {
  let lo = 0;
  let hi = offsets.length - 1;
  while (lo < hi) {
    const mid = (lo + hi + 1) >> 1;
    if ((offsets[mid] ?? 0) <= y) lo = mid;
    else hi = mid - 1;
  }
  return Math.max(0, lo);
}

/** Text of the first added (else removed) line, for suggestions. */
export function firstChangedLine(diff: string): string {
  const p = parseUnifiedDiff(diff);
  let removed = "";
  for (const h of p.hunks) {
    for (const l of h.lines) {
      if (l.kind === "add") return l.text;
      if (l.kind === "del" && !removed) removed = l.text;
    }
  }
  return removed;
}
