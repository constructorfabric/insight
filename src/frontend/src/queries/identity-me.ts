import { useQuery, type UseQueryResult } from "@tanstack/react-query";

import {
  getMe,
  type MeResponse,
  type MeRole,
  type VisibilityPolicy,
} from "@/api/identity-client";
import { useAuth } from "@/auth/use-auth";
import { sessionAuthorizationScope } from "@/auth/session-scope";

export const ADMIN_ROLE_ID = "a4d11000-0000-4000-8000-000000000001";
export const OWNER_ROLE_ID = "a4d11000-0000-4000-8000-000000000003";

const ME_STALE_TIME = 60 * 1000;

const ME_ERROR_RETRY_MS = 30 * 1000;

export function useMe(): UseQueryResult<MeResponse> {
  const { session } = useAuth();
  const sessionScope = sessionAuthorizationScope(session);
  return useQuery({
    queryKey: ["identity", "me", sessionScope],
    queryFn: getMe,
    staleTime: ME_STALE_TIME,
    enabled: sessionScope != null,
    refetchOnWindowFocus: true,
    refetchOnReconnect: true,
    refetchInterval: (query) =>
      query.state.status === "error" ? ME_ERROR_RETRY_MS : false,
  });
}

type Access = "member" | "admin" | "owner";

function accessOf(roles: readonly MeRole[] = []): Access {
  const holds = (id: string) => roles.some((role) => role.role_id === id);
  if (!holds(ADMIN_ROLE_ID)) return "member";
  return holds(OWNER_ROLE_ID) ? "owner" : "admin";
}

export type AdminGate =
  | { isPending: true; isAdmin: false; isError: false; retry: () => void }
  | { isPending: false; isAdmin: boolean; isError: boolean; retry: () => void };

export function useIsAdmin(): AdminGate {
  const me = useMe();
  const retry = () => void me.refetch();
  if (me.isPending) {
    return { isPending: true, isAdmin: false, isError: false, retry };
  }

  return {
    isPending: false,
    isAdmin: accessOf(me.data?.roles) !== "member",
    isError: me.isError,
    retry,
  };
}

export function useIsOwner(): boolean {
  const me = useMe();
  return accessOf(me.data?.roles) === "owner";
}

export interface VisibilityPolicyState {
  policy: VisibilityPolicy;
  isFlat: boolean;
  isPending: boolean;
}

export function useVisibilityPolicy(): VisibilityPolicyState {
  const me = useMe();
  const policy: VisibilityPolicy = me.data?.visibility_policy ?? "org_chart";
  return { policy, isFlat: policy === "flat", isPending: me.isPending };
}
