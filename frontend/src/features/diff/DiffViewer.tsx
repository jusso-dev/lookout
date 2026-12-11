import {
  useCallback,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { Button } from "../../components/Button";
import { EmptyState } from "../../components/EmptyState";
import { readDiffMode, writeDiffMode } from "./mode";
import {
  buildRows,
  parseUnifiedDiff,
  rowAt,
  type DiffLine,
  type DiffMode,
  type ViewRow,
} from "./parse";
import "./diff.css";

/** Above this many rows only the visible window is drawn. */
export const VIRTUALIZE_AT = 400;
export const LARGE_DIFF_WARNING = 20000;
/** Rows drawn above and below the visible window. */
const OVERSCAN = 40;
/** Fallback sizes (CSS px) until real rows are measured, and in jsdom. */
const DEFAULT_LINE_PX = 19;
const DEFAULT_COLLAPSED_PX = 34;
const DEFAULT_HUNK_PX = 27;
const DEFAULT_VIEWPORT_PX = 640;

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

function LineText({ line }: { line: DiffLine }) {
  return (
    <>
      <span className="visually-hidden">{KIND_LABEL[line.kind]}: </span>
      <span className="diff-marker" aria-hidden="true">
        {MARKER[line.kind]}
      </span>
      {line.text}
    </>
  );
}

function SideCells({ line, side }: { line: DiffLine | null; side: "old" | "new" }) {
  if (!line) {
    return (
      <>
        <td className="diff-no diff-empty" />
        <td className="diff-text diff-empty">
          <span className="visually-hidden">{side === "old" ? "No old line" : "No new line"}</span>
        </td>
      </>
    );
  }
  const n = side === "old" ? line.oldNo : line.newNo;
  return (
    <>
      <td className={`diff-no diff-${line.kind}`}>{n ?? ""}</td>
      <td className={`diff-text diff-${line.kind}`}>
        <LineText line={line} />
      </td>
    </>
  );
}

export interface DiffViewerProps {
  diff: string;
  /** Accessible name for the scroll region. */
  label?: string;
}

/**
 * Unified diff in inline or side-by-side layout. All diff text goes into
 * React text nodes, so markup in a defaced page shows as literal characters
 * and never executes. Long unchanged runs collapse; long diffs are windowed
 * so a 5,000-line diff scrolls smoothly.
 */
export function DiffViewer({ diff, label = "Diff" }: DiffViewerProps) {
  const parsed = useMemo(() => parseUnifiedDiff(diff), [diff]);
  const [mode, setModeState] = useState<DiffMode>(readDiffMode);
  const [expanded, setExpanded] = useState<Set<string>>(() => new Set());
  const [renderAll, setRenderAll] = useState(false);
  const rows = useMemo(() => buildRows(parsed, mode, expanded), [parsed, mode, expanded]);
  const radioName = useId();

  const setMode = (m: DiffMode) => {
    setModeState(m);
    writeDiffMode(m);
  };
  const expand = useCallback((key: string) => {
    setExpanded((prev) => new Set(prev).add(key));
  }, []);

  if (parsed.totalLines === 0) {
    return (
      <EmptyState title="No line changes">
        The diff is empty. The change may only affect whitespace or ignored content.
      </EmptyState>
    );
  }

  const windowed = !renderAll && rows.length > VIRTUALIZE_AT;
  const cols = mode === "split" ? 4 : 3;

  return (
    <div className="diff">
      <div className="diff-toolbar">
        <p className="diff-summary">
          <span className="diff-count-add">+{parsed.added} added</span>
          <span className="diff-count-del">-{parsed.removed} removed</span>
          {parsed.totalLines > LARGE_DIFF_WARNING ? (
            <span className="diff-warning">
              Large diff ({parsed.totalLines.toLocaleString()} lines).
            </span>
          ) : null}
        </p>
        <fieldset className="segmented">
          <legend className="visually-hidden">Diff layout</legend>
          {(["inline", "split"] as const).map((m) => (
            <label key={m} className="segmented-option">
              <input
                type="radio"
                name={radioName}
                value={m}
                checked={mode === m}
                onChange={() => {
                  setMode(m);
                }}
              />
              <span>{m === "inline" ? "Inline" : "Side by side"}</span>
            </label>
          ))}
        </fieldset>
      </div>
      {parsed.headers.length > 0 ? (
        <pre className="diff-headers">{parsed.headers.join("\n")}</pre>
      ) : null}
      <DiffTable
        rows={rows}
        mode={mode}
        cols={cols}
        windowed={windowed}
        label={label}
        caption={`${label}: ${parsed.added} lines added, ${parsed.removed} lines removed`}
        onExpand={expand}
      />
      {windowed ? (
        <p className="muted diff-note">
          Only the lines in view are drawn, so browser find will not see the rest.{" "}
          <Button
            size="sm"
            variant="ghost"
            onClick={() => {
              setRenderAll(true);
            }}
          >
            Draw every line
          </Button>
        </p>
      ) : null}
    </div>
  );
}

interface DiffTableProps {
  rows: ViewRow[];
  mode: DiffMode;
  cols: number;
  windowed: boolean;
  label: string;
  caption: string;
  onExpand: (key: string) => void;
}

function DiffTable({ rows, mode, cols, windowed, label, caption, onExpand }: DiffTableProps) {
  const scrollRef = useRef<HTMLDivElement>(null);
  const [scrollTop, setScrollTop] = useState(0);
  const [viewport, setViewport] = useState(DEFAULT_VIEWPORT_PX);
  const [sizes, setSizes] = useState({
    line: DEFAULT_LINE_PX,
    hunk: DEFAULT_HUNK_PX,
    collapsed: DEFAULT_COLLAPSED_PX,
  });
  const frame = useRef(0);

  const offsets = useMemo(() => {
    if (!windowed) return [];
    const out = new Array<number>(rows.length + 1);
    let y = 0;
    rows.forEach((r, i) => {
      out[i] = y;
      y += r.type === "collapsed" ? sizes.collapsed : r.type === "hunk" ? sizes.hunk : sizes.line;
    });
    out[rows.length] = y;
    return out;
  }, [rows, windowed, sizes]);

  // Measure real row heights once rows exist, so zoom and font settings
  // keep the spacer maths exact.
  useLayoutEffect(() => {
    const el = scrollRef.current;
    if (!windowed || !el) return;
    if (el.clientHeight > 0) setViewport(el.clientHeight);
    const measure = (sel: string, fallback: number) => {
      const h = el.querySelector<HTMLElement>(sel)?.getBoundingClientRect().height;
      return h && h > 0 ? h : fallback;
    };
    setSizes((s) => {
      const next = {
        line: measure("tr.diff-line, tr.diff-pair", s.line),
        hunk: measure("tr.diff-hunk", s.hunk),
        collapsed: measure("tr.diff-collapsed", s.collapsed),
      };
      return next.line === s.line && next.hunk === s.hunk && next.collapsed === s.collapsed
        ? s
        : next;
    });
  }, [windowed, rows]);

  let start = 0;
  let end = rows.length;
  if (windowed) {
    start = Math.max(0, rowAt(offsets, scrollTop) - OVERSCAN);
    end = Math.min(rows.length, rowAt(offsets, scrollTop + viewport) + OVERSCAN + 1);
  }
  const topPad = windowed ? (offsets[start] ?? 0) : 0;
  const bottomPad = windowed ? (offsets[rows.length] ?? 0) - (offsets[end] ?? 0) : 0;

  const body: ReactNode[] = [];
  // Spacer heights are set through the CSSOM (React's style prop), which a
  // CSP without 'unsafe-inline' allows.
  if (topPad > 0) {
    body.push(
      <tr key="pad-top" aria-hidden="true" className="diff-pad" style={{ height: topPad }}>
        <td colSpan={cols} />
      </tr>,
    );
  }
  for (let i = start; i < end; i++) {
    const row = rows[i];
    if (!row) continue;
    const rowIndex = windowed ? i + 2 : undefined; // +1 for 1-based, +1 for the header row
    if (row.type === "hunk") {
      body.push(
        <tr key={row.key} className="diff-row diff-hunk" aria-rowindex={rowIndex}>
          <td colSpan={cols}>{row.header}</td>
        </tr>,
      );
    } else if (row.type === "collapsed") {
      body.push(
        <tr key={row.key} className="diff-collapsed" aria-rowindex={rowIndex}>
          <td colSpan={cols}>
            <Button
              size="sm"
              variant="ghost"
              onClick={() => {
                onExpand(row.key);
              }}
            >
              Show {row.count} unchanged lines
            </Button>
          </td>
        </tr>,
      );
    } else if (row.type === "line") {
      const l = row.line;
      body.push(
        <tr key={row.key} className={`diff-row diff-line diff-${l.kind}`} aria-rowindex={rowIndex}>
          {mode === "split" ? (
            <td colSpan={cols} className="diff-text">
              <LineText line={l} />
            </td>
          ) : (
            <>
              <td className="diff-no" aria-label={l.oldNo === null ? "no old line" : undefined}>
                {l.oldNo ?? ""}
              </td>
              <td className="diff-no" aria-label={l.newNo === null ? "no new line" : undefined}>
                {l.newNo ?? ""}
              </td>
              <td className="diff-text">
                <LineText line={l} />
              </td>
            </>
          )}
        </tr>,
      );
    } else {
      body.push(
        <tr key={row.key} className="diff-row diff-pair" aria-rowindex={rowIndex}>
          <SideCells line={row.left} side="old" />
          <SideCells line={row.right} side="new" />
        </tr>,
      );
    }
  }
  if (bottomPad > 0) {
    body.push(
      <tr key="pad-bottom" aria-hidden="true" className="diff-pad" style={{ height: bottomPad }}>
        <td colSpan={cols} />
      </tr>,
    );
  }

  return (
    // Keyboard users need focus on the scroll region to scroll it.
    <div
      ref={scrollRef}
      className={windowed ? "diff-scroll diff-scroll-windowed" : "diff-scroll"}
      // eslint-disable-next-line jsx-a11y/no-noninteractive-tabindex
      tabIndex={0}
      role="region"
      aria-label={label}
      onScroll={
        windowed
          ? (e) => {
              const top = e.currentTarget.scrollTop;
              cancelAnimationFrame(frame.current);
              frame.current = requestAnimationFrame(() => {
                setScrollTop(top);
              });
            }
          : undefined
      }
    >
      <table
        className={`diff-table diff-table-${mode}`}
        aria-rowcount={windowed ? rows.length + 1 : undefined}
      >
        <caption className="visually-hidden">{caption}</caption>
        <thead className="visually-hidden">
          {mode === "split" ? (
            <tr aria-rowindex={windowed ? 1 : undefined}>
              <th scope="col">Old line</th>
              <th scope="col">Old content</th>
              <th scope="col">New line</th>
              <th scope="col">New content</th>
            </tr>
          ) : (
            <tr aria-rowindex={windowed ? 1 : undefined}>
              <th scope="col">Old line</th>
              <th scope="col">New line</th>
              <th scope="col">Content</th>
            </tr>
          )}
        </thead>
        <tbody>{body}</tbody>
      </table>
    </div>
  );
}
