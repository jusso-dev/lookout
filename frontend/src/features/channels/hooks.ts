import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useApi } from "../../api/context";
import { keys } from "../../api/keys";
import type { ChannelCreateInput, ChannelUpdateInput } from "../../api/types";

/** The API caps pages at 200 by default; channel counts are small. */
export const CHANNEL_PAGE_SIZE = 200;

export function useChannels() {
  const api = useApi();
  return useQuery({
    queryKey: keys.channelList(),
    queryFn: ({ signal }) => api.listChannels({ limit: CHANNEL_PAGE_SIZE, offset: 0 }, signal),
  });
}

export function useSaveChannel(id: string | null) {
  const api = useApi();
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (input: ChannelCreateInput | ChannelUpdateInput) =>
      id ? api.updateChannel(id, input) : api.createChannel(input as ChannelCreateInput),
    onSettled: () => {
      void qc.invalidateQueries({ queryKey: keys.channels() });
    },
  });
}

export function useDeleteChannel() {
  const api = useApi();
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (id: string) => api.deleteChannel(id),
    onSettled: () => {
      void qc.invalidateQueries({ queryKey: keys.channels() });
    },
  });
}

export function useTestChannel() {
  const api = useApi();
  return useMutation({ mutationFn: (id: string) => api.testChannel(id) });
}

export function useWatchChannels(watchId: string) {
  const api = useApi();
  return useQuery({
    queryKey: keys.watchChannels(watchId),
    queryFn: ({ signal }) => api.getWatchChannels(watchId, signal),
    select: (d) => d.channel_ids,
  });
}

export function useSetWatchChannels(watchId: string) {
  const api = useApi();
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (ids: string[]) => api.setWatchChannels(watchId, ids),
    onSuccess: (d) => {
      qc.setQueryData(keys.watchChannels(watchId), d);
    },
  });
}
