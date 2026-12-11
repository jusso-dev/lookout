import { useInfiniteQuery, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useApi } from "../../api/context";
import { keys } from "../../api/keys";
import type { ChangeDetail, ChangeSummary, CursorPage } from "../../api/types";

export const QUEUE_PAGE_SIZE = 50;
/** Unreviewed changes scanned to compute per-watch counts on the watches list. */
export const UNREVIEWED_SCAN = 200;

export function useChangeQueue(reviewed: boolean | undefined) {
  const api = useApi();
  return useInfiniteQuery({
    queryKey: keys.changeQueue(reviewed),
    queryFn: ({ pageParam, signal }) =>
      api.listChanges({ cursor: pageParam, limit: QUEUE_PAGE_SIZE, reviewed }, signal),
    initialPageParam: null as string | null,
    getNextPageParam: (last) => last.next_cursor,
  });
}

export interface UnreviewedCounts {
  byWatch: Map<string, number>;
  /** True when there were more unreviewed changes than were scanned. */
  capped: boolean;
}

/**
 * Per-watch unreviewed counts, derived from the cross-watch queue because
 * the watch resource does not carry a count yet.
 */
export function useUnreviewedCounts() {
  const api = useApi();
  return useQuery({
    queryKey: [...keys.changeQueue(false), "counts"],
    queryFn: ({ signal }) => api.listChanges({ limit: UNREVIEWED_SCAN, reviewed: false }, signal),
    select: (page): UnreviewedCounts => {
      const byWatch = new Map<string, number>();
      for (const c of page.items) byWatch.set(c.watch_id, (byWatch.get(c.watch_id) ?? 0) + 1);
      return { byWatch, capped: page.next_cursor !== null };
    },
  });
}

export function useChange(id: string) {
  const api = useApi();
  return useQuery({
    queryKey: keys.change(id),
    queryFn: ({ signal }) => api.getChange(id, signal),
  });
}

type Pages = { pages: CursorPage<ChangeSummary>[]; pageParams: unknown[] };

function patchReviewed<T extends ChangeSummary>(item: T, ids: Set<string>, at: string | null): T {
  return ids.has(item.id) ? { ...item, reviewed_at: at } : item;
}

/**
 * Mark one or more changes reviewed (or not). Updates every cached list and
 * detail optimistically, rolls back on failure. The API has no bulk endpoint,
 * so a bulk action sends one idempotent request per change.
 */
export function useSetReviewed() {
  const api = useApi();
  const qc = useQueryClient();
  return useMutation({
    mutationFn: async ({ ids, reviewed }: { ids: string[]; reviewed: boolean }) => {
      const fn = reviewed ? api.reviewChange : api.unreviewChange;
      const results = await Promise.allSettled(ids.map((id) => fn(id)));
      const failed = results.filter((r) => r.status === "rejected");
      if (failed.length > 0) throw (failed[0] as PromiseRejectedResult).reason;
    },
    onMutate: async ({ ids, reviewed }) => {
      await qc.cancelQueries({ queryKey: keys.changes() });
      const at = reviewed ? new Date().toISOString() : null;
      const idSet = new Set(ids);
      const snapshot = qc.getQueriesData({ queryKey: keys.changes() });
      for (const [key, data] of snapshot) {
        if (!data || typeof data !== "object") continue;
        if ("pages" in data) {
          const d = data as Pages;
          qc.setQueryData(key, {
            ...d,
            pages: d.pages.map((p) => ({
              ...p,
              items: p.items.map((c) => patchReviewed(c, idSet, at)),
            })),
          });
        } else if ("items" in data) {
          const d = data as CursorPage<ChangeSummary>;
          qc.setQueryData(key, { ...d, items: d.items.map((c) => patchReviewed(c, idSet, at)) });
        } else if ("diff" in data) {
          qc.setQueryData(key, patchReviewed(data as ChangeDetail, idSet, at));
        }
      }
      return { snapshot };
    },
    onError: (_e, _v, ctx) => {
      for (const [key, data] of ctx?.snapshot ?? []) qc.setQueryData(key, data);
    },
    onSettled: () => {
      void qc.invalidateQueries({ queryKey: keys.changes() });
    },
  });
}

export function useChangeDeliveries(id: string) {
  const api = useApi();
  return useQuery({
    queryKey: keys.changeDeliveries(id),
    queryFn: ({ signal }) => api.listChangeDeliveries(id, signal),
    select: (d) => d.items,
  });
}

/** Snapshot text. Bodies never change, so the cache never goes stale. */
export function useSnapshotBody(id: string | null | undefined, enabled: boolean) {
  const api = useApi();
  return useQuery({
    queryKey: keys.snapshotBody(id ?? "none"),
    queryFn: ({ signal }) => api.getSnapshotBody(id ?? "", signal),
    enabled: enabled && Boolean(id),
    staleTime: Infinity,
  });
}

export function useRules() {
  const api = useApi();
  return useQuery({
    queryKey: keys.rules(),
    queryFn: ({ signal }) => api.listRules(signal),
    select: (d) => new Map(d.items.map((r) => [r.id, r])),
    staleTime: Infinity,
  });
}

/** Re-run AI analysis (Epic 5). The endpoint ships with the AI backend. */
export function useAnalyseChange(id: string) {
  const api = useApi();
  const qc = useQueryClient();
  return useMutation({
    mutationFn: () => api.analyseChange(id),
    onSettled: () => {
      void qc.invalidateQueries({ queryKey: keys.change(id) });
    },
  });
}
