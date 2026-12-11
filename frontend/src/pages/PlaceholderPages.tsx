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
