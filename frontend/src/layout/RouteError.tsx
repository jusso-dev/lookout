import { isRouteErrorResponse, useRouteError } from "react-router";
import { isApiError } from "../api/client";
import { Link } from "../components/Link";
import { t } from "../i18n";
import { describeError } from "../lib/errors";
import { NotFoundPage } from "../pages/NotFoundPage";

/**
 * Route error boundary. 404s (router or API) get the not-found page; anything
 * else gets a plain message plus the request id when the API sent one.
 */
export function RouteError() {
  const error = useRouteError();
  if (isRouteErrorResponse(error) && error.status === 404) return <NotFoundPage />;
  if (isApiError(error) && error.status === 404) return <NotFoundPage />;

  const { message, requestId } = describeError(error);
  return (
    <div className="stack" role="alert">
      <h1>{t("routeError.heading")}</h1>
      <p>{message}</p>
      {requestId ? (
        <p className="muted">
          {t("common.requestIdLabel")} <code>{requestId}</code>. {t("routeError.requestIdHint")}
        </p>
      ) : null}
      <p>
        <Link to="/">{t("routeError.goQueue")}</Link>
      </p>
    </div>
  );
}
