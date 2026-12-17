import { useId, useState } from "react";
import { isApiError } from "../../api/client";
import { Button } from "../../components/Button";
import { Input } from "../../components/Input";
import { useToast } from "../../components/toast-context";
import { t } from "../../i18n";
import { useCreateTag, useTags } from "./hooks";
import { PalettePicker } from "./PalettePicker";
import { TagBadge } from "./TagBadge";

export interface TagPickerProps {
  selectedIds: string[];
  onChange: (ids: string[]) => void;
  disabled?: boolean;
  /** Allow creating a new tag inline when typing a name that does not exist yet. */
  allowCreate?: boolean;
  label?: string;
}

/**
 * Multi-select tag picker with create-on-type and accessible palette colour selection.
 */
export function TagPicker({
  selectedIds,
  onChange,
  disabled = false,
  allowCreate = true,
  label = t("tags.pickerDefaultLabel"),
}: TagPickerProps) {
  const id = useId();
  const tagsQuery = useTags();
  const createTag = useCreateTag();
  const toast = useToast();
  const [query, setQuery] = useState("");
  const [colour, setColour] = useState<string>("");
  const [createError, setCreateError] = useState<string | null>(null);

  const items = tagsQuery.data?.items ?? [];
  const palette = tagsQuery.data?.palette ?? [];
  const activeColour = colour || palette[0]?.hex || "#0F766E";

  const trimmed = query.trim();
  const filtered = trimmed
    ? items.filter((t) => t.name.toLowerCase().includes(trimmed.toLowerCase()))
    : items;
  const exactMatch = items.some((t) => t.name.toLowerCase() === trimmed.toLowerCase());
  const canCreate = allowCreate && !disabled && trimmed.length > 0 && !exactMatch;

  function toggle(tagId: string) {
    if (selectedIds.includes(tagId)) {
      onChange(selectedIds.filter((x) => x !== tagId));
    } else {
      onChange([...selectedIds, tagId]);
    }
  }

  function handleCreate() {
    if (!canCreate || createTag.isPending) return;
    setCreateError(null);
    createTag.mutate(
      { name: trimmed, colour: activeColour },
      {
        onSuccess: (created) => {
          onChange([...selectedIds, created.id]);
          setQuery("");
          toast.push({ tone: "success", message: t("tags.createdToast", { name: created.name }) });
        },
        onError: (err) => {
          setCreateError(isApiError(err) ? err.message : t("tags.createFailed"));
        },
      },
    );
  }

  return (
    <div className="stack-sm">
      <Input
        id={id}
        label={label}
        hint={t("tags.pickerHint")}
        placeholder={t("tags.pickerPlaceholder")}
        value={query}
        disabled={disabled}
        error={createError ?? undefined}
        onChange={(e) => {
          setQuery(e.target.value);
          setCreateError(null);
        }}
        onKeyDown={(e) => {
          if (e.key === "Enter" && canCreate) {
            e.preventDefault();
            handleCreate();
          }
        }}
      />

      {canCreate ? (
        <div className="card stack-sm tag-create-inline">
          <div className="row">
            <span>
              {t("tags.createInlinePrefix")} <strong>{trimmed}</strong>
            </span>
            <Button
              size="sm"
              variant="primary"
              loading={createTag.isPending}
              onClick={handleCreate}
            >
              {t("tags.createButton")}
            </Button>
          </div>
          {palette.length > 0 ? (
            <PalettePicker
              palette={palette}
              value={activeColour}
              onChange={setColour}
              label={t("tags.colourForNewTag", { name: trimmed })}
            />
          ) : null}
        </div>
      ) : null}

      {tagsQuery.isPending ? (
        <p className="muted">{t("tags.loadingInline")}</p>
      ) : tagsQuery.isError ? (
        <p className="field-error" role="alert">
          {t("tags.loadErrorInline", { message: tagsQuery.error.message })}
        </p>
      ) : filtered.length === 0 ? (
        <p className="muted">{items.length === 0 ? t("tags.noneYetHint") : t("tags.noMatching")}</p>
      ) : (
        <ul className="tag-picker-list" aria-label={label}>
          {filtered.map((tag) => {
            const checked = selectedIds.includes(tag.id);
            return (
              <li key={tag.id}>
                <label className="tag-picker-option">
                  <input
                    type="checkbox"
                    checked={checked}
                    disabled={disabled}
                    onChange={() => {
                      toggle(tag.id);
                    }}
                  />
                  <TagBadge tag={tag} />
                </label>
              </li>
            );
          })}
        </ul>
      )}
    </div>
  );
}
