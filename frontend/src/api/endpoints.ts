import type { ApiClient, Query } from "./client";
import type { paths } from "./generated";
import type {
  AddMemberInput,
  AuditQuery,
  BulkImportInput,
  ChannelCreateInput,
  ChannelUpdateInput,
  CreateTokenInput,
  FilterPreviewInput,
  LoginInput,
  PasswordInput,
  PasswordResetConfirmInput,
  PasswordResetRequestInput,
  RetentionOverrides,
  Role,
  SchedulePreviewInput,
  SelectorSuggestionsInput,
  SetupInput,
  WatchInput,
  WatchPatch,
} from "./types";

type Signal = AbortSignal | undefined;

type StripV1<P extends string> = P extends `/api/v1${infer Rest}` ? Rest : never;
/** Relative API paths derived from the generated OpenAPI specification. */
export type ApiPath = StripV1<keyof paths>;
type FullPath<P extends ApiPath> = `/api/v1${P}`;

type HttpMethod = "get" | "post" | "put" | "patch" | "delete";

/** HTTP methods documented in the OpenAPI spec for a given path. */
export type MethodsFor<P extends ApiPath> = {
  [M in HttpMethod]: paths[FullPath<P>][M] extends Record<string, unknown> ? M : never;
}[HttpMethod];

type Operation<P extends ApiPath, M extends MethodsFor<P>> = NonNullable<paths[FullPath<P>][M]>;

type PathParams<Op> = Op extends { parameters: { path: infer PP } }
  ? PP extends Record<string, string>
    ? PP
    : never
  : never;

type QueryParams<Op> = Op extends { parameters: { query?: infer QP } }
  ? QP extends Record<string, unknown>
    ? { [K in keyof QP]?: QP[K] | null }
    : never
  : never;

type JsonRequestBody<Op> = Op extends { requestBody?: infer RB }
  ? [NonNullable<RB>] extends [never]
    ? never
    : NonNullable<RB> extends { content: { "application/json": infer B } }
      ? B
      : never
  : never;

type SuccessCode = 200 | 201 | 202 | 204;

type SuccessResponse<Op> = Op extends { responses: infer R }
  ? {
      [S in SuccessCode & keyof R]: R[S] extends { content: { "application/json": infer J } }
        ? J
        : R[S] extends { content: { "text/plain": infer T } }
          ? T
          : undefined;
    }[SuccessCode & keyof R]
  : never;

type CallOptions<Op> = ([PathParams<Op>] extends [never]
  ? { params?: undefined }
  : { params: PathParams<Op> }) &
  ([QueryParams<Op>] extends [never] ? { query?: undefined } : { query?: QueryParams<Op> }) &
  ([JsonRequestBody<Op>] extends [never] ? { body?: undefined } : { body: JsonRequestBody<Op> }) & {
    signal?: Signal;
    responseType?: "json" | "text";
  };

function interpolatePath(template: string, params?: Record<string, string>): string {
  if (!params) return template;
  return template.replace(/\{([^}]+)\}/g, (_, key: string) =>
    encodeURIComponent(params[key] ?? ""),
  );
}

/**
 * Typed OpenAPI wrapper over `ApiClient`. Path, HTTP method, path parameters,
 * query parameters, request body and response type are all checked against the
 * generated `paths` definition from `docs/openapi.json`.
 */
export function createOpenApiCaller(client: ApiClient) {
  return function call<P extends ApiPath, M extends MethodsFor<P>>(
    method: M,
    path: P,
    ...rest: [PathParams<Operation<P, M>>] extends [never]
      ? [JsonRequestBody<Operation<P, M>>] extends [never]
        ? [opts?: CallOptions<Operation<P, M>>]
        : [opts: CallOptions<Operation<P, M>>]
      : [opts: CallOptions<Operation<P, M>>]
  ): Promise<SuccessResponse<Operation<P, M>>> {
    const opts = (rest[0] ?? {}) as {
      params?: Record<string, string>;
      query?: Query;
      body?: unknown;
      signal?: Signal;
      responseType?: "json" | "text";
    };
    return client.request<SuccessResponse<Operation<P, M>>>(
      method.toUpperCase(),
      interpolatePath(path, opts.params),
      {
        query: opts.query,
        body: opts.body,
        signal: opts.signal,
        responseType: opts.responseType,
      },
    );
  };
}

/** Typed endpoint functions. One per route in the OpenAPI contract. */
export function createEndpoints(client: ApiClient) {
  const call = createOpenApiCaller(client);
  return {
    baseUrl: client.baseUrl,
    listWatches: (p: { limit: number; offset: number; tag?: string | null }, signal?: Signal) =>
      call("get", "/watches", { query: p, signal }),
    getWatch: (id: string, signal?: Signal) =>
      call("get", "/watches/{id}", { params: { id }, signal }),
    createWatch: (body: WatchInput) => call("post", "/watches", { body }),
    updateWatch: (id: string, body: WatchPatch) =>
      call("patch", "/watches/{id}", { params: { id }, body }),
    deleteWatch: (id: string) => call("delete", "/watches/{id}", { params: { id } }),
    /** Queue a check now. */
    checkWatch: (id: string) => call("post", "/watches/{id}/check", { params: { id } }),
    setWatchBaseline: (id: string, snapshotId: string) =>
      call("put", "/watches/{id}/baseline", {
        params: { id },
        body: { snapshot_id: snapshotId },
      }),
    clearWatchBaseline: (id: string) =>
      call("delete", "/watches/{id}/baseline", { params: { id } }),
    setWatchTags: (id: string, tagIds: string[]) =>
      call("put", "/watches/{id}/tags", { params: { id }, body: { tag_ids: tagIds } }),
    getWatchRetention: (id: string, signal?: Signal) =>
      call("get", "/watches/{id}/retention", { params: { id }, signal }),
    getWatchStorage: (id: string, signal?: Signal) =>
      call("get", "/watches/{id}/storage", { params: { id }, signal }),

    listWatchChanges: (id: string, p: { cursor?: string | null; limit: number }, signal?: Signal) =>
      call("get", "/watches/{id}/changes", { params: { id }, query: p, signal }),
    listWatchSnapshots: (
      id: string,
      p: { cursor?: string | null; limit: number; errors?: boolean },
      signal?: Signal,
    ) => call("get", "/watches/{id}/snapshots", { params: { id }, query: p, signal }),

    listChanges: (
      p: { cursor?: string | null; limit: number; reviewed?: boolean },
      signal?: Signal,
    ) => call("get", "/changes", { query: p, signal }),
    getChange: (id: string, signal?: Signal) =>
      call("get", "/changes/{id}", { params: { id }, signal }),
    reviewChange: (id: string) => call("post", "/changes/{id}/review", { params: { id } }),
    unreviewChange: (id: string) => call("delete", "/changes/{id}/review", { params: { id } }),
    /** Epic 5: re-run AI analysis. */
    analyseChange: (id: string) => call("post", "/changes/{id}/analyse", { params: { id } }),
    /** Epic 5: request validated AI ignore-selector suggestions for a watch. */
    suggestIgnoreSelectors: (id: string, body: SelectorSuggestionsInput = {}) =>
      call("post", "/watches/{id}/selector-suggestions", { params: { id }, body }),
    getAiStatus: (signal?: Signal) => call("get", "/ai/status", { signal }),
    listChangeDeliveries: (id: string, signal?: Signal) =>
      call("get", "/changes/{id}/deliveries", { params: { id }, signal }),

    /** Snapshot text, served as text/plain. Never parsed or rendered as HTML. */
    getSnapshotBody: (id: string, signal?: Signal) =>
      call("get", "/snapshots/{id}/body", {
        params: { id },
        signal,
        responseType: "text",
      }),
    /** Same-origin URL for a snapshot's PNG screenshot (#98, #103). */
    snapshotScreenshotUrl: (id: string) =>
      `${client.baseUrl.replace(/\/+$/, "")}/snapshots/${encodeURIComponent(id)}/screenshot`,
    /** Same-origin URL for a change's highlighted visual diff PNG (#99, #103). */
    changeVisualDiffUrl: (id: string) =>
      `${client.baseUrl.replace(/\/+$/, "")}/changes/${encodeURIComponent(id)}/visual-diff`,

    listChannels: (p: { limit: number; offset: number }, signal?: Signal) =>
      call("get", "/channels", { query: p, signal }),
    getChannel: (id: string, signal?: Signal) =>
      call("get", "/channels/{id}", { params: { id }, signal }),
    createChannel: (body: ChannelCreateInput) => call("post", "/channels", { body }),
    updateChannel: (id: string, body: ChannelUpdateInput) =>
      call("patch", "/channels/{id}", { params: { id }, body }),
    deleteChannel: (id: string) => call("delete", "/channels/{id}", { params: { id } }),
    testChannel: (id: string) => call("post", "/channels/{id}/test", { params: { id } }),
    getWatchChannels: (id: string, signal?: Signal) =>
      call("get", "/watches/{id}/channels", { params: { id }, signal }),
    setWatchChannels: (id: string, channelIds: string[]) =>
      call("put", "/watches/{id}/channels", {
        params: { id },
        body: { channel_ids: channelIds },
      }),

    listRules: (signal?: Signal) => call("get", "/rules", { signal }),
    previewFilters: (body: FilterPreviewInput, signal?: Signal) =>
      call("post", "/filters/preview", { body, signal }),
    previewSchedule: (body: SchedulePreviewInput, signal?: Signal) =>
      call("post", "/schedules/preview", { body, signal }),

    listTags: (signal?: Signal) => call("get", "/tags", { signal }),
    createTag: (body: { name: string; colour?: string }) => call("post", "/tags", { body }),
    updateTag: (id: string, body: { name?: string; colour?: string }) =>
      call("patch", "/tags/{id}", { params: { id }, body }),
    deleteTag: (id: string) => call("delete", "/tags/{id}", { params: { id } }),

    getRetentionSettings: (signal?: Signal) => call("get", "/settings/retention", { signal }),
    updateRetentionSettings: (body: RetentionOverrides) =>
      call("put", "/settings/retention", { body }),
    prune: (dryRun: boolean) =>
      call("post", "/admin/prune", { query: dryRun ? { dry_run: true } : undefined }),
    getStorage: (signal?: Signal) => call("get", "/storage", { signal }),

    bulkImportWatches: (body: BulkImportInput, dryRun: boolean) =>
      call("post", "/watches/bulk", {
        query: dryRun ? { dry_run: true } : undefined,
        body,
      }),
    listImportJobs: (signal?: Signal) => call("get", "/import/jobs", { signal }),
    getImportJob: (id: string, signal?: Signal) =>
      call("get", "/import/jobs/{id}", { params: { id }, signal }),

    getSession: (signal?: Signal) => call("get", "/auth/session", { signal }),
    setup: (body: SetupInput) => call("post", "/auth/setup", { body }),
    login: (body: LoginInput) => call("post", "/auth/login", { body }),
    logout: () => call("post", "/auth/logout"),
    requestPasswordReset: (body: PasswordResetRequestInput) =>
      call("post", "/auth/password-reset/request", { body }),
    confirmPasswordReset: (body: PasswordResetConfirmInput) =>
      call("post", "/auth/password-reset/confirm", { body }),
    getMe: (signal?: Signal) => call("get", "/me", { signal }),
    changePassword: (body: PasswordInput) => call("post", "/me/password", { body }),
    listSessions: (signal?: Signal) => call("get", "/me/sessions", { signal }),
    endSession: (id: string) => call("delete", "/me/sessions/{id}", { params: { id } }),
    switchWorkspace: (workspace_id: string) =>
      call("post", "/me/workspace", { body: { workspace_id } }),
    createWorkspace: (name: string) => call("post", "/workspaces", { body: { name } }),
    listTokens: (signal?: Signal) => call("get", "/tokens", { signal }),
    createToken: (body: CreateTokenInput) => call("post", "/tokens", { body }),
    revokeToken: (id: string) => call("delete", "/tokens/{id}", { params: { id } }),
    listMembers: (signal?: Signal) => call("get", "/members", { signal }),
    addMember: (body: AddMemberInput) => call("post", "/members", { body }),
    updateMember: (userId: string, role: Role) =>
      call("patch", "/members/{id}", { params: { id: userId }, body: { role } }),
    removeMember: (userId: string) => call("delete", "/members/{id}", { params: { id: userId } }),
    listAudit: (q: AuditQuery, signal?: Signal) => call("get", "/audit", { query: q, signal }),
  };
}

export type Endpoints = ReturnType<typeof createEndpoints>;
