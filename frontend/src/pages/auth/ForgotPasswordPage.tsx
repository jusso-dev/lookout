import { useState, type SubmitEvent } from "react";
import { Navigate } from "react-router";
import { Button } from "../../components/Button";
import { ErrorSummary } from "../../components/ErrorSummary";
import { Input } from "../../components/Input";
import { Link } from "../../components/Link";
import { useFormErrors, validateEmail } from "../../features/auth/form";
import { useRequestPasswordReset, useSession } from "../../features/auth/hooks";
import { t } from "../../i18n";
import { useDocumentTitle } from "../../lib/useDocumentTitle";
import "../../features/auth/auth.css";

export function ForgotPasswordPage() {
  useDocumentTitle(t("auth.forgotTitle"));
  const session = useSession();
  const request = useRequestPasswordReset();
  const [email, setEmail] = useState("");
  const [sentMessage, setSentMessage] = useState<string | null>(null);
  const form = useFormErrors({ email: "forgot-email" });

  if (session.data?.authenticated) return <Navigate to="/" replace />;
  if (session.data?.auth_mode === "oidc") return <Navigate to="/login" replace />;

  const smtpEnabled = session.data?.password_reset_enabled ?? false;

  const onSubmit = (e: SubmitEvent<HTMLFormElement>) => {
    e.preventDefault();
    if (!form.check({ email: validateEmail(email) })) return;
    request.mutate(
      { email: email.trim() },
      {
        onSuccess: (res) => {
          setSentMessage(res.message);
        },
        onError: form.fail,
      },
    );
  };

  return (
    <main id="main" className="auth-page">
      <div className="auth-card stack">
        <h1 className="page-title">{t("auth.forgotHeading")}</h1>
        {!smtpEnabled ? (
          <div className="card stack-sm">
            <p>{t("auth.forgotSmtpDisabled")}</p>
            <p className="muted">
              {t("auth.forgotPrefix")}{" "}
              <code>lookout admin reset-password --email you@example.com</code>{" "}
              {t("auth.forgotSuffix")}
            </p>
          </div>
        ) : sentMessage ? (
          <div className="card stack-sm" role="status">
            <p>{sentMessage}</p>
            <p className="muted">{t("auth.forgotCheckInbox")}</p>
          </div>
        ) : (
          <>
            <p className="muted">{t("auth.forgotIntro")}</p>
            <ErrorSummary errors={form.summary} focusKey={form.focusKey} />
            <form className="stack" noValidate onSubmit={onSubmit}>
              <Input
                id="forgot-email"
                label={t("auth.emailLabel")}
                type="email"
                autoComplete="username"
                required
                value={email}
                error={form.errors.email}
                onChange={(e) => {
                  setEmail(e.target.value);
                }}
              />
              <div>
                <Button type="submit" variant="primary" loading={request.isPending}>
                  {t("auth.sendResetLink")}
                </Button>
              </div>
            </form>
          </>
        )}
        <p>
          <Link to="/login">{t("auth.backToSignIn")}</Link>
        </p>
      </div>
    </main>
  );
}
