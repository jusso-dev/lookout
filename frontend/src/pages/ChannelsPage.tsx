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
import { useDocumentTitle } from "../lib/useDocumentTitle";

type Editing = { mode: "new" } | { mode: "edit"; channel: Channel } | null;

function TestResult({ result }: { result: ChannelTestResult }) {
  return result.ok ? (
    <span className="row">
      <Badge tone="success">test sent</Badge>
      {result.status_code ? <span className="mono">HTTP {result.status_code}</span> : null}
    </span>
  ) : (
    <span className="stack-sm">
      <span className="row">
        <Badge tone="danger">test failed</Badge>
        {result.status_code ? <span className="mono">HTTP {result.status_code}</span> : null}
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
          aria-label={`Send test alert to ${name}`}
          onClick={() => {
            test.mutate(channel.id);
          }}
        >
          Send test
        </Button>
      </span>
      <span aria-live="polite">
        {test.isPending ? <span className="muted">Sending...</span> : null}
        {test.isSuccess ? <TestResult result={test.data} /> : null}
        {test.isError ? (
          <span className="stack-sm">
            <Badge tone="danger">test failed</Badge>
            <code className="delivery-error">{test.error.message}</code>
          </span>
        ) : null}
      </span>
    </span>
  );
}

export function ChannelsPage() {
  useDocumentTitle("Alert channels");
  const channels = useChannels();
  const del = useDeleteChannel();
  const toast = useToast();
  const [editing, setEditing] = useState<Editing>(null);
  const [deleting, setDeleting] = useState<Channel | null>(null);

  const columns: Column<Channel>[] = [
    {
      key: "name",
      label: "Channel",
      header: "Channel",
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
    { key: "kind", label: "Kind", header: "Kind", cell: (c) => c.kind },
    {
      key: "severity",
      label: "Minimum",
      header: "Minimum",
      cell: (c) =>
        c.min_severity === "none" ? (
          <span className="muted">every change</span>
        ) : (
          <SeverityBadge severity={c.min_severity} />
        ),
    },
    {
      key: "state",
      label: "State",
      header: "State",
      cell: (c) => (
        <span className="row">
          {c.enabled ? <Badge tone="success">enabled</Badge> : <Badge>disabled</Badge>}
          {c.kind === "email" || c.secret_set ? null : <Badge tone="warning">no secret</Badge>}
        </span>
      ),
    },
    { key: "test", label: "Test", header: "Test", cell: (c) => <TestButton channel={c} /> },
    {
      key: "actions",
      label: "Actions",
      header: <span className="visually-hidden">Actions</span>,
      cell: (c) => (
        <span className="row">
          <Button
            size="sm"
            aria-label={`Edit ${c.name}`}
            onClick={() => {
              setEditing({ mode: "edit", channel: c });
            }}
          >
            Edit
          </Button>
          <Button
            size="sm"
            variant="ghost"
            aria-label={`Delete ${c.name}`}
            onClick={() => {
              setDeleting(c);
            }}
          >
            Delete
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
        title="Alert channels"
        description="Where Lookout sends alerts. Map channels to watches on each watch page."
        actions={
          <Button
            variant="primary"
            onClick={() => {
              setEditing({ mode: "new" });
            }}
          >
            Add channel
          </Button>
        }
      />
      {channels.isPending ? (
        <Skeleton rows={4} label="Loading channels" />
      ) : channels.isError ? (
        <ErrorState
          title={missingKey ? "Channel secrets cannot be stored" : "Could not load channels"}
          error={channels.error}
          onRetry={() => void channels.refetch()}
          retrying={channels.isFetching}
        />
      ) : channels.data.items.length === 0 ? (
        <EmptyState
          title="No channels yet"
          action={
            <Button
              variant="primary"
              onClick={() => {
                setEditing({ mode: "new" });
              }}
            >
              Add a webhook
            </Button>
          }
        >
          Add a webhook or email channel to get alerts. Slack incoming webhooks work as a plain
          webhook.
        </EmptyState>
      ) : (
        <Table
          caption="Alert channels"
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
        title={editing?.mode === "edit" ? `Edit ${editing.channel.name}` : "Add an alert channel"}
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
                message: editing.mode === "edit" ? `Saved ${saved.name}.` : `Added ${saved.name}.`,
              });
            }}
          />
        ) : null}
      </Dialog>

      <ConfirmDialog
        open={deleting !== null}
        destructive
        title={`Delete ${deleting?.name ?? "channel"}?`}
        description={
          <p>
            Watches mapped to this channel stop alerting through it, and its pending alerts are
            dropped. Past delivery records for this channel are removed.
          </p>
        }
        confirmLabel="Delete channel"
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
              toast.push({ tone: "success", message: `Deleted ${name}.` });
            },
            onError: (e) => {
              setDeleting(null);
              toast.push({ tone: "error", message: `Could not delete the channel: ${e.message}` });
            },
          });
        }}
      />
    </>
  );
}
