import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useApi } from "../../api/context";
import { keys } from "../../api/keys";
import type { RetentionOverrides } from "../../api/types";

export function useAiStatus() {
  const api = useApi();
  return useQuery({
    queryKey: keys.aiStatus(),
    queryFn: ({ signal }) => api.getAiStatus(signal),
  });
}

export function useRetentionSettings() {
  const api = useApi();
  return useQuery({
    queryKey: keys.retentionSettings(),
    queryFn: ({ signal }) => api.getRetentionSettings(signal),
  });
}

export function useUpdateRetentionSettings() {
  const api = useApi();
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (body: RetentionOverrides) => api.updateRetentionSettings(body),
    onSuccess: (data) => {
      qc.setQueryData(keys.retentionSettings(), data);
      void qc.invalidateQueries({ queryKey: keys.watches() });
    },
  });
}

export function usePrune() {
  const api = useApi();
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (dryRun: boolean) => api.prune(dryRun),
    onSuccess: (report) => {
      if (!report.dry_run) {
        void qc.invalidateQueries({ queryKey: keys.retentionSettings() });
        void qc.invalidateQueries({ queryKey: keys.storage() });
      }
    },
  });
}

export function useStorageSummary() {
  const api = useApi();
  return useQuery({
    queryKey: keys.storage(),
    queryFn: ({ signal }) => api.getStorage(signal),
  });
}
