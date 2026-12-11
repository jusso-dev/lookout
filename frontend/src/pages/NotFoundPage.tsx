import { Link } from "../components/Link";
import { useDocumentTitle } from "../lib/useDocumentTitle";

export function NotFoundPage() {
  useDocumentTitle("Page not found");
  return (
    <div className="stack">
      <h1>Page not found</h1>
      <p>There is nothing at this address. It may have been deleted, or the link may be wrong.</p>
      <ul>
        <li>
          <Link to="/">Go to the review queue</Link>
        </li>
        <li>
          <Link to="/watches">See all watches</Link>
        </li>
      </ul>
    </div>
  );
}
