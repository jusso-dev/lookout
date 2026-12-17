import { useState, type SubmitEvent } from "react";
import { ROLES, type Member, type Role } from "../../api/types";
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
import {
  useAddMember,
  useMembers,
  useRemoveMember,
  useUpdateMember,
} from "../../features/auth/hooks";
import {
  MIN_PASSWORD,
  useFormErrors,
  validateEmail,
  validateNewPassword,
} from "../../features/auth/form";
import { isOwner, useCurrentSession } from "../../features/auth/session-context";
import { formatNumber, roleLabel, t, type MessageKey } from "../../i18n";
import { describeError } from "../../lib/errors";
import { useDocumentTitle } from "../../lib/useDocumentTitle";

const ROLE_KEY: Record<Role, MessageKey> = {
  owner: "role.owner",
  editor: "role.editor",
  viewer: "role.viewer",
};

const ROLE_OPTIONS = ROLES.map((r) => ({
  value: r,
  label: t(ROLE_KEY[r]),
}));

export function MembersPage() {
  useDocumentTitle(t("members.title"));
  const session = useCurrentSession();
  const members = useMembers();
  const owner = isOwner(session);
  return (
    <>
      <PageHeader
        title={t("members.title")}
        description={t("members.description", {
          workspace: session.workspace?.name ?? t("members.thisWorkspace"),
        })}
        back={<Link to="/account">{t("members.backToAccount")}</Link>}
      />
      <div className="stack">
        {owner ? <AddMemberForm /> : null}
        <section aria-labelledby="members-h" className="stack-sm">
          <h2 id="members-h" className="section-title">
            {t("members.currentHeading")}
          </h2>
          {members.isPending ? (
            <Skeleton rows={3} label={t("members.loading")} />
          ) : members.isError ? (
            <ErrorState
              error={members.error}
              onRetry={() => void members.refetch()}
              retrying={members.isFetching}
            />
          ) : members.data.items.length === 0 ? (
            <EmptyState title={t("members.emptyTitle")} headingLevel={3} />
          ) : (
            <MemberTable members={members.data.items} canManage={owner} selfId={session.user?.id} />
          )}
        </section>
      </div>
    </>
  );
}

function AddMemberForm() {
  const toast = useToast();
  const add = useAddMember();
  const [values, setValues] = useState({
    email: "",
    display_name: "",
    role: "viewer" as Role,
    password: "",
  });
  const form = useFormErrors({
    email: "member-email",
    display_name: "member-name",
    role: "member-role",
    password: "member-password",
  });
  const onSubmit = (e: SubmitEvent<HTMLFormElement>) => {
    e.preventDefault();
    const ok = form.check({
      email: validateEmail(values.email),
      password: values.password ? validateNewPassword(values.password) : undefined,
    });
    if (!ok) return;
    add.mutate(
      {
        email: values.email.trim(),
        role: values.role,
        display_name: values.display_name.trim() || undefined,
        password: values.password || undefined,
      },
      {
        onSuccess: (m) => {
          setValues({ email: "", display_name: "", role: "viewer", password: "" });
          toast.push({
            tone: "success",
            message: t("members.addedToast", { email: m.email, role: roleLabel(m.role) }),
          });
        },
        onError: form.fail,
      },
    );
  };
  return (
    <section className="card stack-sm" aria-labelledby="add-member-h">
      <h2 id="add-member-h" className="section-title">
        {t("members.addHeading")}
      </h2>
      <ErrorSummary errors={form.summary} focusKey={form.focusKey} />
      <form className="stack" noValidate onSubmit={onSubmit}>
        <Input
          id="member-email"
          label={t("auth.emailLabel")}
          type="email"
          autoComplete="off"
          required
          value={values.email}
          error={form.errors.email}
          onChange={(e) => {
            setValues((v) => ({ ...v, email: e.target.value }));
          }}
        />
        <Input
          id="member-name"
          label={t("account.nameLabel")}
          value={values.display_name}
          error={form.errors.display_name}
          onChange={(e) => {
            setValues((v) => ({ ...v, display_name: e.target.value }));
          }}
        />
        <Select
          id="member-role"
          label={t("account.roleLabel")}
          value={values.role}
          options={ROLE_OPTIONS}
          error={form.errors.role}
          onChange={(e) => {
            setValues((v) => ({ ...v, role: e.target.value as Role }));
          }}
        />
        <Input
          id="member-password"
          label={t("members.initialPasswordLabel")}
          type="password"
          autoComplete="new-password"
          hint={t("members.initialPasswordHint", { min: formatNumber(MIN_PASSWORD) })}
          value={values.password}
          error={form.errors.password}
          onChange={(e) => {
            setValues((v) => ({ ...v, password: e.target.value }));
          }}
        />
        <div>
          <Button type="submit" variant="primary" loading={add.isPending}>
            {t("members.addButton")}
          </Button>
        </div>
      </form>
    </section>
  );
}

function MemberTable({
  members,
  canManage,
  selfId,
}: {
  members: Member[];
  canManage: boolean;
  selfId: string | undefined;
}) {
  const toast = useToast();
  const update = useUpdateMember();
  const remove = useRemoveMember();
  const [confirm, setConfirm] = useState<Member | null>(null);
  const onError = (err: unknown) => {
    toast.push({ tone: "error", message: describeError(err).message });
  };
  return (
    <>
      <Table<Member>
        caption={t("members.tableCaption")}
        captionHidden
        rows={members}
        rowKey={(m) => m.user_id}
        columns={[
          {
            key: "who",
            header: t("members.colMember"),
            label: t("members.colMember"),
            rowHeader: true,
            cell: (m) => (
              <span>
                {m.display_name || m.email}
                {m.display_name ? <span className="muted"> ({m.email})</span> : null}
                {m.user_id === selfId ? (
                  <span className="muted"> {t("members.youSuffix")}</span>
                ) : null}
              </span>
            ),
          },
          {
            key: "role",
            header: t("account.roleLabel"),
            label: t("account.roleLabel"),
            cell: (m) =>
              canManage ? (
                <Select
                  label={
                    <span className="visually-hidden">
                      {t("members.roleForAria", { email: m.email })}
                    </span>
                  }
                  value={m.role}
                  options={ROLE_OPTIONS}
                  disabled={update.isPending}
                  onChange={(e) => {
                    update.mutate(
                      { userId: m.user_id, role: e.target.value as Role },
                      {
                        onSuccess: (u) => {
                          toast.push({
                            tone: "success",
                            message: t("members.roleUpdatedToast", {
                              email: u.email,
                              role: roleLabel(u.role),
                            }),
                          });
                        },
                        onError,
                      },
                    );
                  }}
                />
              ) : (
                roleLabel(m.role)
              ),
          },
          {
            key: "joined",
            header: t("members.colAdded"),
            label: t("members.colAdded"),
            cell: (m) => <Time value={m.joined_at} />,
          },
          ...(canManage
            ? [
                {
                  key: "actions",
                  header: <span className="visually-hidden">{t("common.actions")}</span>,
                  label: t("common.actions"),
                  cell: (m: Member) => (
                    <Button
                      size="sm"
                      variant="danger"
                      aria-label={t("members.removeAria", { email: m.email })}
                      onClick={() => {
                        setConfirm(m);
                      }}
                    >
                      {t("common.remove")}
                    </Button>
                  ),
                },
              ]
            : []),
        ]}
      />
      <ConfirmDialog
        open={confirm !== null}
        title={t("members.removeTitle", { target: confirm?.email ?? t("members.memberFallback") })}
        description={t("members.removeDescription")}
        confirmLabel={t("members.removeConfirm")}
        destructive
        pending={remove.isPending}
        onCancel={() => {
          setConfirm(null);
        }}
        onConfirm={() => {
          if (!confirm) return;
          remove.mutate(confirm.user_id, {
            onSuccess: () => {
              toast.push({
                tone: "success",
                message: t("members.removedToast", { email: confirm.email }),
              });
              setConfirm(null);
            },
            onError: (err) => {
              setConfirm(null);
              onError(err);
            },
          });
        }}
      />
    </>
  );
}
