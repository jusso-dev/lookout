import { useState, type SubmitEvent } from "react";
import { Navigate, useNavigate, useSearchParams } from "react-router";
import { Button } from "../../components/Button";
import { ErrorSummary } from "../../components/ErrorSummary";
import { Input } from "../../components/Input";
import { useLogin, useSession } from "../../features/auth/hooks";
import { safeNext, useFormErrors, validateEmail } from "../../features/auth/form";
import { useDocumentTitle } from "../../lib/useDocumentTitle";
import "../../features/auth/auth.css";

export function LoginPage() {
  useDocumentTitle("Sign in");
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
      password: password ? undefined : "Enter your password",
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
        <h1 className="page-title">Sign in to Lookout</h1>
        <ErrorSummary errors={form.summary} focusKey={form.focusKey} />
        <form className="stack" noValidate onSubmit={onSubmit}>
          <Input
            id="login-email"
            label="Email"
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
            label="Password"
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
              Sign in
            </Button>
          </div>
        </form>
        <p className="muted">
          Forgot your password? Ask a workspace owner, or run{" "}
          <code>lookout reset-password --email you@example.com</code> on the server.
        </p>
      </div>
    </main>
  );
}
