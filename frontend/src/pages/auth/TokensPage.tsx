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
import { roleLabel, t, type MessageKey } from "../../i18n";
import { describeError } from "../../lib/errors";
import { useDocumentTitle } from "../../lib/useDocumentTitle";

const ROLE_RANK: Record<Role, number> = { viewer: 0, editor: 1, owner: 2 };
const ROLE_KEY: Record<Role, MessageKey> = {
  viewer: "role.viewer",
  editor: "role.editor",
  owner: "role.owner",
};
const EXPIRY_OPTIONS = [
  { value: "30", label: t("tokens.expiry30") },
  { value: "90", label: t("tokens.expiry90") },
  { value: "365", label: t("tokens.expiry365") },
  { value: "never", label: t("common.never") },
] as const;

export function TokensPage() {
  useDocumentTitle(t("tokens.title"));
  const tokens = useTokens();
  const [created, setCreated] = useState<CreatedToken | null>(null);
  return (
    <>
      <PageHeader
        title={t("tokens.title")}
        description={t("tokens.description")}
        back={<Link to="/account">{t("members.backToAccount")}</Link>}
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
            {t("tokens.yourTokensHeading")}
          </h2>
          {tokens.isPending ? (
            <Skeleton rows={3} label={t("tokens.loading")} />
          ) : tokens.isError ? (
            <ErrorState
              error={tokens.error}
              onRetry={() => void tokens.refetch()}
              retrying={tokens.isFetching}
            />
          ) : tokens.data.items.length === 0 ? (
            <EmptyState title={t("tokens.emptyTitle")} headingLevel={3}>
              {t("tokens.emptyBody")}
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
        {t("tokens.copyHeading")}
      </h2>
      <p>
        {t("tokens.copyBodyPrefix")} <strong>{token.name}</strong> {t("tokens.copyBodySuffix")}
      </p>
      <Input
        label={t("tokens.tokenLabel")}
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
          {copied ? t("tokens.copied") : t("tokens.copyButton")}
        </Button>
        <Button onClick={onDone}>{t("tokens.savedButton")}</Button>
      </div>
      <p role="status" className="visually-hidden">
        {copied ? t("tokens.copiedStatus") : ""}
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
    .map((r) => ({ value: r, label: t(ROLE_KEY[r]) }));

  const onSubmit = (e: SubmitEvent<HTMLFormElement>) => {
    e.preventDefault();
    if (!form.check({ name: name.trim() ? undefined : t("tokens.nameRequired") })) return;
    create.mutate(
      {
        name: name.trim(),
        role,
        ...(expiry === "never" ? {} : { expires_in_days: Number(expiry) }),
      },
      {
        onSuccess: (tok) => {
          setName("");
          onCreated(tok);
        },
        onError: form.fail,
      },
    );
  };

  return (
    <section className="card stack-sm" aria-labelledby="create-token-h">
      <h2 id="create-token-h" className="section-title">
        {t("tokens.createHeading")}
      </h2>
      <ErrorSummary errors={form.summary} focusKey={form.focusKey} />
      <form className="stack" noValidate onSubmit={onSubmit}>
        <Input
          id="token-name"
          label={t("account.nameLabel")}
          hint={t("tokens.nameHint")}
          value={name}
          maxLength={100}
          error={form.errors.name}
          onChange={(e) => {
            setName(e.target.value);
          }}
        />
        <Select
          id="token-role"
          label={t("tokens.accessLabel")}
          hint={t("tokens.accessHint")}
          value={role}
          options={roleOptions}
          error={form.errors.role}
          onChange={(e) => {
            setRole(e.target.value as Role);
          }}
        />
        <Select
          id="token-expiry"
          label={t("tokens.expiresAfterLabel")}
          value={expiry}
          options={EXPIRY_OPTIONS}
          error={form.errors.expires_in_days}
          onChange={(e) => {
            setExpiry(e.target.value);
          }}
        />
        <div>
          <Button type="submit" variant="primary" loading={create.isPending}>
            {t("tokens.createButton")}
          </Button>
        </div>
      </form>
    </section>
  );
}

function tokenStatus(tok: ApiToken) {
  if (tok.revoked_at) return <Badge tone="neutral">{t("tokens.statusRevoked")}</Badge>;
  if (tok.expires_at && new Date(tok.expires_at) <= new Date()) {
    return <Badge tone="warning">{t("tokens.statusExpired")}</Badge>;
  }
  return <Badge tone="success">{t("tokens.statusActive")}</Badge>;
}

function TokenTable({ tokens }: { tokens: ApiToken[] }) {
  const toast = useToast();
  const revoke = useRevokeToken();
  const [confirm, setConfirm] = useState<ApiToken | null>(null);
  return (
    <>
      <Table<ApiToken>
        caption={t("tokens.tableCaption")}
        captionHidden
        rows={tokens}
        rowKey={(tok) => tok.id}
        columns={[
          {
            key: "name",
            header: t("account.nameLabel"),
            label: t("account.nameLabel"),
            rowHeader: true,
            cell: (tok) => tok.name,
          },
          {
            key: "prefix",
            header: t("tokens.tokenLabel"),
            label: t("tokens.tokenLabel"),
            cell: (tok) => <code>{tok.prefix}…</code>,
          },
          {
            key: "role",
            header: t("tokens.accessLabel"),
            label: t("tokens.accessLabel"),
            cell: (tok) => roleLabel(tok.role),
          },
          {
            key: "used",
            header: t("tokens.colLastUsed"),
            label: t("tokens.colLastUsed"),
            cell: (tok) => <Time value={tok.last_used_at} />,
          },
          {
            key: "expires",
            header: t("tokens.colExpires"),
            label: t("tokens.colExpires"),
            cell: (tok) => (
              <Time value={tok.expires_at} empty={t("common.never")} mode="absolute" />
            ),
          },
          {
            key: "status",
            header: t("common.status"),
            label: t("common.status"),
            cell: tokenStatus,
          },
          {
            key: "actions",
            header: <span className="visually-hidden">{t("common.actions")}</span>,
            label: t("common.actions"),
            cell: (tok) =>
              tok.revoked_at ? null : (
                <Button
                  size="sm"
                  variant="danger"
                  aria-label={t("tokens.revokeAria", { name: tok.name })}
                  onClick={() => {
                    setConfirm(tok);
                  }}
                >
                  {t("tokens.revoke")}
                </Button>
              ),
          },
        ]}
      />
      <ConfirmDialog
        open={confirm !== null}
        title={t("tokens.revokeTitle", { target: confirm?.name ?? t("tokens.tokenFallback") })}
        description={t("tokens.revokeDescription")}
        confirmLabel={t("tokens.revokeConfirm")}
        destructive
        pending={revoke.isPending}
        onCancel={() => {
          setConfirm(null);
        }}
        onConfirm={() => {
          if (!confirm) return;
          revoke.mutate(confirm.id, {
            onSuccess: () => {
              toast.push({
                tone: "success",
                message: t("tokens.revokedToast", { name: confirm.name }),
              });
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
