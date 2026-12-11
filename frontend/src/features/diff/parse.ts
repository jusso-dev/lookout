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
