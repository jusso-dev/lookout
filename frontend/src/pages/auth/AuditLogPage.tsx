import { useState } from "react";
import type { AuditEntry } from "../../api/types";
import { Badge } from "../../components/Badge";
import { Button } from "../../components/Button";
import { EmptyState } from "../../components/EmptyState";
import { ErrorState } from "../../components/ErrorState";
import { Input } from "../../components/Input";
import { Link } from "../../components/Link";
import { PageHeader } from "../../components/PageHeader";
import { Select } from "../../components/Select";
import { Skeleton } from "../../components/Skeleton";
import { Table } from "../../components/Table";
import { Time } from "../../components/Time";
import { useAuditLog } from "../../features/auth/hooks";
import { isOwner, useCurrentSession } from "../../features/auth/session-context";
import { t, type MessageKey } from "../../i18n";
import { useDocumentTitle } from "../../lib/useDocumentTitle";

const PAGE_SIZE = 50;

const ALL = "__all__";

const ACTION_VALUES = [
  "auth.setup",
  "auth.login",
  "auth.login_failed",
  "auth.logout",
  "auth.oidc_login",
  "auth.oidc_login_failed",
  "auth.password_changed",
  "auth.password_reset_requested",
  "auth.password_reset_completed",
  "auth.password_reset_cli",
  "token.created",
  "token.revoked",
  "member.added",
  "member.role_updated",
  "member.removed",
  "workspace.created",
  "watch.created",
  "watch.updated",
  "watch.deleted",
  "watch.script_allowlist_updated",
  "channel.created",
  "channel.updated",
  "channel.deleted",
  "import.completed",
  "settings.retention_updated",
  "retention.pruned",
] as const;

const TARGET_TYPES: { value: string; labelKey: MessageKey }[] = [
  { value: "auth", labelKey: "audit.target.auth" },
  { value: "user", labelKey: "audit.target.user" },
  { value: "session", labelKey: "audit.target.session" },
  { value: "api_token", labelKey: "audit.target.api_token" },
  { value: "member", labelKey: "audit.target.member" },
  { value: "workspace", labelKey: "audit.target.workspace" },
  { value: "watch", labelKey: "audit.target.watch" },
  { value: "channel", labelKey: "audit.target.channel" },
  { value: "instance", labelKey: "audit.target.instance" },
];

function actionTone(action: string): "danger" | "warning" | "info" | "neutral" {
  if (action.endsWith("_failed") || action.endsWith(".deleted") || action.endsWith(".removed")) {
    return "danger";
  }
  if (action.includes("password_reset") || action.includes("revoked")) {
    return "warning";
  }
  if (action.startsWith("auth.") || action.startsWith("member.")) {
    return "info";
  }
  return "neutral";
}

function formatDetailValue(v: unknown): string {
  if (typeof v === "string") return v;
  if (typeof v === "number" || typeof v === "boolean") return String(v);
  if (v === null || v === undefined) return "null";
  return JSON.stringify(v);
}

function formatDetails(details: unknown): string {
  if (!details || typeof details !== "object" || Array.isArray(details)) return "-";
  const entries = Object.entries(details as Record<string, unknown>);
  if (entries.length === 0) return "-";
  return entries.map(([k, v]) => `${k}=${formatDetailValue(v)}`).join(", ");
}

function toIsoBoundary(dateStr: string, endOfDay: boolean): string | null {
  const trimmed = dateStr.trim();
  if (!trimmed) return null;
  return endOfDay ? `${trimmed}T23:59:59Z` : `${trimmed}T00:00:00Z`;
}

export function AuditLogPage() {
  useDocumentTitle(t("audit.title"));
  const session = useCurrentSession();
  const owner = isOwner(session);

  const [action, setAction] = useState(ALL);
  const [targetType, setTargetType] = useState(ALL);
  const [sinceDate, setSinceDate] = useState("");
  const [untilDate, setUntilDate] = useState("");
  const [cursorStack, setCursorStack] = useState<(string | null)[]>([null]);

  const currentCursor = cursorStack[cursorStack.length - 1] ?? null;

  const query = useAuditLog(
    {
      action: action === ALL ? null : action,
      target_type: targetType === ALL ? null : targetType,
      since: toIsoBoundary(sinceDate, false),
      until: toIsoBoundary(untilDate, true),
      cursor: currentCursor,
      limit: PAGE_SIZE,
    },
    owner,
  );

  const resetPagination = () => {
    setCursorStack([null]);
  };

  const hasFilters = Boolean(action !== ALL || targetType !== ALL || sinceDate || untilDate);

  const actionOptions = [
    { value: ALL, label: t("audit.allActions") },
    ...ACTION_VALUES.map((v) => ({ value: v, label: v })),
  ];
  const targetTypeOptions = [
    { value: ALL, label: t("audit.allTargets") },
    ...TARGET_TYPES.map((opt) => ({ value: opt.value, label: t(opt.labelKey) })),
  ];

  if (!owner) {
    return (
      <>
        <PageHeader
          title={t("audit.title")}
          back={<Link to="/account">{t("members.backToAccount")}</Link>}
        />
        <EmptyState title={t("audit.ownerRequiredTitle")}>
          {t("audit.ownerRequiredBody")}
        </EmptyState>
      </>
    );
  }

  const items = query.data?.items ?? [];
  const nextCursor = query.data?.next_cursor ?? null;

  return (
    <>
      <PageHeader
        title={t("audit.title")}
        description={t("audit.description", {
          workspace: session.workspace?.name ?? t("members.thisWorkspace"),
        })}
        back={<Link to="/account">{t("members.backToAccount")}</Link>}
      />
      <div className="stack">
        <section className="card" aria-label={t("audit.filtersAria")}>
          <div className="audit-filters">
            <Select
              id="audit-action"
              label={t("audit.filterAction")}
              value={action}
              options={actionOptions}
              onChange={(e) => {
                setAction(e.target.value);
                resetPagination();
              }}
            />
            <Select
              id="audit-target"
              label={t("audit.filterTarget")}
              value={targetType}
              options={targetTypeOptions}
              onChange={(e) => {
                setTargetType(e.target.value);
                resetPagination();
              }}
            />
            <Input
              id="audit-since"
              label={t("audit.fromDate")}
              type="date"
              value={sinceDate}
              onChange={(e) => {
                setSinceDate(e.target.value);
                resetPagination();
              }}
            />
            <Input
              id="audit-until"
              label={t("audit.toDate")}
              type="date"
              value={untilDate}
              onChange={(e) => {
                setUntilDate(e.target.value);
                resetPagination();
              }}
            />
            {hasFilters ? (
              <div className="audit-filters-clear">
                <Button
                  size="sm"
                  variant="ghost"
                  onClick={() => {
                    setAction(ALL);
                    setTargetType(ALL);
                    setSinceDate("");
                    setUntilDate("");
                    resetPagination();
                  }}
                >
                  {t("audit.clearFilters")}
                </Button>
              </div>
            ) : null}
          </div>
        </section>

        {query.isPending ? (
          <Skeleton rows={5} label={t("audit.loading")} />
        ) : query.isError ? (
          <ErrorState
            error={query.error}
            onRetry={() => void query.refetch()}
            retrying={query.isFetching}
          />
        ) : items.length === 0 ? (
          <EmptyState title={t("audit.emptyTitle")}>
            {hasFilters ? t("audit.emptyFilteredBody") : t("audit.emptyBody")}
          </EmptyState>
        ) : (
          <>
            <Table<AuditEntry>
              caption={t("audit.tableCaption")}
              captionHidden
              rows={items}
              rowKey={(e) => e.id}
              columns={[
                {
                  key: "time",
                  header: t("audit.colWhen"),
                  label: t("audit.colWhen"),
                  rowHeader: true,
                  cell: (e) => <Time value={e.created_at} />,
                },
                {
                  key: "action",
                  header: t("audit.colAction"),
                  label: t("audit.colAction"),
                  cell: (e) => <Badge tone={actionTone(e.action)}>{e.action}</Badge>,
                },
                {
                  key: "actor",
                  header: t("audit.colActor"),
                  label: t("audit.colActor"),
                  cell: (e) =>
                    e.actor_email ?? <span className="muted">{t("audit.systemActor")}</span>,
                },
                {
                  key: "target",
                  header: t("audit.colTarget"),
                  label: t("audit.colTarget"),
                  cell: (e) => (
                    <span>
                      {e.target_type}
                      {e.target_id ? (
                        <span className="muted"> ({e.target_id.slice(0, 8)})</span>
                      ) : null}
                    </span>
                  ),
                },
                {
                  key: "ip",
                  header: t("audit.colIp"),
                  label: t("audit.colIp"),
                  cell: (e) => e.ip ?? <span className="muted">{t("common.dash")}</span>,
                },
                {
                  key: "details",
                  header: t("audit.colDetails"),
                  label: t("audit.colDetails"),
                  cell: (e) => <code className="audit-details">{formatDetails(e.details)}</code>,
                },
              ]}
            />
            <div className="row">
              {cursorStack.length > 1 ? (
                <Button
                  size="sm"
                  onClick={() => {
                    setCursorStack((s) => s.slice(0, -1));
                  }}
                >
                  {t("audit.previousPage")}
                </Button>
              ) : null}
              {nextCursor ? (
                <Button
                  size="sm"
                  onClick={() => {
                    setCursorStack((s) => [...s, nextCursor]);
                  }}
                >
                  {t("audit.nextPage")}
                </Button>
              ) : null}
            </div>
          </>
        )}
      </div>
    </>
  );
}
