import { useNavigate, useParams, useSearchParams } from "react-router";
import { useApi } from "../api/context";
import { ErrorState } from "../components/ErrorState";
import { Link } from "../components/Link";
import { PageHeader } from "../components/PageHeader";
import { Skeleton } from "../components/Skeleton";
import { useToast } from "../components/toast-context";
import {
  useCreateWatch,
  useSetWatchTags,
  useUpdateWatch,
  useWatch,
} from "../features/watches/hooks";
import { WatchForm, type WatchTabId } from "../features/watches/WatchForm";
import { useDocumentTitle } from "../lib/useDocumentTitle";
import { watchLabel } from "../lib/watchStatus";
import { NotFoundPage } from "./NotFoundPage";
import { isApiError } from "../api/client";

const VALID_TABS: readonly WatchTabId[] = [
  "general",
  "filters",
  "schedule",
  "request",
  "triggers",
  "defacement",
];

function parseTab(raw: string | null): WatchTabId {
  return VALID_TABS.includes(raw as WatchTabId) ? (raw as WatchTabId) : "general";
}

export function NewWatchPage() {
  useDocumentTitle("Add watch");
  const navigate = useNavigate();
  const [params] = useSearchParams();
  const api = useApi();
  const toast = useToast();
  const create = useCreateWatch();
  return (
    <>
      <PageHeader title="Add watch" back={<Link to="/watches">Back to watches</Link>} />
      <WatchForm
        submitLabel="Add watch"
        initialTab={parseTab(params.get("tab"))}
        onCancel={() => void navigate("/watches")}
        onSubmit={async (input, tagIds) => {
          const watch = await create.mutateAsync(input);
          if (tagIds.length > 0) {
            await api.setWatchTags(watch.id, tagIds);
          }
          toast.push({ tone: "success", message: `Added ${watchLabel(watch)}.` });
          await navigate(`/watches/${watch.id}`);
        }}
      />
    </>
  );
}

export function EditWatchPage() {
  const { id = "" } = useParams();
  const [params] = useSearchParams();
  const navigate = useNavigate();
  const toast = useToast();
  const watch = useWatch(id);
  const update = useUpdateWatch(id);
  const setWatchTags = useSetWatchTags(id);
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

  const initialTagIds = (watch.data.tags ?? []).map((t) => t.id);

  return (
    <>
      <PageHeader
        title={`Edit ${watchLabel(watch.data)}`}
        back={<Link to={`/watches/${id}`}>Back to watch</Link>}
      />
      <WatchForm
        watch={watch.data}
        submitLabel="Save changes"
        initialTab={parseTab(params.get("tab"))}
        onCancel={() => void navigate(`/watches/${id}`)}
        onSubmit={async (input, tagIds) => {
          const saved = await update.mutateAsync(input);
          const sameTags =
            tagIds.length === initialTagIds.length &&
            tagIds.every((t) => initialTagIds.includes(t));
          if (!sameTags) {
            await setWatchTags.mutateAsync(tagIds);
          }
          toast.push({ tone: "success", message: `Saved ${watchLabel(saved)}.` });
          await navigate(`/watches/${id}`);
        }}
      />
    </>
  );
}
