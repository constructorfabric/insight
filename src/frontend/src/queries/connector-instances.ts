import {
  useIsMutating,
  useMutation,
  useQuery,
  useQueryClient,
  type UseQueryResult,
} from "@tanstack/react-query";

import {
  createConnectorInstance,
  deleteConnectorInstance,
  getConnectorCatalog,
  listConnectorInstances,
  patchConnectorInstance,
  type CatalogEntry,
  type ConnectorInstance,
  type CreateInstanceBody,
  type InstanceRef,
  type PatchInstanceBody,
} from "@/api/connector-instances-client";
import { sessionAuthorizationScope } from "@/auth/session-scope";
import { useAuth } from "@/auth/use-auth";

const CHECKING_POLL_MS = 5_000;
const SAVE_KEY = ["connector-instance-save"] as const;

export type InstanceWrite =
  | { kind: "create"; body: CreateInstanceBody }
  | { kind: "change"; instance: InstanceRef; body: PatchInstanceBody };

function useScope() {
  const { session } = useAuth();
  return sessionAuthorizationScope(session);
}

const instancesKey = (scope: string | null) =>
  ["connector-instances", scope] as const;

export function useConnectorCatalog(): UseQueryResult<CatalogEntry[]> {
  const scope = useScope();
  return useQuery({
    queryKey: ["connector-catalog", scope],
    queryFn: getConnectorCatalog,
    staleTime: Number.POSITIVE_INFINITY,
  });
}

export function useConnectorInstances(): UseQueryResult<ConnectorInstance[]> {
  const scope = useScope();
  return useQuery({
    queryKey: instancesKey(scope),
    queryFn: listConnectorInstances,
    refetchInterval: (query) =>
      query.state.data?.some((instance) => instance.state === "pending")
        ? CHECKING_POLL_MS
        : false,
  });
}

function useInvalidateInstances() {
  const client = useQueryClient();
  const scope = useScope();
  return () => client.invalidateQueries({ queryKey: instancesKey(scope) });
}

export function useSaveConnectorInstance() {
  const invalidate = useInvalidateInstances();
  return useMutation({
    mutationKey: SAVE_KEY,
    mutationFn: (write: InstanceWrite) =>
      write.kind === "create"
        ? createConnectorInstance(write.body)
        : patchConnectorInstance(write.instance, write.body),
    gcTime: 0,
    onSettled: invalidate,
  });
}

export function useConnectorInstanceSaving(): boolean {
  return useIsMutating({ mutationKey: SAVE_KEY }) > 0;
}

export function useRemoveConnectorInstance() {
  const invalidate = useInvalidateInstances();
  return useMutation({
    mutationFn: deleteConnectorInstance,
    onSettled: invalidate,
  });
}
