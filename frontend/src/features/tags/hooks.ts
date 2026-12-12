import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useApi } from "../../api/context";
import { keys } from "../../api/keys";

export function useTags() {
  const api = useApi();
  return useQuery({
    queryKey: keys.tags(),
    queryFn: ({ signal }) => api.listTags(signal),
  });
}

export function useCreateTag() {
  const api = useApi();
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (body: { name: string; colour?: string }) => api.createTag(body),
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: keys.tags() });
    },
  });
}

export function useUpdateTag() {
  const api = useApi();
  const qc = useQueryClient();
  return useMutation({
    mutationFn: ({ id, name, colour }: { id: string; name?: string; colour?: string }) =>
      api.updateTag(id, { name, colour }),
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: keys.tags() });
      void qc.invalidateQueries({ queryKey: keys.watches() });
    },
  });
}

export function useDeleteTag() {
  const api = useApi();
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (id: string) => api.deleteTag(id),
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: keys.tags() });
      void qc.invalidateQueries({ queryKey: keys.watches() });
    },
  });
}
