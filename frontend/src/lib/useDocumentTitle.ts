import { useEffect } from "react";

/** Set a page title so each route is announced and identifiable in tabs and history. */
export function useDocumentTitle(title: string) {
  useEffect(() => {
    document.title = title ? `${title} · Lookout` : "Lookout";
  }, [title]);
}
