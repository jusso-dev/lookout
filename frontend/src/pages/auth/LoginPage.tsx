import { useState, type SubmitEvent } from "react";
import { Navigate, useNavigate, useSearchParams } from "react-router";
import { useApi } from "../../api/context";
import { Button } from "../../components/Button";
import { ErrorSummary } from "../../components/ErrorSummary";
import { Input } from "../../components/Input";
import { Link } from "../../components/Link";
import { safeNext, useFormErrors, validateEmail } from "../../features/auth/form";
import { useLogin, useSession } from "../../features/auth/hooks";
import { t, type MessageKey } from "../../i18n";
import { useDocumentTitle } from "../../lib/useDocumentTitle";
import "../../features/auth/auth.css";

const OIDC_ERROR_KEYS: Record<string, MessageKey> = {
  oidc_denied: "auth.oidcError.denied",
  oidc_invalid_state: "auth.oidcError.invalidState",
  oidc_signup_disabled: "auth.oidcError.signupDisabled",
  oidc_account_disabled: "auth.oidcError.accountDisabled",
  oidc_no_workspace: "auth.oidcError.noWorkspace",
  oidc_failed: "auth.oidcError.failed",
};

export function LoginPage() {
  useDocumentTitle(t("auth.loginTitle"));
  const api = useApi();
  const [params] = useSearchParams();
  const navigate = useNavigate();
  const session = useSession();
  const login = useLogin();
  const [email, setEmail] = useState("");
  const [password, setPassword] = useState("");
  const form = useFormErrors({ email: "login-email", password: "login-password" });
  const next = safeNext(params.get("next"));
  const errorCode = params.get("error");
  const oidcErrorKey = errorCode ? OIDC_ERROR_KEYS[errorCode] : undefined;
  const oidcError = oidcErrorKey ? t(oidcErrorKey) : null;

  if (session.data?.setup_required) return <Navigate to="/setup" replace />;
  if (session.data?.authenticated && !login.isPending) return <Navigate to={next} replace />;

  const authMode = session.data?.auth_mode ?? "password";
  const oidcEnabled = session.data?.oidc_enabled ?? false;
  const oidcName = session.data?.oidc_provider_name || "OIDC";
  const passwordResetEnabled = session.data?.password_reset_enabled ?? false;
  const showPasswordForm = authMode !== "oidc";
  const oidcStartHref = `${api.baseUrl}/auth/oidc/start?next=${encodeURIComponent(next)}`;

  const onSubmit = (e: SubmitEvent<HTMLFormElement>) => {
    e.preventDefault();
    const ok = form.check({
      email: validateEmail(email),
      password: password ? undefined : t("auth.enterPassword"),
    });
    if (!ok) return;
    login.mutate(
      { email: email.trim(), password },
      { onSuccess: () => void navigate(next, { replace: true }), onError: form.fail },
    );
  };

  return (
    <main id="main" className="auth-page">
      <div className="auth-card stack">
        <h1 className="page-title">{t("auth.loginHeading")}</h1>
        {oidcError ? (
          <div className="error-summary" role="alert">
            <p>{oidcError}</p>
          </div>
        ) : null}
        {oidcEnabled ? (
          <div className="stack-sm">
            <a href={oidcStartHref} className="btn btn-primary auth-oidc-btn">
              {t("auth.signInWithProvider", { provider: oidcName })}
            </a>
          </div>
        ) : null}
        {showPasswordForm && oidcEnabled ? (
          <div className="auth-divider" aria-hidden="true">
            <span>{t("auth.orSignInWithEmail")}</span>
          </div>
        ) : null}
        {showPasswordForm ? (
          <>
            <ErrorSummary errors={form.summary} focusKey={form.focusKey} />
            <form className="stack" noValidate onSubmit={onSubmit}>
              <Input
                id="login-email"
                label={t("auth.emailLabel")}
                type="email"
                autoComplete="username"
                value={email}
                error={form.errors.email}
                onChange={(e) => {
                  setEmail(e.target.value);
                }}
              />
              <Input
                id="login-password"
                label={t("auth.passwordLabel")}
                type="password"
                autoComplete="current-password"
                value={password}
                error={form.errors.password}
                onChange={(e) => {
                  setPassword(e.target.value);
                }}
              />
              <div className="row">
                <Button type="submit" variant="primary" loading={login.isPending}>
                  {t("auth.signInButton")}
                </Button>
                {passwordResetEnabled ? (
                  <Link to="/forgot-password">{t("auth.forgotPasswordLink")}</Link>
                ) : null}
              </div>
            </form>
            {!passwordResetEnabled ? (
              <p className="muted">
                {t("auth.forgotPrefix")}{" "}
                <code>lookout admin reset-password --email you@example.com</code>{" "}
                {t("auth.forgotSuffix")}
              </p>
            ) : null}
          </>
        ) : null}
      </div>
    </main>
  );
}
