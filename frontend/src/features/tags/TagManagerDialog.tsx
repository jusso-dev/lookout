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
      setCreateError("Enter a tag name");
      return;
    }
    setCreateError(null);
    createTag.mutate(
      { name: trimmed, colour: activeNewColour },
      {
        onSuccess: (tag) => {
          setNewName("");
          toast.push({ tone: "success", message: `Created tag "${tag.name}".` });
        },
        onError: (err) => {
          setCreateError(isApiError(err) ? err.message : "Could not create tag.");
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
      setEditError("Enter a tag name");
      return;
    }
    setEditError(null);
    updateTag.mutate(
      { id: editing.id, name: trimmed, colour: editColour },
      {
        onSuccess: (updated) => {
          setEditing(null);
          toast.push({ tone: "success", message: `Saved tag "${updated.name}".` });
        },
        onError: (err) => {
          setEditError(isApiError(err) ? err.message : "Could not save tag.");
        },
      },
    );
  }

  return (
    <>
      <Dialog
        open={open}
        title="Manage tags"
        description="Group watches with coloured labels. Deleting a tag removes the label only; watches keep running."
        onClose={onClose}
        footer={<Button onClick={onClose}>Done</Button>}
      >
        <div className="stack">
          <form className="stack-sm" noValidate onSubmit={handleCreate}>
            <Input
              label="New tag name"
              placeholder="e.g. Production"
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
                label="New tag colour"
              />
            ) : null}
            <div>
              <Button type="submit" variant="primary" size="sm" loading={createTag.isPending}>
                Create tag
              </Button>
            </div>
          </form>

          {tagsQuery.isPending ? (
            <Skeleton rows={3} label="Loading tags" />
          ) : tagsQuery.isError ? (
            <ErrorState
              title="Could not load tags"
              error={tagsQuery.error}
              onRetry={() => void tagsQuery.refetch()}
            />
          ) : items.length === 0 ? (
            <p className="muted">No tags created yet.</p>
          ) : (
            <ul className="tag-manager-list" aria-label="Existing tags">
              {items.map((tag) => (
                <li key={tag.id} className="tag-manager-item">
                  {editing?.id === tag.id ? (
                    <form className="stack-sm tag-edit-form" noValidate onSubmit={handleSaveEdit}>
                      <Input
                        label="Tag name"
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
                          label={`Colour for ${tag.name}`}
                        />
                      ) : null}
                      <div className="row">
                        <Button
                          type="submit"
                          variant="primary"
                          size="sm"
                          loading={updateTag.isPending}
                        >
                          Save
                        </Button>
                        <Button
                          size="sm"
                          onClick={() => {
                            setEditing(null);
                          }}
                        >
                          Cancel
                        </Button>
                      </div>
                    </form>
                  ) : (
                    <div className="row section-head">
                      <span className="row">
                        <TagBadge tag={tag} />
                        <span className="muted">
                          {tag.watch_count} {tag.watch_count === 1 ? "watch" : "watches"}
                        </span>
                      </span>
                      <span className="row">
                        <Button
                          size="sm"
                          onClick={() => {
                            startEdit(tag);
                          }}
                        >
                          Edit {tag.name}
                        </Button>
                        <Button
                          size="sm"
                          variant="danger"
                          onClick={() => {
                            setDeleting(tag);
                          }}
                        >
                          Delete {tag.name}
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
        title={deleting ? `Delete tag "${deleting.name}"?` : "Delete tag?"}
        description={
          <p>
            This removes the label from all watches. Your watches keep running and keep all of their
            history.
          </p>
        }
        confirmLabel="Delete tag"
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
              toast.push({ tone: "success", message: `Deleted tag "${target.name}".` });
            },
            onError: (err) => {
              setDeleting(null);
              toast.push({
                tone: "error",
                message: `Could not delete tag: ${err.message}`,
              });
            },
          });
        }}
      />
    </>
  );
}
