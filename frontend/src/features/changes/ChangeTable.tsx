import type { ChangeSummary } from "../../api/types";
import { Badge } from "../../components/Badge";
import { Link } from "../../components/Link";
import { SeverityBadge } from "../../components/SeverityBadge";
import { Table, type Column } from "../../components/Table";
import { Time } from "../../components/Time";
import { formatNumber, t } from "../../i18n";

export interface ChangeTableProps {
  caption: string;
  changes: readonly ChangeSummary[];
  /** Show which watch each change belongs to (cross-watch queue). */
  showWatch?: boolean;
}

function lineCounts(c: ChangeSummary) {
  return (
    <span className="mono">
      <span className="diff-count-add">+{formatNumber(c.added_lines)}</span>{" "}
      <span className="diff-count-del">-{formatNumber(c.removed_lines)}</span>
    </span>
  );
}

export function ChangeTable({ caption, changes, showWatch = false }: ChangeTableProps) {
  const columns: Column<ChangeSummary>[] = [
    {
      key: "when",
      label: t("changeTable.colDetected"),
      header: t("changeTable.colDetected"),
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
            label: t("changeTable.colWatch"),
            header: t("changeTable.colWatch"),
            cell: (c: ChangeSummary) => (
              <Link to={`/watches/${c.watch_id}`}>
                {c.watch_name.trim() || c.watch_url || t("changeTable.watchFallback")}
              </Link>
            ),
          },
        ]
      : []),
    {
      key: "severity",
      label: t("common.severity"),
      header: t("common.severity"),
      cell: (c) => <SeverityBadge severity={c.severity} />,
    },
    {
      key: "lines",
      label: t("changeTable.colLines"),
      header: t("changeTable.colLines"),
      cell: (c) => lineCounts(c),
    },
    {
      key: "review",
      label: t("changeTable.colReview"),
      header: t("changeTable.colReview"),
      cell: (c) =>
        c.reviewed_at ? (
          <Badge tone="neutral">{t("changeTable.reviewed")}</Badge>
        ) : (
          <Badge tone="warning">{t("changeTable.needsReview")}</Badge>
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
