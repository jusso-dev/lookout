import { Link } from "../components/Link";
import { t } from "../i18n";
import { useDocumentTitle } from "../lib/useDocumentTitle";

export function NotFoundPage() {
  useDocumentTitle(t("notFound.title"));
  return (
    <div className="stack">
      <h1>{t("notFound.title")}</h1>
      <p>{t("notFound.description")}</p>
      <ul>
        <li>
          <Link to="/">{t("notFound.goQueue")}</Link>
        </li>
        <li>
          <Link to="/watches">{t("notFound.seeWatches")}</Link>
        </li>
      </ul>
    </div>
  );
}
