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
import { describeError } from "../../lib/errors";
import { useDocumentTitle } from "../../lib/useDocumentTitle";

export function AccountPage() {
  useDocumentTitle("Account");
  const session = useCurrentSession();
  if (session.auth_mode === "none") {
    return (
      <>
        <PageHeader title="Account" />
        <p className="muted">
          Accounts are off because <code>LOOKOUT_AUTH_MODE=none</code>. Set it to{" "}
          <code>password</code> to create accounts and API tokens.
        </p>
      </>
    );
  }
  return (
    <>
      <PageHeader
        title="Account"
        actions={
          <>
            <Link to="/account/tokens" variant="button">
              API tokens
            </Link>
            <Link to="/account/members" variant="button">
              Members
            </Link>
          </>
        }
      />
      <div className="stack">
        <Profile />
        <PasswordForm />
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
        Profile
      </h2>
      {me.isPending ? (
        <Skeleton rows={2} label="Loading profile" />
      ) : me.isError ? (
        <ErrorState error={me.error} onRetry={() => void me.refetch()} />
      ) : (
        <dl className="dl">
          <dt>Email</dt>
          <dd>{me.data.user?.email}</dd>
          <dt>Name</dt>
          <dd>{me.data.user?.display_name || <span className="muted">Not set</span>}</dd>
          <dt>Workspace</dt>
          <dd>{me.data.workspace.name}</dd>
          <dt>Role</dt>
          <dd>
            <Badge>{me.data.role}</Badge>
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
      current_password: current ? undefined : "Enter your current password",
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
            message: "Password changed. Your other sessions were signed out.",
          });
        },
        onError: form.fail,
      },
    );
  };
  return (
    <section className="card stack-sm" aria-labelledby="password-h">
      <h2 id="password-h" className="section-title">
        Change password
      </h2>
      <ErrorSummary errors={form.summary} focusKey={form.focusKey} />
      <form className="stack" noValidate onSubmit={onSubmit}>
        <Input
          id="account-current"
          label="Current password"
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
          label="New password"
          type="password"
          autoComplete="new-password"
          hint={`At least ${MIN_PASSWORD} characters.`}
          value={next}
          error={form.errors.new_password}
          onChange={(e) => {
            setNext(e.target.value);
          }}
        />
        <div>
          <Button type="submit" variant="primary" loading={change.isPending}>
            Change password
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
        Signed-in sessions
      </h2>
      {sessions.isPending ? (
        <Skeleton rows={2} label="Loading sessions" />
      ) : sessions.isError ? (
        <ErrorState error={sessions.error} onRetry={() => void sessions.refetch()} />
      ) : (
        <Table<SessionInfo>
          caption="Signed-in sessions"
          captionHidden
          rows={sessions.data.items}
          rowKey={(s) => s.id}
          columns={[
            {
              key: "device",
              header: "Device",
              label: "Device",
              rowHeader: true,
              cell: (s) => (
                <span>
                  {s.user_agent ?? "Unknown browser"}
                  {s.current ? (
                    <>
                      {" "}
                      <Badge tone="info">This browser</Badge>
                    </>
                  ) : null}
                </span>
              ),
            },
            { key: "ip", header: "IP address", label: "IP address", cell: (s) => s.ip ?? "-" },
            {
              key: "seen",
              header: "Last active",
              label: "Last active",
              cell: (s) => <Time value={s.last_seen_at} />,
            },
            {
              key: "actions",
              header: <span className="visually-hidden">Actions</span>,
              label: "Actions",
              cell: (s) =>
                s.current ? null : (
                  <Button
                    size="sm"
                    aria-label={`Sign out session from ${s.ip ?? "unknown IP"}`}
                    onClick={() => {
                      end.mutate(s.id, {
                        onError: (err) => {
                          toast.push({ tone: "error", message: describeError(err).message });
                        },
                      });
                    }}
                  >
                    Sign out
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
    if (!form.check({ name: name.trim() ? undefined : "Enter a workspace name" })) return;
    create.mutate(name.trim(), {
      onSuccess: (ws) => {
        setName("");
        toast.push({
          tone: "success",
          message: `Created ${ws.name}. Switch to it from the header.`,
        });
      },
      onError: form.fail,
    });
  };
  return (
    <section className="card stack-sm" aria-labelledby="workspace-h">
      <h2 id="workspace-h" className="section-title">
        New workspace
      </h2>
      <p className="muted">
        Workspaces keep watches, channels and members apart, for example one per client.
      </p>
      <ErrorSummary errors={form.summary} focusKey={form.focusKey} />
      <form className="row" noValidate onSubmit={onSubmit}>
        <Input
          id="workspace-name"
          label="Workspace name"
          value={name}
          error={form.errors.name}
          onChange={(e) => {
            setName(e.target.value);
          }}
        />
        <Button type="submit" loading={create.isPending}>
          Create workspace
        </Button>
      </form>
    </section>
  );
}
