import { useMemo, useState } from "react";
import { Button } from "../../components/Button";
import { EmptyState } from "../../components/EmptyState";
import { collapseContext, parseUnifiedDiff, type DiffLine, type DiffRow } from "./parse";
import "./diff.css";

/** Render at most this many rows before asking the user to show the rest. */
export const INITIAL_ROW_LIMIT = 2000;
export const LARGE_DIFF_WARNING = 20000;

const KIND_LABEL: Record<DiffLine["kind"], string> = {
  add: "Added",
  del: "Removed",
  context: "Unchanged",
  meta: "Note",
};

const MARKER: Record<DiffLine["kind"], string> = {
  add: "+",
  del: "-",
  context: " ",
  meta: "",
};

function LineRow({ line }: { line: DiffLine }) {
  return (
    <tr className={`diff-line diff-${line.kind}`}>
      <td className="diff-no" aria-label={line.oldNo === null ? "no old line" : undefined}>
        {line.oldNo ?? ""}
      </td>
      <td className="diff-no" aria-label={line.newNo === null ? "no new line" : undefined}>
        {line.newNo ?? ""}
      </td>
      <td className="diff-text">
        <span className="visually-hidden">{KIND_LABEL[line.kind]}: </span>
        <span className="diff-marker" aria-hidden="true">
          {MARKER[line.kind]}
        </span>
        {line.text}
      </td>
    </tr>
  );
}

export interface DiffViewerProps {
  diff: string;
  /** Accessible name for the scroll region. */
  label?: string;
}

/**
 * Inline unified diff. All diff text goes into React text nodes, so markup
 * in a defaced page shows as literal characters and never executes.
 */
export function DiffViewer({ diff, label = "Diff" }: DiffViewerProps) {
  const parsed = useMemo(() => parseUnifiedDiff(diff), [diff]);
  const [expanded, setExpanded] = useState<Set<string>>(() => new Set());
  const [showAll, setShowAll] = useState(false);

  const rows = useMemo(() => {
    const out: (DiffRow | { type: "hunk"; header: string; key: string })[] = [];
    parsed.hunks.forEach((h, hi) => {
      if (h.header) out.push({ type: "hunk", header: h.header, key: `h${hi}` });
      out.push(...collapseContext(h.lines, 3, 4, `${hi}:`));
    });
    return out;
  }, [parsed]);

  if (parsed.totalLines === 0) {
    return (
      <EmptyState title="No line changes">
        The diff is empty. The change may only affect whitespace or ignored content.
      </EmptyState>
    );
  }

  const limit = showAll ? Infinity : INITIAL_ROW_LIMIT;
  let rendered = 0;
  const body: React.ReactNode[] = [];
  for (const row of rows) {
    if (rendered >= limit) break;
    if (row.type === "hunk") {
      body.push(
        <tr key={row.key} className="diff-hunk">
          <td colSpan={3}>{row.header}</td>
        </tr>,
      );
      rendered++;
    } else if (row.type === "line") {
      body.push(<LineRow key={row.key} line={row.line} />);
      rendered++;
    } else if (expanded.has(row.key)) {
      for (const [k, l] of row.lines.entries()) {
        if (rendered >= limit) break;
        body.push(<LineRow key={`${row.key}-${k}`} line={l} />);
        rendered++;
      }
    } else {
      body.push(
        <tr key={row.key} className="diff-collapsed">
          <td colSpan={3}>
            <Button
              size="sm"
              variant="ghost"
              onClick={() => {
                setExpanded((prev) => new Set(prev).add(row.key));
              }}
            >
              Show {row.lines.length} unchanged lines
            </Button>
          </td>
        </tr>,
      );
      rendered++;
    }
  }
  const truncated = rendered >= limit && !showAll && rows.length > INITIAL_ROW_LIMIT;

  return (
    <div className="diff">
      <p className="diff-summary">
        <span className="diff-count-add">+{parsed.added} added</span>
        <span className="diff-count-del">-{parsed.removed} removed</span>
        {parsed.totalLines > LARGE_DIFF_WARNING ? (
          <span className="diff-warning">
            Large diff ({parsed.totalLines.toLocaleString()} lines). Rendering may be slow.
          </span>
        ) : null}
      </p>
      {parsed.headers.length > 0 ? (
        <pre className="diff-headers">{parsed.headers.join("\n")}</pre>
      ) : null}
      {/* Keyboard users need focus on the scroll region to scroll it. */}
      {/* eslint-disable-next-line jsx-a11y/no-noninteractive-tabindex */}
      <div className="diff-scroll" tabIndex={0} role="region" aria-label={label}>
        <table className="diff-table">
          <caption className="visually-hidden">
            {label}: {parsed.added} lines added, {parsed.removed} lines removed
          </caption>
          <thead className="visually-hidden">
            <tr>
              <th scope="col">Old line</th>
              <th scope="col">New line</th>
              <th scope="col">Content</th>
            </tr>
          </thead>
          <tbody>{body}</tbody>
        </table>
      </div>
      {truncated ? (
        <div className="diff-more">
          <Button
            onClick={() => {
              setShowAll(true);
            }}
          >
            Show the remaining diff
          </Button>
        </div>
      ) : null}
    </div>
  );
}
