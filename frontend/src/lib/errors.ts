import { isApiError } from "../api/client";
import { t } from "../i18n";

/** User-facing message and request id for any thrown value. */
export function describeError(error: unknown): { message: string; requestId: string | null } {
  if (isApiError(error)) return { message: error.message, requestId: error.requestId };
  if (error instanceof Error) return { message: error.message, requestId: null };
  return { message: t("common.somethingWentWrong"), requestId: null };
}
