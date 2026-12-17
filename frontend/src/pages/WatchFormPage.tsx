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
import { t } from "../i18n";
import { useDocumentTitle } from "../lib/useDocumentTitle";
import { watchLabel } from "../lib/watchStatus";
import { NotFoundPage } from "./NotFoundPage";
import { isApiError } from "../api/client";

const VALID_TABS: readonly WatchTabId[] = [
  "general",
  "filters",
  "visual",
  "schedule",
  "request",
  "triggers",
  "defacement",
];

function parseTab(raw: string | null): WatchTabId {
  return VALID_TABS.includes(raw as WatchTabId) ? (raw as WatchTabId) : "general";
}

export function NewWatchPage() {
  useDocumentTitle(t("watchFormPage.newTitle"));
  const navigate = useNavigate();
  const [params] = useSearchParams();
  const api = useApi();
  const toast = useToast();
  const create = useCreateWatch();
  return (
    <>
      <PageHeader
        title={t("watchFormPage.newTitle")}
        back={<Link to="/watches">{t("watchFormPage.backToWatches")}</Link>}
      />
      <WatchForm
        submitLabel={t("watchFormPage.newTitle")}
        initialTab={parseTab(params.get("tab"))}
        onCancel={() => void navigate("/watches")}
        onSubmit={async (input, tagIds) => {
          const watch = await create.mutateAsync(input);
          if (tagIds.length > 0) {
            await api.setWatchTags(watch.id, tagIds);
          }
          toast.push({
            tone: "success",
            message: t("watchFormPage.addedToast", { label: watchLabel(watch) }),
          });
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
  useDocumentTitle(
    watch.data
      ? t("watchFormPage.editTitle", { label: watchLabel(watch.data) })
      : t("watchFormPage.editTitleFallback"),
  );

  if (watch.isPending) return <Skeleton rows={6} label={t("watchDetail.loading")} />;
  if (watch.isError) {
    if (isApiError(watch.error) && watch.error.status === 404) return <NotFoundPage />;
    return (
      <ErrorState
        title={t("watchDetail.errorTitle")}
        error={watch.error}
        onRetry={() => void watch.refetch()}
        retrying={watch.isFetching}
      />
    );
  }

  const initialTagIds = watch.data.tags.map((tItem) => tItem.id);

  return (
    <>
      <PageHeader
        title={t("watchFormPage.editTitle", { label: watchLabel(watch.data) })}
        back={<Link to={`/watches/${id}`}>{t("watchFormPage.backToWatch")}</Link>}
      />
      <WatchForm
        watch={watch.data}
        submitLabel={t("watchFormPage.saveChanges")}
        initialTab={parseTab(params.get("tab"))}
        onCancel={() => void navigate(`/watches/${id}`)}
        onSubmit={async (input, tagIds) => {
          const saved = await update.mutateAsync(input);
          const sameTags =
            tagIds.length === initialTagIds.length &&
            tagIds.every((tId) => initialTagIds.includes(tId));
          if (!sameTags) {
            await setWatchTags.mutateAsync(tagIds);
          }
          toast.push({
            tone: "success",
            message: t("watchFormPage.savedToast", { label: watchLabel(saved) }),
          });
          await navigate(`/watches/${id}`);
        }}
      />
    </>
  );
}
