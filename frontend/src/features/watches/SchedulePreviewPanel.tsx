import { useMutation } from "@tanstack/react-query";
import { useEffect, useRef } from "react";
import { isAbortError, isApiError } from "../../api/client";
import { useApi } from "../../api/context";
import type { SchedulePreviewInput } from "../../api/types";
import { Button } from "../../components/Button";
import { Spinner } from "../../components/Spinner";
import { formatDateTimeInZone } from "../../lib/format";

export interface SchedulePreviewPanelProps {
  input: SchedulePreviewInput;
  /** Return a client error string to block previewing invalid inputs. */
  validate?: () => string | null;
}

/**
 * Live schedule preview calling `POST /api/v1/schedules/preview` to show
 * the human-readable description and the next five runs in the chosen time zone.
 */
export function SchedulePreviewPanel({ input, validate }: SchedulePreviewPanelProps) {
  const api = useApi();
  const controller = useRef<AbortController | null>(null);
  const preview = useMutation({
    mutationFn: (body: SchedulePreviewInput) => {
      controller.current?.abort();
      const c = new AbortController();
      controller.current = c;
      return api.previewSchedule(body, c.signal);
    },
  });

  useEffect(
    () => () => {
      controller.current?.abort();
    },
    [],
  );

  function runPreview() {
    const err = validate?.() ?? null;
    if (err) return;
    preview.mutate(input);
  }

  const clientError = validate?.() ?? null;
  const tz = preview.data?.schedule.timezone ?? input.schedule?.timezone ?? "UTC";

  let serverError: string | null = null;
  if (preview.isError && !isAbortError(preview.error)) {
    if (isApiError(preview.error)) {
      const fields = preview.error.fieldErrors();
      serverError = Object.values(fields)[0] ?? preview.error.message;
    } else {
      serverError = "Could not preview schedule.";
    }
  }

  return (
    <section className="card stack-sm" aria-labelledby="schedule-preview-h">
      <div className="row section-head">
        <h3 id="schedule-preview-h" className="section-title">
          Schedule preview
        </h3>
        <Button
          size="sm"
          loading={preview.isPending}
          disabled={Boolean(clientError)}
          onClick={runPreview}
        >
          Preview next 5 runs
        </Button>
      </div>
      <div aria-live="polite" className="stack-sm">
        {clientError ? (
          <p className="field-error" role="alert">
            {clientError}
          </p>
        ) : preview.isPending ? (
          <p className="row">
            <Spinner size="sm" decorative /> Calculating upcoming runs...
          </p>
        ) : serverError ? (
          <p className="field-error" role="alert">
            {serverError}
          </p>
        ) : preview.isSuccess ? (
          <>
            {preview.data.description ? <p>{preview.data.description}</p> : null}
            <p className="muted">
              Next 5 runs in <code>{tz}</code>:
            </p>
            <ol className="schedule-runs">
              {preview.data.next_runs.map((iso, i) => (
                <li key={`${iso}-${i}`} className="mono">
                  <time dateTime={iso}>{formatDateTimeInZone(iso, tz)}</time>
                </li>
              ))}
            </ol>
          </>
        ) : (
          <p className="muted">
            Preview the schedule to verify the cron expression, time zone, and active hours before
            saving.
          </p>
        )}
      </div>
    </section>
  );
}
