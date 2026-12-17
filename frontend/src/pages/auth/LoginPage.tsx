import { useState, type SubmitEvent } from "react";
import { Navigate, useNavigate, useSearchParams } from "react-router";
import { Button } from "../../components/Button";
import { ErrorSummary } from "../../components/ErrorSummary";
import { Input } from "../../components/Input";
import { safeNext, useFormErrors, validateEmail } from "../../features/auth/form";
import { useLogin, useSession } from "../../features/auth/hooks";
import { t } from "../../i18n";
import { useDocumentTitle } from "../../lib/useDocumentTitle";
import "../../features/auth/auth.css";

export function LoginPage() {
  useDocumentTitle(t("auth.loginTitle"));
  const [params] = useSearchParams();
  const navigate = useNavigate();
  const session = useSession();
  const login = useLogin();
  const [email, setEmail] = useState("");
  const [password, setPassword] = useState("");
  const form = useFormErrors({ email: "login-email", password: "login-password" });
  const next = safeNext(params.get("next"));

  if (session.data?.setup_required) return <Navigate to="/setup" replace />;
  if (session.data?.authenticated && !login.isPending) return <Navigate to={next} replace />;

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
          <div>
            <Button type="submit" variant="primary" loading={login.isPending}>
              {t("auth.signInButton")}
            </Button>
          </div>
        </form>
        <p className="muted">
          {t("auth.forgotPrefix")} <code>lookout reset-password --email you@example.com</code>{" "}
          {t("auth.forgotSuffix")}
        </p>
      </div>
    </main>
  );
}
