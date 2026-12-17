import { useState, type SubmitEvent } from "react";
import { isApiError } from "../../api/client";
import type { Tag } from "../../api/types";
import { Button } from "../../components/Button";
import { ConfirmDialog } from "../../components/ConfirmDialog";
import { Dialog } from "../../components/Dialog";
import { ErrorState } from "../../components/ErrorState";
import { Input } from "../../components/Input";
import { Skeleton } from "../../components/Skeleton";
import { useToast } from "../../components/toast-context";
import { plural, t } from "../../i18n";
import { useCreateTag, useDeleteTag, useTags, useUpdateTag } from "./hooks";
import { PalettePicker } from "./PalettePicker";
import { TagBadge } from "./TagBadge";

export interface TagManagerDialogProps {
  open: boolean;
  onClose: () => void;
}

/**
 * Full tag CRUD dialog: create, rename/recolour, and delete tags with confirmation.
 */
export function TagManagerDialog({ open, onClose }: TagManagerDialogProps) {
  const tagsQuery = useTags();
  const createTag = useCreateTag();
  const updateTag = useUpdateTag();
  const deleteTag = useDeleteTag();
  const toast = useToast();

  const [newName, setNewName] = useState("");
  const [newColour, setNewColour] = useState("");
  const [createError, setCreateError] = useState<string | null>(null);

  const [editing, setEditing] = useState<Tag | null>(null);
  const [editName, setEditName] = useState("");
  const [editColour, setEditColour] = useState("");
  const [editError, setEditError] = useState<string | null>(null);

  const [deleting, setDeleting] = useState<Tag | null>(null);

  const items = tagsQuery.data?.items ?? [];
  const palette = tagsQuery.data?.palette ?? [];
  const activeNewColour = newColour || palette[0]?.hex || "#0F766E";

  function handleCreate(e: SubmitEvent<HTMLFormElement>) {
    e.preventDefault();
    const trimmed = newName.trim();
    if (!trimmed) {
      setCreateError(t("tags.enterName"));
      return;
    }
    setCreateError(null);
    createTag.mutate(
      { name: trimmed, colour: activeNewColour },
      {
        onSuccess: (tag) => {
          setNewName("");
          toast.push({ tone: "success", message: t("tags.createdToast", { name: tag.name }) });
        },
        onError: (err) => {
          setCreateError(isApiError(err) ? err.message : t("tags.createFailed"));
        },
      },
    );
  }

  function startEdit(tag: Tag) {
    setEditing(tag);
    setEditName(tag.name);
    setEditColour(tag.colour);
    setEditError(null);
  }

  function handleSaveEdit(e: SubmitEvent<HTMLFormElement>) {
    e.preventDefault();
    if (!editing) return;
    const trimmed = editName.trim();
    if (!trimmed) {
      setEditError(t("tags.enterName"));
      return;
    }
    setEditError(null);
    updateTag.mutate(
      { id: editing.id, name: trimmed, colour: editColour },
      {
        onSuccess: (updated) => {
          setEditing(null);
          toast.push({ tone: "success", message: t("tags.savedToast", { name: updated.name }) });
        },
        onError: (err) => {
          setEditError(isApiError(err) ? err.message : t("tags.saveFailed"));
        },
      },
    );
  }

  return (
    <>
      <Dialog
        open={open}
        title={t("tags.managerTitle")}
        description={t("tags.managerDescription")}
        onClose={onClose}
        footer={<Button onClick={onClose}>{t("common.done")}</Button>}
      >
        <div className="stack">
          <form className="stack-sm" noValidate onSubmit={handleCreate}>
            <Input
              label={t("tags.newNameLabel")}
              placeholder={t("tags.newNamePlaceholder")}
              value={newName}
              error={createError ?? undefined}
              onChange={(e) => {
                setNewName(e.target.value);
                setCreateError(null);
              }}
            />
            {palette.length > 0 ? (
              <PalettePicker
                palette={palette}
                value={activeNewColour}
                onChange={setNewColour}
                label={t("tags.newColourLabel")}
              />
            ) : null}
            <div>
              <Button type="submit" variant="primary" size="sm" loading={createTag.isPending}>
                {t("tags.createButton")}
              </Button>
            </div>
          </form>

          {tagsQuery.isPending ? (
            <Skeleton rows={3} label={t("tags.loading")} />
          ) : tagsQuery.isError ? (
            <ErrorState
              title={t("tags.loadErrorTitle")}
              error={tagsQuery.error}
              onRetry={() => void tagsQuery.refetch()}
            />
          ) : items.length === 0 ? (
            <p className="muted">{t("tags.noneCreated")}</p>
          ) : (
            <ul className="tag-manager-list" aria-label={t("tags.existingAria")}>
              {items.map((tag) => (
                <li key={tag.id} className="tag-manager-item">
                  {editing?.id === tag.id ? (
                    <form className="stack-sm tag-edit-form" noValidate onSubmit={handleSaveEdit}>
                      <Input
                        label={t("tags.tagNameLabel")}
                        value={editName}
                        error={editError ?? undefined}
                        onChange={(e) => {
                          setEditName(e.target.value);
                          setEditError(null);
                        }}
                      />
                      {palette.length > 0 ? (
                        <PalettePicker
                          palette={palette}
                          value={editColour}
                          onChange={setEditColour}
                          label={t("tags.colourForLabel", { name: tag.name })}
                        />
                      ) : null}
                      <div className="row">
                        <Button
                          type="submit"
                          variant="primary"
                          size="sm"
                          loading={updateTag.isPending}
                        >
                          {t("common.save")}
                        </Button>
                        <Button
                          size="sm"
                          onClick={() => {
                            setEditing(null);
                          }}
                        >
                          {t("common.cancel")}
                        </Button>
                      </div>
                    </form>
                  ) : (
                    <div className="row section-head">
                      <span className="row">
                        <TagBadge tag={tag} />
                        <span className="muted">
                          {plural(tag.watch_count, "watches.countSingular", "watches.countPlural")}
                        </span>
                      </span>
                      <span className="row">
                        <Button
                          size="sm"
                          onClick={() => {
                            startEdit(tag);
                          }}
                        >
                          {t("tags.editTagButton", { name: tag.name })}
                        </Button>
                        <Button
                          size="sm"
                          variant="danger"
                          onClick={() => {
                            setDeleting(tag);
                          }}
                        >
                          {t("tags.deleteTagButton", { name: tag.name })}
                        </Button>
                      </span>
                    </div>
                  )}
                </li>
              ))}
            </ul>
          )}
        </div>
      </Dialog>

      <ConfirmDialog
        open={Boolean(deleting)}
        destructive
        title={
          deleting ? t("tags.deleteTitle", { name: deleting.name }) : t("tags.deleteTitleFallback")
        }
        description={<p>{t("tags.deleteDescription")}</p>}
        confirmLabel={t("tags.deleteConfirm")}
        pending={deleteTag.isPending}
        onCancel={() => {
          setDeleting(null);
        }}
        onConfirm={() => {
          if (!deleting) return;
          const target = deleting;
          deleteTag.mutate(target.id, {
            onSuccess: () => {
              setDeleting(null);
              toast.push({
                tone: "success",
                message: t("tags.deletedToast", { name: target.name }),
              });
            },
            onError: (err) => {
              setDeleting(null);
              toast.push({
                tone: "error",
                message: t("tags.deleteFailed", { message: err.message }),
              });
            },
          });
        }}
      />
    </>
  );
}
