import { QueryClient } from "@tanstack/react-query";
import { isApiError } from "./client";

/** Retry only failures that might succeed next time: network errors, 408, 429 and 5xx. */
export function shouldRetry(failureCount: number, error: unknown): boolean {
  if (failureCount >= 2) return false;
  if (!isApiError(error)) return false;
  return (
    error.isNetworkError || error.status === 408 || error.status === 429 || error.status >= 500
  );
}

/**
 * Query defaults (documented in docs/frontend.md):
 * - staleTime 15s: lists feel live without refetching on every focus change.
 * - gcTime 5 min.
 * - retry: up to 2 retries for transient failures only (see shouldRetry), never for 4xx.
 * - refetchOnWindowFocus on: an operator coming back to the tab sees fresh state.
 * - mutations never retry automatically; a repeated POST could double-apply.
 */
export function createQueryClient(): QueryClient {
  return new QueryClient({
    defaultOptions: {
      queries: {
        staleTime: 15_000,
        gcTime: 5 * 60_000,
        retry: shouldRetry,
        refetchOnWindowFocus: true,
      },
      mutations: {
        retry: false,
      },
    },
  });
}
