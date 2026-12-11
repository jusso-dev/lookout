import { PageHeader } from "../components/PageHeader";
import { useDocumentTitle } from "../lib/useDocumentTitle";

export function ChannelsPage() {
  useDocumentTitle("Alert channels");
  return (
    <>
      <PageHeader title="Alert channels" />
      <p className="muted">Webhook and email channels are not configurable from the UI yet.</p>
    </>
  );
}

export function LoginPage() {
  useDocumentTitle("Sign in");
  return (
    <>
      <PageHeader title="Sign in" />
      <p className="muted">
        This instance has no sign-in yet. Restrict access at the network or reverse proxy until
        accounts are available.
      </p>
    </>
  );
}
