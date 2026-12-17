import { useState, type SubmitEvent } from "react";
import { Badge } from "../../components/Badge";
import { Button } from "../../components/Button";
import { ErrorState } from "../../components/ErrorState";
import { ErrorSummary } from "../../components/ErrorSummary";
import { Input } from "../../components/Input";
import { Link } from "../../components/Link";
import { PageHeader } from "../../components/PageHeader";
import { Skeleton } from "../../components/Skeleton";
import { Table } from "../../components/Table";
import { Time } from "../../components/Time";
import { useToast } from "../../components/toast-context";
import type { SessionInfo } from "../../api/types";
import {
  useChangePassword,
  useCreateWorkspace,
  useEndSession,
  useMe,
  useSessions,
} from "../../features/auth/hooks";
import { MIN_PASSWORD, useFormErrors, validateNewPassword } from "../../features/auth/form";
import { useCurrentSession } from "../../features/auth/session-context";
import { formatNumber, roleLabel, t } from "../../i18n";
import { describeError } from "../../lib/errors";
import { useDocumentTitle } from "../../lib/useDocumentTitle";

export function AccountPage() {
  useDocumentTitle(t("account.title"));
  const session = useCurrentSession();
  if (session.auth_mode === "none") {
    return (
      <>
        <PageHeader
          title={t("account.title")}
          actions={
            <Link to="/account/audit" variant="button">
              {t("account.auditLogLink")}
            </Link>
          }
        />
        <p className="muted">
          {t("account.disabledPrefix")} <code>LOOKOUT_AUTH_MODE=none</code>.{" "}
          {t("account.disabledMiddle")} <code>password</code> {t("account.disabledOr")}{" "}
          <code>oidc</code> {t("account.disabledSuffix")}
        </p>
      </>
    );
  }
  return (
    <>
      <PageHeader
        title={t("account.title")}
        actions={
          <>
            <Link to="/account/tokens" variant="button">
              {t("account.apiTokensLink")}
            </Link>
            <Link to="/account/members" variant="button">
              {t("account.membersLink")}
            </Link>
            {session.role === "owner" ? (
              <Link to="/account/audit" variant="button">
                {t("account.auditLogLink")}
              </Link>
            ) : null}
          </>
        }
      />
      <div className="stack">
        <Profile />
        {session.auth_mode === "password" ? <PasswordForm /> : null}
        <Sessions />
        {session.role === "owner" ? <NewWorkspace /> : null}
      </div>
    </>
  );
}

function Profile() {
  const me = useMe();
  return (
    <section className="card" aria-labelledby="profile-h">
      <h2 id="profile-h" className="section-title">
        {t("account.profileHeading")}
      </h2>
      {me.isPending ? (
        <Skeleton rows={2} label={t("account.loadingProfile")} />
      ) : me.isError ? (
        <ErrorState error={me.error} onRetry={() => void me.refetch()} />
      ) : (
        <dl className="dl">
          <dt>{t("auth.emailLabel")}</dt>
          <dd>{me.data.user?.email}</dd>
          <dt>{t("account.nameLabel")}</dt>
          <dd>
            {me.data.user?.display_name || <span className="muted">{t("common.notSet")}</span>}
          </dd>
          <dt>{t("auth.workspace")}</dt>
          <dd>{me.data.workspace.name}</dd>
          <dt>{t("account.roleLabel")}</dt>
          <dd>
            <Badge>{roleLabel(me.data.role)}</Badge>
          </dd>
        </dl>
      )}
    </section>
  );
}

function PasswordForm() {
  const toast = useToast();
  const change = useChangePassword();
  const [current, setCurrent] = useState("");
  const [next, setNext] = useState("");
  const form = useFormErrors({
    current_password: "account-current",
    new_password: "account-new",
  });
  const onSubmit = (e: SubmitEvent<HTMLFormElement>) => {
    e.preventDefault();
    const ok = form.check({
      current_password: current ? undefined : t("account.currentPasswordRequired"),
      new_password: validateNewPassword(next),
    });
    if (!ok) return;
    change.mutate(
      { current_password: current, new_password: next },
      {
        onSuccess: () => {
          setCurrent("");
          setNext("");
          toast.push({
            tone: "success",
            message: t("account.passwordChanged"),
          });
        },
        onError: form.fail,
      },
    );
  };
  return (
    <section className="card stack-sm" aria-labelledby="password-h">
      <h2 id="password-h" className="section-title">
        {t("account.changePasswordHeading")}
      </h2>
      <ErrorSummary errors={form.summary} focusKey={form.focusKey} />
      <form className="stack" noValidate onSubmit={onSubmit}>
        <Input
          id="account-current"
          label={t("account.currentPasswordLabel")}
          type="password"
          autoComplete="current-password"
          value={current}
          error={form.errors.current_password}
          onChange={(e) => {
            setCurrent(e.target.value);
          }}
        />
        <Input
          id="account-new"
          label={t("account.newPasswordLabel")}
          type="password"
          autoComplete="new-password"
          hint={t("account.passwordMinHint", { min: formatNumber(MIN_PASSWORD) })}
          value={next}
          error={form.errors.new_password}
          onChange={(e) => {
            setNext(e.target.value);
          }}
        />
        <div>
          <Button type="submit" variant="primary" loading={change.isPending}>
            {t("account.changePasswordHeading")}
          </Button>
        </div>
      </form>
    </section>
  );
}

function Sessions() {
  const toast = useToast();
  const sessions = useSessions();
  const end = useEndSession();
  return (
    <section className="card" aria-labelledby="sessions-h">
      <h2 id="sessions-h" className="section-title">
        {t("account.sessionsHeading")}
      </h2>
      {sessions.isPending ? (
        <Skeleton rows={2} label={t("account.loadingSessions")} />
      ) : sessions.isError ? (
        <ErrorState error={sessions.error} onRetry={() => void sessions.refetch()} />
      ) : (
        <Table<SessionInfo>
          caption={t("account.sessionsHeading")}
          captionHidden
          rows={sessions.data.items}
          rowKey={(s) => s.id}
          columns={[
            {
              key: "device",
              header: t("account.colDevice"),
              label: t("account.colDevice"),
              rowHeader: true,
              cell: (s) => (
                <span>
                  {s.user_agent ?? t("account.unknownBrowser")}
                  {s.current ? (
                    <>
                      {" "}
                      <Badge tone="info">{t("account.thisBrowser")}</Badge>
                    </>
                  ) : null}
                </span>
              ),
            },
            {
              key: "ip",
              header: t("account.colIp"),
              label: t("account.colIp"),
              cell: (s) => s.ip ?? t("common.dash"),
            },
            {
              key: "seen",
              header: t("account.colLastActive"),
              label: t("account.colLastActive"),
              cell: (s) => <Time value={s.last_seen_at} />,
            },
            {
              key: "actions",
              header: <span className="visually-hidden">{t("common.actions")}</span>,
              label: t("common.actions"),
              cell: (s) =>
                s.current ? null : (
                  <Button
                    size="sm"
                    aria-label={t("account.signOutSessionAria", {
                      ip: s.ip ?? t("account.unknownIp"),
                    })}
                    onClick={() => {
                      end.mutate(s.id, {
                        onError: (err) => {
                          toast.push({ tone: "error", message: describeError(err).message });
                        },
                      });
                    }}
                  >
                    {t("auth.signOut")}
                  </Button>
                ),
            },
          ]}
        />
      )}
    </section>
  );
}

function NewWorkspace() {
  const toast = useToast();
  const create = useCreateWorkspace();
  const [name, setName] = useState("");
  const form = useFormErrors({ name: "workspace-name" });
  const onSubmit = (e: SubmitEvent<HTMLFormElement>) => {
    e.preventDefault();
    if (!form.check({ name: name.trim() ? undefined : t("account.enterWorkspaceName") })) return;
    create.mutate(name.trim(), {
      onSuccess: (ws) => {
        setName("");
        toast.push({
          tone: "success",
          message: t("account.workspaceCreated", { name: ws.name }),
        });
      },
      onError: form.fail,
    });
  };
  return (
    <section className="card stack-sm" aria-labelledby="workspace-h">
      <h2 id="workspace-h" className="section-title">
        {t("account.newWorkspaceHeading")}
      </h2>
      <p className="muted">{t("account.newWorkspaceHint")}</p>
      <ErrorSummary errors={form.summary} focusKey={form.focusKey} />
      <form className="row" noValidate onSubmit={onSubmit}>
        <Input
          id="workspace-name"
          label={t("auth.workspaceNameLabel")}
          value={name}
          error={form.errors.name}
          onChange={(e) => {
            setName(e.target.value);
          }}
        />
        <Button type="submit" loading={create.isPending}>
          {t("account.createWorkspaceButton")}
        </Button>
      </form>
    </section>
  );
}
