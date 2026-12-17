import { useState } from "react";
import { isApiError } from "../api/client";
import { channelConfig, type Channel, type ChannelTestResult } from "../api/types";
import { Badge } from "../components/Badge";
import { Button } from "../components/Button";
import { ConfirmDialog } from "../components/ConfirmDialog";
import { Dialog } from "../components/Dialog";
import { EmptyState } from "../components/EmptyState";
import { ErrorState } from "../components/ErrorState";
import { PageHeader } from "../components/PageHeader";
import { SeverityBadge } from "../components/SeverityBadge";
import { Skeleton } from "../components/Skeleton";
import { Table, type Column } from "../components/Table";
import { useToast } from "../components/toast-context";
import { ChannelForm } from "../features/channels/ChannelForm";
import { useChannels, useDeleteChannel, useTestChannel } from "../features/channels/hooks";
import { channelKindLabel, t } from "../i18n";
import { useDocumentTitle } from "../lib/useDocumentTitle";

type Editing = { mode: "new" } | { mode: "edit"; channel: Channel } | null;

function TestResult({ result }: { result: ChannelTestResult }) {
  return result.ok ? (
    <span className="row">
      <Badge tone="success">{t("channels.testSent")}</Badge>
      {result.status_code ? (
        <span className="mono">{t("common.httpStatus", { code: result.status_code })}</span>
      ) : null}
    </span>
  ) : (
    <span className="stack-sm">
      <span className="row">
        <Badge tone="danger">{t("channels.testFailed")}</Badge>
        {result.status_code ? (
          <span className="mono">{t("common.httpStatus", { code: result.status_code })}</span>
        ) : null}
      </span>
      {result.error ? <code className="delivery-error">{result.error}</code> : null}
    </span>
  );
}

function TestButton({ channel }: { channel: Channel }) {
  const test = useTestChannel();
  const name = channel.name;
  return (
    <span className="stack-sm">
      <span>
        <Button
          size="sm"
          loading={test.isPending}
          aria-label={t("channels.sendTestAria", { name })}
          onClick={() => {
            test.mutate(channel.id);
          }}
        >
          {t("channels.sendTest")}
        </Button>
      </span>
      <span aria-live="polite">
        {test.isPending ? <span className="muted">{t("channels.sending")}</span> : null}
        {test.isSuccess ? <TestResult result={test.data} /> : null}
        {test.isError ? (
          <span className="stack-sm">
            <Badge tone="danger">{t("channels.testFailed")}</Badge>
            <code className="delivery-error">{test.error.message}</code>
          </span>
        ) : null}
      </span>
    </span>
  );
}

export function ChannelsPage() {
  useDocumentTitle(t("channels.title"));
  const channels = useChannels();
  const del = useDeleteChannel();
  const toast = useToast();
  const [editing, setEditing] = useState<Editing>(null);
  const [deleting, setDeleting] = useState<Channel | null>(null);

  const columns: Column<Channel>[] = [
    {
      key: "name",
      label: t("channels.colChannel"),
      header: t("channels.colChannel"),
      rowHeader: true,
      cell: (c) => {
        const cfg = channelConfig(c);
        const target =
          typeof cfg.url === "string"
            ? cfg.url
            : Array.isArray(cfg.to)
              ? cfg.to.join(", ")
              : typeof cfg.host === "string"
                ? cfg.host
                : "";
        return (
          <span className="watch-cell">
            <span className="watch-link">{c.name}</span>
            <span className="truncate-url muted">{target}</span>
          </span>
        );
      },
    },
    {
      key: "kind",
      label: t("channels.colKind"),
      header: t("channels.colKind"),
      cell: (c) => channelKindLabel(c.kind),
    },
    {
      key: "severity",
      label: t("channels.colMinimum"),
      header: t("channels.colMinimum"),
      cell: (c) =>
        c.min_severity === "none" ? (
          <span className="muted">{t("severity.everyChangeLower")}</span>
        ) : (
          <SeverityBadge severity={c.min_severity} />
        ),
    },
    {
      key: "state",
      label: t("channels.colState"),
      header: t("channels.colState"),
      cell: (c) => (
        <span className="row">
          {c.enabled ? (
            <Badge tone="success">{t("common.enabledLower")}</Badge>
          ) : (
            <Badge>{t("common.disabledLower")}</Badge>
          )}
          {c.kind === "email" || c.secret_set ? null : (
            <Badge tone="warning">{t("channels.noSecret")}</Badge>
          )}
        </span>
      ),
    },
    {
      key: "test",
      label: t("channels.colTest"),
      header: t("channels.colTest"),
      cell: (c) => <TestButton channel={c} />,
    },
    {
      key: "actions",
      label: t("common.actions"),
      header: <span className="visually-hidden">{t("common.actions")}</span>,
      cell: (c) => (
        <span className="row">
          <Button
            size="sm"
            aria-label={t("channels.editAria", { name: c.name })}
            onClick={() => {
              setEditing({ mode: "edit", channel: c });
            }}
          >
            {t("common.edit")}
          </Button>
          <Button
            size="sm"
            variant="ghost"
            aria-label={t("channels.deleteAria", { name: c.name })}
            onClick={() => {
              setDeleting(c);
            }}
          >
            {t("common.delete")}
          </Button>
        </span>
      ),
    },
  ];

  const missingKey =
    channels.isError && isApiError(channels.error) && channels.error.code === "secret_key_missing";

  return (
    <>
      <PageHeader
        title={t("channels.title")}
        description={t("channels.description")}
        actions={
          <Button
            variant="primary"
            onClick={() => {
              setEditing({ mode: "new" });
            }}
          >
            {t("channels.addChannel")}
          </Button>
        }
      />
      {channels.isPending ? (
        <Skeleton rows={4} label={t("channels.loading")} />
      ) : channels.isError ? (
        <ErrorState
          title={missingKey ? t("channels.missingKeyTitle") : t("channels.errorTitle")}
          error={channels.error}
          onRetry={() => void channels.refetch()}
          retrying={channels.isFetching}
        />
      ) : channels.data.items.length === 0 ? (
        <EmptyState
          title={t("channels.emptyTitle")}
          action={
            <Button
              variant="primary"
              onClick={() => {
                setEditing({ mode: "new" });
              }}
            >
              {t("channels.addWebhook")}
            </Button>
          }
        >
          {t("channels.emptyBody")}
        </EmptyState>
      ) : (
        <Table
          caption={t("channels.title")}
          captionHidden
          columns={columns}
          rows={channels.data.items}
          rowKey={(c) => c.id}
        />
      )}

      <Dialog
        open={editing !== null}
        onClose={() => {
          setEditing(null);
        }}
        title={
          editing?.mode === "edit"
            ? t("channels.editDialogTitle", { name: editing.channel.name })
            : t("channels.addDialogTitle")
        }
      >
        {editing ? (
          <ChannelForm
            key={editing.mode === "edit" ? editing.channel.id : "new"}
            channel={editing.mode === "edit" ? editing.channel : undefined}
            onCancel={() => {
              setEditing(null);
            }}
            onDone={(saved) => {
              setEditing(null);
              toast.push({
                tone: "success",
                message:
                  editing.mode === "edit"
                    ? t("channels.savedToast", { name: saved.name })
                    : t("channels.addedToast", { name: saved.name }),
              });
            }}
          />
        ) : null}
      </Dialog>

      <ConfirmDialog
        open={deleting !== null}
        destructive
        title={t("channels.deleteTitle", {
          name: deleting?.name ?? t("channels.channelFallback"),
        })}
        description={<p>{t("channels.deleteDescription")}</p>}
        confirmLabel={t("channels.deleteConfirm")}
        pending={del.isPending}
        onCancel={() => {
          setDeleting(null);
        }}
        onConfirm={() => {
          if (!deleting) return;
          const name = deleting.name;
          del.mutate(deleting.id, {
            onSuccess: () => {
              setDeleting(null);
              toast.push({ tone: "success", message: t("channels.deletedToast", { name }) });
            },
            onError: (e) => {
              setDeleting(null);
              toast.push({
                tone: "error",
                message: t("channels.deleteFailed", { message: e.message }),
              });
            },
          });
        }}
      />
    </>
  );
}
