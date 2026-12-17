import { useEffect } from "react";
import { t } from "../i18n";

/** Set a page title so each route is announced and identifiable in tabs and history. */
export function useDocumentTitle(title: string) {
  useEffect(() => {
    document.title = title ? t("app.documentTitle", { title }) : t("app.name");
  }, [title]);
}
