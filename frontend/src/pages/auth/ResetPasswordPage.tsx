import { useState, type SubmitEvent } from "react";
import { Navigate, useSearchParams } from "react-router";
import { Button } from "../../components/Button";
import { ErrorSummary } from "../../components/ErrorSummary";
import { Input } from "../../components/Input";
import { Link } from "../../components/Link";
import { MIN_PASSWORD, useFormErrors, validateNewPassword } from "../../features/auth/form";
import { useConfirmPasswordReset, useSession } from "../../features/auth/hooks";
import { formatNumber, t } from "../../i18n";
import { useDocumentTitle } from "../../lib/useDocumentTitle";
import "../../features/auth/auth.css";

export function ResetPasswordPage() {
  useDocumentTitle(t("auth.resetTitle"));
  const [params] = useSearchParams();
  const session = useSession();
  const confirm = useConfirmPasswordReset();
  const initialToken = params.get("token") ?? "";
  const [token, setToken] = useState(initialToken);
  const [password, setPassword] = useState("");
  const [confirmPw, setConfirmPw] = useState("");
  const [done, setDone] = useState(false);
  const form = useFormErrors({
    token: "reset-token",
    new_password: "reset-password",
    confirm: "reset-confirm",
  });

  if (session.data?.authenticated) return <Navigate to="/" replace />;
  if (session.data?.auth_mode === "oidc") return <Navigate to="/login" replace />;

  const onSubmit = (e: SubmitEvent<HTMLFormElement>) => {
    e.preventDefault();
    const ok = form.check({
      token: token.trim() ? undefined : t("auth.resetTokenRequired"),
      new_password: validateNewPassword(password),
      confirm: password === confirmPw ? undefined : t("auth.passwordsDoNotMatch"),
    });
    if (!ok) return;
    confirm.mutate(
      { token: token.trim(), new_password: password },
      {
        onSuccess: () => {
          setDone(true);
        },
        onError: form.fail,
      },
    );
  };

  return (
    <main id="main" className="auth-page">
      <div className="auth-card stack">
        <h1 className="page-title">{t("auth.resetTitle")}</h1>
        {done ? (
          <div className="card stack-sm" role="status">
            <p>{t("auth.resetDone")}</p>
            <div>
              <Link to="/login" variant="button">
                {t("auth.signInButton")}
              </Link>
            </div>
          </div>
        ) : (
          <>
            <ErrorSummary errors={form.summary} focusKey={form.focusKey} />
            <form className="stack" noValidate onSubmit={onSubmit}>
              {!initialToken ? (
                <Input
                  id="reset-token"
                  label={t("auth.resetTokenLabel")}
                  autoComplete="off"
                  required
                  value={token}
                  error={form.errors.token}
                  onChange={(e) => {
                    setToken(e.target.value);
                  }}
                />
              ) : null}
              <Input
                id="reset-password"
                label={t("account.newPasswordLabel")}
                type="password"
                autoComplete="new-password"
                required
                hint={t("account.passwordMinHint", { min: formatNumber(MIN_PASSWORD) })}
                value={password}
                error={form.errors.new_password}
                onChange={(e) => {
                  setPassword(e.target.value);
                }}
              />
              <Input
                id="reset-confirm"
                label={t("auth.confirmNewPasswordLabel")}
                type="password"
                autoComplete="new-password"
                required
                value={confirmPw}
                error={form.errors.confirm}
                onChange={(e) => {
                  setConfirmPw(e.target.value);
                }}
              />
              <div>
                <Button type="submit" variant="primary" loading={confirm.isPending}>
                  {t("auth.updatePasswordButton")}
                </Button>
              </div>
            </form>
            <p>
              <Link to="/login">{t("auth.backToSignIn")}</Link>
            </p>
          </>
        )}
      </div>
    </main>
  );
}
