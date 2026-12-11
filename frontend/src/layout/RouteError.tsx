import { isRouteErrorResponse, useRouteError } from "react-router";
import { describeError } from "../lib/errors";
import { Link } from "../components/Link";
import { NotFoundPage } from "../pages/NotFoundPage";
import { isApiError } from "../api/client";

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
      <h1>Something went wrong</h1>
      <p>{message}</p>
      {requestId ? (
        <p className="muted">
          Request id: <code>{requestId}</code>. Include it when you report the problem.
        </p>
      ) : null}
      <p>
        <Link to="/">Go to the review queue</Link>
      </p>
    </div>
  );
}
