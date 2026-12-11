import { useState, type SubmitEvent } from "react";
import type { ApiToken, CreatedToken, Role } from "../../api/types";
import { Badge } from "../../components/Badge";
import { Button } from "../../components/Button";
import { ConfirmDialog } from "../../components/ConfirmDialog";
import { EmptyState } from "../../components/EmptyState";
import { ErrorState } from "../../components/ErrorState";
import { ErrorSummary } from "../../components/ErrorSummary";
import { Input } from "../../components/Input";
import { Link } from "../../components/Link";
import { PageHeader } from "../../components/PageHeader";
import { Select } from "../../components/Select";
import { Skeleton } from "../../components/Skeleton";
import { Table } from "../../components/Table";
import { Time } from "../../components/Time";
import { useToast } from "../../components/toast-context";
import { useCreateToken, useRevokeToken, useTokens } from "../../features/auth/hooks";
import { useFormErrors } from "../../features/auth/form";
import { useCurrentSession } from "../../features/auth/session-context";
import { describeError } from "../../lib/errors";
import { useDocumentTitle } from "../../lib/useDocumentTitle";

const ROLE_RANK: Record<Role, number> = { viewer: 0, editor: 1, owner: 2 };
const EXPIRY_OPTIONS = [
  { value: "30", label: "30 days" },
  { value: "90", label: "90 days" },
  { value: "365", label: "1 year" },
  { value: "never", label: "Never" },
] as const;

export function TokensPage() {
  useDocumentTitle("API tokens");
  const tokens = useTokens();
  const [created, setCreated] = useState<CreatedToken | null>(null);
  return (
    <>
      <PageHeader
        title="API tokens"
        description="Tokens let scripts call the Lookout API as you, in this workspace. Send them as Authorization: Bearer <token>."
        back={<Link to="/account">Back to account</Link>}
      />
      <div className="stack">
        {created ? (
          <NewTokenNotice
            token={created}
            onDone={() => {
              setCreated(null);
            }}
          />
        ) : null}
        <CreateTokenForm onCreated={setCreated} />
        <section aria-labelledby="tokens-h" className="stack-sm">
          <h2 id="tokens-h" className="section-title">
            Your tokens
          </h2>
          {tokens.isPending ? (
            <Skeleton rows={3} label="Loading tokens" />
          ) : tokens.isError ? (
            <ErrorState
              error={tokens.error}
              onRetry={() => void tokens.refetch()}
              retrying={tokens.isFetching}
            />
          ) : tokens.data.items.length === 0 ? (
            <EmptyState title="No tokens yet" headingLevel={3}>
              Create one above to use the API from scripts or CI.
            </EmptyState>
          ) : (
            <TokenTable tokens={tokens.data.items} />
          )}
        </section>
      </div>
    </>
  );
}

function NewTokenNotice({ token, onDone }: { token: CreatedToken; onDone: () => void }) {
  const [copied, setCopied] = useState(false);
  return (
    <section className="banner banner-warning stack-sm" aria-labelledby="new-token-h">
      <h2 id="new-token-h" className="section-title">
        Copy your new token now
      </h2>
      <p>
        This is the only time <strong>{token.name}</strong> is shown. Lookout keeps only a hash, so
        it cannot be displayed again.
      </p>
      <Input
        label="Token"
        readOnly
        value={token.secret}
        className="mono"
        onFocus={(e) => {
          e.target.select();
        }}
      />
      <div className="row">
        <Button
          variant="primary"
          onClick={() => {
            void navigator.clipboard.writeText(token.secret).then(() => {
              setCopied(true);
            });
          }}
        >
          {copied ? "Copied" : "Copy token"}
        </Button>
        <Button onClick={onDone}>I have saved it</Button>
      </div>
      <p role="status" className="visually-hidden">
        {copied ? "Token copied to the clipboard" : ""}
      </p>
    </section>
  );
}

function CreateTokenForm({ onCreated }: { onCreated: (t: CreatedToken) => void }) {
  const session = useCurrentSession();
  const create = useCreateToken();
  const myRole = session.role ?? "viewer";
  const [name, setName] = useState("");
  const [role, setRole] = useState<Role>(myRole);
  const [expiry, setExpiry] = useState<string>("90");
  const form = useFormErrors({
    name: "token-name",
    role: "token-role",
    expires_in_days: "token-expiry",
  });
  const roleOptions = (["viewer", "editor", "owner"] as const)
    .filter((r) => ROLE_RANK[r] <= ROLE_RANK[myRole])
    .map((r) => ({ value: r, label: r.charAt(0).toUpperCase() + r.slice(1) }));

  const onSubmit = (e: SubmitEvent<HTMLFormElement>) => {
    e.preventDefault();
    if (!form.check({ name: name.trim() ? undefined : "Enter a name for the token" })) return;
    create.mutate(
      {
        name: name.trim(),
        role,
        ...(expiry === "never" ? {} : { expires_in_days: Number(expiry) }),
      },
      {
        onSuccess: (t) => {
          setName("");
          onCreated(t);
        },
        onError: form.fail,
      },
    );
  };

  return (
    <section className="card stack-sm" aria-labelledby="create-token-h">
      <h2 id="create-token-h" className="section-title">
        Create a token
      </h2>
      <ErrorSummary errors={form.summary} focusKey={form.focusKey} />
      <form className="stack" noValidate onSubmit={onSubmit}>
        <Input
          id="token-name"
          label="Name"
          hint="What uses it, for example “CI deploy check”."
          value={name}
          maxLength={100}
          error={form.errors.name}
          onChange={(e) => {
            setName(e.target.value);
          }}
        />
        <Select
          id="token-role"
          label="Access"
          hint="A token can never do more than your own role."
          value={role}
          options={roleOptions}
          error={form.errors.role}
          onChange={(e) => {
            setRole(e.target.value as Role);
          }}
        />
        <Select
          id="token-expiry"
          label="Expires after"
          value={expiry}
          options={EXPIRY_OPTIONS}
          error={form.errors.expires_in_days}
          onChange={(e) => {
            setExpiry(e.target.value);
          }}
        />
        <div>
          <Button type="submit" variant="primary" loading={create.isPending}>
            Create token
          </Button>
        </div>
      </form>
    </section>
  );
}

function tokenStatus(t: ApiToken) {
  if (t.revoked_at) return <Badge tone="neutral">Revoked</Badge>;
  if (t.expires_at && new Date(t.expires_at) <= new Date())
    return <Badge tone="warning">Expired</Badge>;
  return <Badge tone="success">Active</Badge>;
}

function TokenTable({ tokens }: { tokens: ApiToken[] }) {
  const toast = useToast();
  const revoke = useRevokeToken();
  const [confirm, setConfirm] = useState<ApiToken | null>(null);
  return (
    <>
      <Table<ApiToken>
        caption="Your API tokens"
        captionHidden
        rows={tokens}
        rowKey={(t) => t.id}
        columns={[
          { key: "name", header: "Name", label: "Name", rowHeader: true, cell: (t) => t.name },
          {
            key: "prefix",
            header: "Token",
            label: "Token",
            cell: (t) => <code>{t.prefix}…</code>,
          },
          { key: "role", header: "Access", label: "Access", cell: (t) => t.role },
          {
            key: "used",
            header: "Last used",
            label: "Last used",
            cell: (t) => <Time value={t.last_used_at} />,
          },
          {
            key: "expires",
            header: "Expires",
            label: "Expires",
            cell: (t) => <Time value={t.expires_at} empty="Never" mode="absolute" />,
          },
          { key: "status", header: "Status", label: "Status", cell: tokenStatus },
          {
            key: "actions",
            header: <span className="visually-hidden">Actions</span>,
            label: "Actions",
            cell: (t) =>
              t.revoked_at ? null : (
                <Button
                  size="sm"
                  variant="danger"
                  aria-label={`Revoke ${t.name}`}
                  onClick={() => {
                    setConfirm(t);
                  }}
                >
                  Revoke
                </Button>
              ),
          },
        ]}
      />
      <ConfirmDialog
        open={confirm !== null}
        title={`Revoke ${confirm?.name ?? "token"}?`}
        description="Anything using this token stops working at once. This cannot be undone."
        confirmLabel="Revoke token"
        destructive
        pending={revoke.isPending}
        onCancel={() => {
          setConfirm(null);
        }}
        onConfirm={() => {
          if (!confirm) return;
          revoke.mutate(confirm.id, {
            onSuccess: () => {
              toast.push({ tone: "success", message: `Revoked ${confirm.name}.` });
              setConfirm(null);
            },
            onError: (err) => {
              toast.push({ tone: "error", message: describeError(err).message });
            },
          });
        }}
      />
    </>
  );
}
