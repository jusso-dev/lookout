import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useApi } from "../../api/context";
import { keys } from "../../api/keys";
import type { AuditQuery, Role, SessionState } from "../../api/types";

/** Who is signed in, the auth mode and the CSRF token. Public endpoint. */
export function useSession() {
  const api = useApi();
  return useQuery({
    queryKey: keys.session(),
    queryFn: ({ signal }) => api.getSession(signal),
    staleTime: 60_000,
  });
}

/** After sign-in, setup or a workspace switch: new identity, fresh caches. */
function useAdoptSession() {
  const qc = useQueryClient();
  return (session: SessionState) => {
    qc.removeQueries({ predicate: (q) => q.queryKey[0] !== "auth" });
    qc.removeQueries({ queryKey: ["auth", "audit"] });
    void qc.invalidateQueries({ queryKey: ["auth"] });
    qc.setQueryData(keys.session(), session);
  };
}

export function useLogin() {
  const api = useApi();
  const adopt = useAdoptSession();
  return useMutation({ mutationFn: api.login, onSuccess: adopt });
}

export function useSetup() {
  const api = useApi();
  const adopt = useAdoptSession();
  return useMutation({ mutationFn: api.setup, onSuccess: adopt });
}

export function useSwitchWorkspace() {
  const api = useApi();
  const adopt = useAdoptSession();
  return useMutation({ mutationFn: api.switchWorkspace, onSuccess: adopt });
}

export function useLogout() {
  const api = useApi();
  const qc = useQueryClient();
  return useMutation({
    mutationFn: api.logout,
    onSettled: () => {
      qc.clear();
    },
  });
}

export function useMe() {
  const api = useApi();
  return useQuery({ queryKey: keys.me(), queryFn: ({ signal }) => api.getMe(signal) });
}

export function useChangePassword() {
  const api = useApi();
  const qc = useQueryClient();
  return useMutation({
    mutationFn: api.changePassword,
    onSuccess: () => void qc.invalidateQueries({ queryKey: keys.sessions() }),
  });
}

export function useSessions() {
  const api = useApi();
  return useQuery({
    queryKey: keys.sessions(),
    queryFn: ({ signal }) => api.listSessions(signal),
  });
}

export function useEndSession() {
  const api = useApi();
  const qc = useQueryClient();
  return useMutation({
    mutationFn: api.endSession,
    onSuccess: () => void qc.invalidateQueries({ queryKey: keys.sessions() }),
  });
}

export function useCreateWorkspace() {
  const api = useApi();
  const qc = useQueryClient();
  return useMutation({
    mutationFn: api.createWorkspace,
    onSuccess: () => void qc.invalidateQueries({ queryKey: keys.me() }),
  });
}

export function useTokens() {
  const api = useApi();
  return useQuery({ queryKey: keys.tokens(), queryFn: ({ signal }) => api.listTokens(signal) });
}

export function useCreateToken() {
  const api = useApi();
  const qc = useQueryClient();
  return useMutation({
    mutationFn: api.createToken,
    onSuccess: () => void qc.invalidateQueries({ queryKey: keys.tokens() }),
  });
}

export function useRevokeToken() {
  const api = useApi();
  const qc = useQueryClient();
  return useMutation({
    mutationFn: api.revokeToken,
    onSuccess: () => void qc.invalidateQueries({ queryKey: keys.tokens() }),
  });
}

export function useMembers() {
  const api = useApi();
  return useQuery({ queryKey: keys.members(), queryFn: ({ signal }) => api.listMembers(signal) });
}

export function useAddMember() {
  const api = useApi();
  const qc = useQueryClient();
  return useMutation({
    mutationFn: api.addMember,
    onSuccess: () => void qc.invalidateQueries({ queryKey: keys.members() }),
  });
}

export function useUpdateMember() {
  const api = useApi();
  const qc = useQueryClient();
  return useMutation({
    mutationFn: ({ userId, role }: { userId: string; role: Role }) =>
      api.updateMember(userId, role),
    onSuccess: () => void qc.invalidateQueries({ queryKey: keys.members() }),
  });
}

export function useRemoveMember() {
  const api = useApi();
  const qc = useQueryClient();
  return useMutation({
    mutationFn: api.removeMember,
    onSuccess: () => void qc.invalidateQueries({ queryKey: keys.members() }),
  });
}

export function useRequestPasswordReset() {
  const api = useApi();
  return useMutation({ mutationFn: api.requestPasswordReset });
}

export function useConfirmPasswordReset() {
  const api = useApi();
  return useMutation({ mutationFn: api.confirmPasswordReset });
}

export function useAuditLog(query: AuditQuery, enabled = true) {
  const api = useApi();
  const session = useSession();
  const scope = {
    userId: session.data?.user?.id ?? null,
    workspaceId: session.data?.workspace?.id ?? null,
  };
  return useQuery({
    queryKey: keys.audit(scope, query),
    queryFn: ({ signal }) => api.listAudit(query, signal),
    enabled,
  });
}
