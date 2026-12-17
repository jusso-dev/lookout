import { t } from "../i18n";
import { describeError } from "../lib/errors";
import { Button } from "./Button";

export interface ErrorStateProps {
  title?: string;
  error: unknown;
  onRetry?: () => void;
  retrying?: boolean;
}

/** Inline error with retry and the API request id for support. */
export function ErrorState({
  title = t("common.errorStateTitle"),
  error,
  onRetry,
  retrying,
}: ErrorStateProps) {
  const { message, requestId } = describeError(error);
  return (
    <div role="alert" className="error-state">
      <h2 className="error-title">{title}</h2>
      <p>{message}</p>
      {requestId ? (
        <p className="error-request-id">
          {t("common.requestIdLabel")} <code>{requestId}</code>
        </p>
      ) : null}
      {onRetry ? (
        <div>
          <Button onClick={onRetry} loading={retrying}>
            {t("common.tryAgain")}
          </Button>
        </div>
      ) : null}
    </div>
  );
}
