import { useState } from "react";
import { isApiError } from "../../api/client";
import type { Watch } from "../../api/types";
import { Button } from "../../components/Button";
import { Dialog } from "../../components/Dialog";
import { Input } from "../../components/Input";
import { Skeleton } from "../../components/Skeleton";
import { ErrorState } from "../../components/ErrorState";
import { useToast } from "../../components/toast-context";
import { t } from "../../i18n";
import { FilterPreviewPanel } from "../watches/FilterPreviewPanel";
import { useUpdateWatch, useWatch } from "../watches/hooks";
import { validateSelectorField } from "../watches/validation";
import { suggestSelector } from "./suggest";

export interface AddIgnoreSelectorProps {
  watchId: string;
  /** Text of the first changed line, used to suggest a selector. */
  hint?: string;
}

/**
 * "Ignore this region" from the change view: pick a CSS selector, preview
 * what it matches, then add it to the watch's ignore list. The API
 * validates the selector before saving; the next check uses it.
 */
export function AddIgnoreSelector({ watchId, hint = "" }: AddIgnoreSelectorProps) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <Button
        onClick={() => {
          setOpen(true);
        }}
      >
        {t("ignoreDialog.trigger")}
      </Button>
      <Dialog
        open={open}
        onClose={() => {
          setOpen(false);
        }}
        title={t("ignoreDialog.title")}
        description={<p>{t("ignoreDialog.description")}</p>}
      >
        {open ? (
          <IgnoreForm
            watchId={watchId}
            initial={suggestSelector(hint)}
            onDone={() => {
              setOpen(false);
            }}
          />
        ) : null}
      </Dialog>
    </>
  );
}

function IgnoreForm({
  watchId,
  initial,
  onDone,
}: {
  watchId: string;
  initial: string;
  onDone: () => void;
}) {
  const watch = useWatch(watchId);
  const update = useUpdateWatch(watchId);
  const toast = useToast();
  const [selector, setSelector] = useState(initial);
  const [error, setError] = useState<string | undefined>();

  if (watch.isPending) return <Skeleton rows={2} label={t("watchDetail.loading")} />;
  if (watch.isError) {
    return (
      <ErrorState
        title={t("ignoreDialog.watchError")}
        error={watch.error}
        onRetry={() => void watch.refetch()}
      />
    );
  }
  const w: Watch = watch.data;
  const trimmed = selector.trim();
  const check = (): string | undefined => {
    if (!trimmed) return t("ignoreDialog.enterSelector");
    if (w.ignore_selectors.includes(trimmed)) return t("ignoreDialog.alreadyIgnored");
    return validateSelectorField([trimmed]);
  };

  return (
    <form
      className="stack"
      noValidate
      onSubmit={(e) => {
        e.preventDefault();
        const msg = check();
        setError(msg);
        if (msg) return;
        update.mutate(
          { ignore_selectors: [...w.ignore_selectors, trimmed] },
          {
            onSuccess: () => {
              toast.push({
                tone: "success",
                message: t("ignoreDialog.addedToast", { selector: trimmed }),
              });
              onDone();
            },
            onError: (err) => {
              const fields = isApiError(err) ? err.fieldErrors() : {};
              setError(fields.ignore_selectors ?? err.message);
            },
          },
        );
      }}
    >
      <Input
        label={t("ignoreDialog.selectorLabel")}
        required
        spellCheck={false}
        autoComplete="off"
        placeholder=".timestamp, #ad-slot"
        hint={
          w.ignore_selectors.length > 0
            ? t("ignoreDialog.alreadyIgnoredHint", { selectors: w.ignore_selectors.join(", ") })
            : t("ignoreDialog.defaultHint")
        }
        error={error}
        value={selector}
        onChange={(e) => {
          setSelector(e.target.value);
        }}
      />
      <FilterPreviewPanel
        input={{
          url: w.url,
          include_selectors: w.include_selectors,
          exclude_selectors: w.exclude_selectors,
          ignore_selectors: trimmed ? [...w.ignore_selectors, trimmed] : w.ignore_selectors,
        }}
        validate={() => {
          const msg = check();
          setError(msg);
          return msg ?? null;
        }}
        buttonLabel={t("ignoreDialog.previewButton")}
      />
      <div className="dialog-footer">
        <Button onClick={onDone}>{t("common.cancel")}</Button>
        <Button type="submit" variant="primary" loading={update.isPending}>
          {t("ignoreDialog.submitButton")}
        </Button>
      </div>
    </form>
  );
}
