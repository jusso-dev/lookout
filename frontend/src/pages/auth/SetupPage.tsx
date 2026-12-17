import { useState, type SubmitEvent } from "react";
import { Navigate, useNavigate } from "react-router";
import { Button } from "../../components/Button";
import { ErrorSummary } from "../../components/ErrorSummary";
import { Input } from "../../components/Input";
import { useSession, useSetup } from "../../features/auth/hooks";
import {
  MIN_PASSWORD,
  useFormErrors,
  validateEmail,
  validateNewPassword,
} from "../../features/auth/form";
import { formatNumber, t } from "../../i18n";
import { useDocumentTitle } from "../../lib/useDocumentTitle";
import "../../features/auth/auth.css";

/** First run: create the owner account. Only reachable while no account exists. */
export function SetupPage() {
  useDocumentTitle(t("auth.setupTitle"));
  const navigate = useNavigate();
  const session = useSession();
  const setup = useSetup();
  const [values, setValues] = useState({
    display_name: "",
    email: "",
    password: "",
    confirm: "",
    workspace_name: "",
  });
  const form = useFormErrors({
    display_name: "setup-name",
    email: "setup-email",
    password: "setup-password",
    confirm: "setup-confirm",
    workspace_name: "setup-workspace",
  });

  if (session.data && !session.data.setup_required && !setup.isPending && !setup.isSuccess) {
    return <Navigate to={session.data.authenticated ? "/" : "/login"} replace />;
  }

  const set = (field: keyof typeof values) => (e: React.ChangeEvent<HTMLInputElement>) => {
    setValues((v) => ({ ...v, [field]: e.target.value }));
  };

  const onSubmit = (e: SubmitEvent<HTMLFormElement>) => {
    e.preventDefault();
    const ok = form.check({
      email: validateEmail(values.email),
      password: validateNewPassword(values.password),
      confirm: values.confirm === values.password ? undefined : t("auth.passwordsDoNotMatch"),
    });
    if (!ok) return;
    setup.mutate(
      {
        email: values.email.trim(),
        password: values.password,
        display_name: values.display_name.trim() || undefined,
        workspace_name: values.workspace_name.trim() || undefined,
      },
      { onSuccess: () => void navigate("/", { replace: true }), onError: form.fail },
    );
  };

  return (
    <main id="main" className="auth-page">
      <div className="auth-card stack">
        <div>
          <h1 className="page-title">{t("auth.setupTitle")}</h1>
          <p className="muted">{t("auth.setupDescription")}</p>
        </div>
        <ErrorSummary errors={form.summary} focusKey={form.focusKey} />
        <form className="stack" noValidate onSubmit={onSubmit}>
          <Input
            id="setup-name"
            label={t("auth.yourNameLabel")}
            autoComplete="name"
            value={values.display_name}
            error={form.errors.display_name}
            onChange={set("display_name")}
          />
          <Input
            id="setup-email"
            label={t("auth.emailLabel")}
            type="email"
            autoComplete="username"
            required
            value={values.email}
            error={form.errors.email}
            onChange={set("email")}
          />
          <Input
            id="setup-password"
            label={t("auth.passwordLabel")}
            type="password"
            autoComplete="new-password"
            required
            hint={t("auth.passwordHintPassphrase", { min: formatNumber(MIN_PASSWORD) })}
            value={values.password}
            error={form.errors.password}
            onChange={set("password")}
          />
          <Input
            id="setup-confirm"
            label={t("auth.confirmPasswordLabel")}
            type="password"
            autoComplete="new-password"
            required
            value={values.confirm}
            error={form.errors.confirm}
            onChange={set("confirm")}
          />
          <Input
            id="setup-workspace"
            label={t("auth.workspaceNameLabel")}
            hint={t("auth.workspaceNameHint")}
            placeholder={t("common.default")}
            value={values.workspace_name}
            error={form.errors.workspace_name}
            onChange={set("workspace_name")}
          />
          <div>
            <Button type="submit" variant="primary" loading={setup.isPending}>
              {t("auth.createAccountButton")}
            </Button>
          </div>
        </form>
      </div>
    </main>
  );
}
