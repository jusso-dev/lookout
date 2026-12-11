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
  title = "Could not load this",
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
          Request id: <code>{requestId}</code>
        </p>
      ) : null}
      {onRetry ? (
        <div>
          <Button onClick={onRetry} loading={retrying}>
            Try again
          </Button>
        </div>
      ) : null}
    </div>
  );
}
