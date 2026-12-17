import { useContext } from "react";
import { useNavigate } from "react-router";
import { Button } from "../../components/Button";
import { Link } from "../../components/Link";
import { useToast } from "../../components/toast-context";
import { t } from "../../i18n";
import { describeError } from "../../lib/errors";
import { useLogout, useMe, useSwitchWorkspace } from "./hooks";
import { SessionContext } from "./session-context";

/** Header controls: workspace switcher, account link and sign out. */
export function AccountMenu() {
  const session = useContext(SessionContext);
  if (!session || session.auth_mode === "none") return null;
  return <SignedInMenu />;
}

function SignedInMenu() {
  const navigate = useNavigate();
  const toast = useToast();
  const me = useMe();
  const logout = useLogout();
  const switchWs = useSwitchWorkspace();
  const workspaces = me.data?.workspaces ?? [];
  return (
    <div className="account-menu">
      {workspaces.length > 1 && me.data ? (
        <label className="theme-menu">
          <span className="theme-menu-label">{t("auth.workspace")}</span>
          <select
            className="select select-compact"
            value={me.data.workspace.id}
            disabled={switchWs.isPending}
            onChange={(e) => {
              switchWs.mutate(e.target.value, {
                onSuccess: (s) => {
                  toast.push({
                    tone: "info",
                    message: t("auth.switchedWorkspace", { name: s.workspace?.name ?? "" }),
                  });
                  void navigate("/");
                },
                onError: (err) => {
                  toast.push({ tone: "error", message: describeError(err).message });
                },
              });
            }}
          >
            {workspaces.map((w) => (
              <option key={w.id} value={w.id}>
                {w.name}
              </option>
            ))}
          </select>
        </label>
      ) : null}
      <Link to="/account">{t("auth.account")}</Link>
      <Button
        size="sm"
        variant="ghost"
        loading={logout.isPending}
        onClick={() => {
          logout.mutate(undefined, { onSettled: () => void navigate("/login") });
        }}
      >
        {t("auth.signOut")}
      </Button>
    </div>
  );
}
