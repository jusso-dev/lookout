import type { ChangeSummary } from "../../api/types";
import { Badge } from "../../components/Badge";
import { Link } from "../../components/Link";
import { SeverityBadge } from "../../components/SeverityBadge";
import { Table, type Column } from "../../components/Table";
import { Time } from "../../components/Time";

export interface ChangeTableProps {
  caption: string;
  changes: readonly ChangeSummary[];
  /** Show which watch each change belongs to (cross-watch queue). */
  showWatch?: boolean;
}

function lineCounts(c: ChangeSummary) {
  if (c.added_lines === undefined && c.removed_lines === undefined) return null;
  return (
    <span className="mono">
      <span className="diff-count-add">+{c.added_lines ?? 0}</span>{" "}
      <span className="diff-count-del">-{c.removed_lines ?? 0}</span>
    </span>
  );
}

export function ChangeTable({ caption, changes, showWatch = false }: ChangeTableProps) {
  const columns: Column<ChangeSummary>[] = [
    {
      key: "when",
      label: "Detected",
      header: "Detected",
      rowHeader: true,
      cell: (c) => (
        <Link to={`/changes/${c.id}`} className="change-link">
          <Time value={c.created_at} />
        </Link>
      ),
    },
    ...(showWatch
      ? [
          {
            key: "watch",
            label: "Watch",
            header: "Watch",
            cell: (c: ChangeSummary) => (
              <Link to={`/watches/${c.watch_id}`}>{c.watch_name ?? c.watch_url ?? "Watch"}</Link>
            ),
          },
        ]
      : []),
    {
      key: "severity",
      label: "Severity",
      header: "Severity",
      cell: (c) => <SeverityBadge severity={c.severity} />,
    },
    {
      key: "lines",
      label: "Lines",
      header: "Lines",
      cell: (c) => lineCounts(c) ?? <span className="muted">-</span>,
    },
    {
      key: "review",
      label: "Review",
      header: "Review",
      cell: (c) =>
        c.reviewed_at ? (
          <Badge tone="neutral">reviewed</Badge>
        ) : (
          <Badge tone="warning">needs review</Badge>
        ),
    },
  ];
  return (
    <Table
      caption={caption}
      captionHidden
      columns={columns}
      rows={changes}
      rowKey={(c) => c.id}
      rowClassName={(c) => (c.reviewed_at ? undefined : "unreviewed-row")}
    />
  );
}
