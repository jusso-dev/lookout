import { useNavigate, useParams } from "react-router";
import { ErrorState } from "../components/ErrorState";
import { Link } from "../components/Link";
import { PageHeader } from "../components/PageHeader";
import { Skeleton } from "../components/Skeleton";
import { useToast } from "../components/toast-context";
import { useCreateWatch, useUpdateWatch, useWatch } from "../features/watches/hooks";
import { WatchForm } from "../features/watches/WatchForm";
import { useDocumentTitle } from "../lib/useDocumentTitle";
import { watchLabel } from "../lib/watchStatus";
import { NotFoundPage } from "./NotFoundPage";
import { isApiError } from "../api/client";

export function NewWatchPage() {
  useDocumentTitle("Add watch");
  const navigate = useNavigate();
  const toast = useToast();
  const create = useCreateWatch();
  return (
    <>
      <PageHeader title="Add watch" back={<Link to="/watches">Back to watches</Link>} />
      <WatchForm
        submitLabel="Add watch"
        onCancel={() => void navigate("/watches")}
        onSubmit={async (input) => {
          const watch = await create.mutateAsync(input);
          toast.push({ tone: "success", message: `Added ${watchLabel(watch)}.` });
          await navigate(`/watches/${watch.id}`);
        }}
      />
    </>
  );
}

export function EditWatchPage() {
  const { id = "" } = useParams();
  const navigate = useNavigate();
  const toast = useToast();
  const watch = useWatch(id);
  const update = useUpdateWatch(id);
  useDocumentTitle(watch.data ? `Edit ${watchLabel(watch.data)}` : "Edit watch");

  if (watch.isPending) return <Skeleton rows={6} label="Loading watch" />;
  if (watch.isError) {
    if (isApiError(watch.error) && watch.error.status === 404) return <NotFoundPage />;
    return (
      <ErrorState
        title="Could not load this watch"
        error={watch.error}
        onRetry={() => void watch.refetch()}
        retrying={watch.isFetching}
      />
    );
  }

  return (
    <>
      <PageHeader
        title={`Edit ${watchLabel(watch.data)}`}
        back={<Link to={`/watches/${id}`}>Back to watch</Link>}
      />
      <WatchForm
        watch={watch.data}
        submitLabel="Save changes"
        onCancel={() => void navigate(`/watches/${id}`)}
        onSubmit={async (input) => {
          const saved = await update.mutateAsync(input);
          toast.push({ tone: "success", message: `Saved ${watchLabel(saved)}.` });
          await navigate(`/watches/${id}`);
        }}
      />
    </>
  );
}
