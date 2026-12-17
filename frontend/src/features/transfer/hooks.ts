import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useApi } from "../../api/context";
import { keys } from "../../api/keys";
import {
  downloadImportReport,
  exportChangeHistory,
  exportWorkspace,
  triggerBrowserDownload,
  uploadImportFile,
} from "../../api/transfer";
import type {
  BulkImportInput,
  ChangeHistoryExportOptions,
  ConflictPolicy,
  ExportSection,
} from "../../api/types";

export function useImportJobs() {
  const api = useApi();
  return useQuery({
    queryKey: keys.importJobs(),
    queryFn: ({ signal }) => api.listImportJobs(signal),
    select: (d) => d.items,
  });
}

export function useImportJob(id: string | null) {
  const api = useApi();
  return useQuery({
    queryKey: keys.importJob(id ?? "none"),
    queryFn: ({ signal }) => api.getImportJob(id ?? "", signal),
    enabled: Boolean(id),
  });
}

export function useExportWorkspace() {
  const api = useApi();
  return useMutation({
    mutationFn: async (include: readonly ExportSection[]) => {
      const { blob, filename } = await exportWorkspace(api.baseUrl, include);
      triggerBrowserDownload(blob, filename);
      return filename;
    },
  });
}

export function useExportChangeHistory() {
  const api = useApi();
  return useMutation({
    mutationFn: async (options: ChangeHistoryExportOptions) => {
      const { blob, filename } = await exportChangeHistory(api.baseUrl, options);
      triggerBrowserDownload(blob, filename);
      return filename;
    },
  });
}

export function useRunImport() {
  const api = useApi();
  const qc = useQueryClient();
  return useMutation({
    mutationFn: async (
      params:
        | {
            source: "lookout" | "changedetection";
            payload: Blob | string;
            dryRun: boolean;
            conflictPolicy: ConflictPolicy;
          }
        | {
            source: "bulk";
            input: BulkImportInput;
            dryRun: boolean;
          },
    ) => {
      if (params.source === "bulk") {
        return api.bulkImportWatches(params.input, params.dryRun);
      }
      return uploadImportFile(api.baseUrl, params.source, params.payload, {
        dryRun: params.dryRun,
        conflictPolicy: params.conflictPolicy,
      });
    },
    onSuccess: (_report, vars) => {
      void qc.invalidateQueries({ queryKey: keys.importJobs() });
      if (!vars.dryRun) {
        void qc.invalidateQueries({ queryKey: keys.watches() });
        void qc.invalidateQueries({ queryKey: keys.channels() });
        void qc.invalidateQueries({ queryKey: keys.tags() });
        void qc.invalidateQueries({ queryKey: keys.retentionSettings() });
      }
    },
  });
}

export function useDownloadImportReport() {
  const api = useApi();
  return useMutation({
    mutationFn: async (jobId: string) => {
      const { blob, filename } = await downloadImportReport(api.baseUrl, jobId);
      triggerBrowserDownload(blob, filename);
      return filename;
    },
  });
}
