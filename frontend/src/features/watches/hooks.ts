import {
  keepPreviousData,
  useInfiniteQuery,
  useMutation,
  useQuery,
  useQueryClient,
} from "@tanstack/react-query";
import { useApi } from "../../api/context";
import { keys } from "../../api/keys";
import type { OffsetPage, Watch, WatchInput, WatchPatch } from "../../api/types";

export const WATCH_PAGE_SIZE = 50;
export const CHANGE_PAGE_SIZE = 25;
/** Snapshots fetched to find recent errors. The API has no error filter yet. */
export const SNAPSHOT_SCAN = 100;
export const RECENT_ERROR_LIMIT = 20;

export function useWatchList(offset: number, tag?: string | null) {
  const api = useApi();
  return useQuery({
    queryKey: keys.watchList(offset, WATCH_PAGE_SIZE, tag),
    queryFn: ({ signal }) =>
      api.listWatches({ offset, limit: WATCH_PAGE_SIZE, tag: tag ?? undefined }, signal),
    placeholderData: keepPreviousData,
  });
}

export function useWatch(id: string, enabled = true) {
  const api = useApi();
  return useQuery({
    queryKey: keys.watch(id),
    queryFn: ({ signal }) => api.getWatch(id, signal),
    enabled: enabled && Boolean(id),
  });
}

export function useWatchChanges(id: string) {
  const api = useApi();
  return useInfiniteQuery({
    queryKey: keys.watchChanges(id),
    queryFn: ({ pageParam, signal }) =>
      api.listWatchChanges(id, { cursor: pageParam, limit: CHANGE_PAGE_SIZE }, signal),
    initialPageParam: null as string | null,
    getNextPageParam: (last) => last.next_cursor,
  });
}

export function useWatchSnapshots(id: string) {
  const api = useApi();
  return useQuery({
    queryKey: keys.watchSnapshots(id),
    queryFn: ({ signal }) => api.listWatchSnapshots(id, { limit: SNAPSHOT_SCAN }, signal),
  });
}

export function useRecentErrors(id: string) {
  const api = useApi();
  return useQuery({
    queryKey: keys.watchSnapshots(id),
    queryFn: ({ signal }) => api.listWatchSnapshots(id, { limit: SNAPSHOT_SCAN }, signal),
    select: (page) => page.items.filter((s) => s.error).slice(0, RECENT_ERROR_LIMIT),
  });
}

export function useWatchRetention(id: string) {
  const api = useApi();
  return useQuery({
    queryKey: keys.watchRetention(id),
    queryFn: ({ signal }) => api.getWatchRetention(id, signal),
    enabled: Boolean(id),
  });
}

export function useWatchStorage(id: string) {
  const api = useApi();
  return useQuery({
    queryKey: keys.watchStorage(id),
    queryFn: ({ signal }) => api.getWatchStorage(id, signal),
    enabled: Boolean(id),
  });
}

export function useSetBaseline(id: string) {
  const api = useApi();
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (snapshotId: string) => api.setWatchBaseline(id, snapshotId),
    onSuccess: (watch) => {
      qc.setQueryData(keys.watch(id), watch);
      void qc.invalidateQueries({ queryKey: keys.watches() });
    },
  });
}

export function useClearBaseline(id: string) {
  const api = useApi();
  const qc = useQueryClient();
  return useMutation({
    mutationFn: () => api.clearWatchBaseline(id),
    onSuccess: (watch) => {
      qc.setQueryData(keys.watch(id), watch);
      void qc.invalidateQueries({ queryKey: keys.watches() });
    },
  });
}

export function useSetWatchTags(id: string) {
  const api = useApi();
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (tagIds: string[]) => api.setWatchTags(id, tagIds),
    onSuccess: (watch) => {
      qc.setQueryData(keys.watch(id), watch);
      void qc.invalidateQueries({ queryKey: keys.watches() });
      void qc.invalidateQueries({ queryKey: keys.tags() });
    },
  });
}

export function useCreateWatch() {
  const api = useApi();
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (input: WatchInput) => api.createWatch(input),
    onSuccess: (watch) => {
      qc.setQueryData(keys.watch(watch.id), watch);
      void qc.invalidateQueries({ queryKey: keys.watches() });
    },
  });
}

export function useUpdateWatch(id: string) {
  const api = useApi();
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (patch: WatchPatch) => api.updateWatch(id, patch),
    onSuccess: (watch) => {
      qc.setQueryData(keys.watch(id), watch);
      void qc.invalidateQueries({ queryKey: keys.watches() });
    },
  });
}

/**
 * Pause or resume with optimistic UI: the detail and list caches flip
 * immediately and roll back if the PATCH fails.
 */
export function useSetEnabled(id: string) {
  const api = useApi();
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (enabled: boolean) => api.updateWatch(id, { enabled }),
    onMutate: async (enabled) => {
      await qc.cancelQueries({ queryKey: keys.watches() });
      const prevDetail = qc.getQueryData<Watch>(keys.watch(id));
      const prevLists = qc.getQueriesData<OffsetPage<Watch>>({ queryKey: ["watches", "list"] });
      if (prevDetail) qc.setQueryData(keys.watch(id), { ...prevDetail, enabled });
      for (const [key, page] of prevLists) {
        if (!page) continue;
        qc.setQueryData(key, {
          ...page,
          items: page.items.map((w) => (w.id === id ? { ...w, enabled } : w)),
        });
      }
      return { prevDetail, prevLists };
    },
    onError: (_err, _enabled, ctx) => {
      if (!ctx) return;
      if (ctx.prevDetail) qc.setQueryData(keys.watch(id), ctx.prevDetail);
      for (const [key, page] of ctx.prevLists) qc.setQueryData(key, page);
    },
    onSettled: () => {
      void qc.invalidateQueries({ queryKey: keys.watches() });
    },
  });
}

export function useDeleteWatch(id: string) {
  const api = useApi();
  const qc = useQueryClient();
  return useMutation({
    mutationFn: () => api.deleteWatch(id),
    onSuccess: () => {
      qc.removeQueries({ queryKey: keys.watch(id) });
      qc.removeQueries({ queryKey: keys.watchChanges(id) });
      qc.removeQueries({ queryKey: keys.watchSnapshots(id) });
      void qc.invalidateQueries({ queryKey: keys.watches() });
      void qc.invalidateQueries({ queryKey: keys.changes() });
    },
  });
}

export function useCheckNow(id: string) {
  const api = useApi();
  const qc = useQueryClient();
  return useMutation({
    mutationFn: () => api.checkWatch(id),
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: keys.watch(id) });
    },
  });
}
