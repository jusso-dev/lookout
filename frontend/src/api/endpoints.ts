import type { ApiClient } from "./client";
import type {
  ChangeDetail,
  ChangeSummary,
  CursorPage,
  OffsetPage,
  Snapshot,
  Watch,
  WatchInput,
  WatchPatch,
} from "./types";

type Signal = AbortSignal | undefined;

const enc = encodeURIComponent;

/** Typed endpoint functions. One per route in the shared API contract. */
export function createEndpoints(client: ApiClient) {
  const r = client.request.bind(client);
  return {
    listWatches: (p: { limit: number; offset: number }, signal?: Signal) =>
      r<OffsetPage<Watch>>("GET", "/watches", { query: p, signal }),
    getWatch: (id: string, signal?: Signal) => r<Watch>("GET", `/watches/${enc(id)}`, { signal }),
    createWatch: (body: WatchInput) => r<Watch>("POST", "/watches", { body }),
    updateWatch: (id: string, body: WatchPatch) =>
      r<Watch>("PATCH", `/watches/${enc(id)}`, { body }),
    deleteWatch: (id: string) => r<undefined>("DELETE", `/watches/${enc(id)}`),
    /** Not in the wave-1 contract yet; Epic 1 lists it as "run now". */
    checkWatch: (id: string) => r<unknown>("POST", `/watches/${enc(id)}/check`),

    listWatchChanges: (id: string, p: { cursor?: string | null; limit: number }, signal?: Signal) =>
      r<CursorPage<ChangeSummary>>("GET", `/watches/${enc(id)}/changes`, { query: p, signal }),
    listWatchSnapshots: (
      id: string,
      p: { cursor?: string | null; limit: number },
      signal?: Signal,
    ) => r<CursorPage<Snapshot>>("GET", `/watches/${enc(id)}/snapshots`, { query: p, signal }),

    listChanges: (
      p: { cursor?: string | null; limit: number; reviewed?: boolean },
      signal?: Signal,
    ) => r<CursorPage<ChangeSummary>>("GET", "/changes", { query: p, signal }),
    getChange: (id: string, signal?: Signal) =>
      r<ChangeDetail>("GET", `/changes/${enc(id)}`, { signal }),
    reviewChange: (id: string) => r<unknown>("POST", `/changes/${enc(id)}/review`),
    unreviewChange: (id: string) => r<unknown>("DELETE", `/changes/${enc(id)}/review`),
  };
}

export type Endpoints = ReturnType<typeof createEndpoints>;
