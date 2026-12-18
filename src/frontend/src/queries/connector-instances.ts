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
export const INSTANCES_KEY = ["connector-instances"] as const;
export const HEALTH_KEY = ["connector-health"] as const;

export type InstanceWrite =
  | { kind: "create"; body: CreateInstanceBody }
  | { kind: "change"; instance: InstanceRef; body: PatchInstanceBody };

function useScope() {
  const { session } = useAuth();
  return sessionAuthorizationScope(session);
}

const instancesKey = (scope: string | null) =>
  [...INSTANCES_KEY, scope] as const;

const sameInstance = (left: InstanceRef, right: InstanceRef) =>
  left.connector === right.connector && left.source_id === right.source_id;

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
      query.state.data?.some((instance) => instance.status.state === "checking")
        ? CHECKING_POLL_MS
        : false,
  });
}

export function useSaveConnectorInstance() {
  const client = useQueryClient();
  const key = instancesKey(useScope());
  return useMutation({
    mutationKey: SAVE_KEY,
    mutationFn: (write: InstanceWrite) =>
      write.kind === "create"
        ? createConnectorInstance(write.body)
        : patchConnectorInstance(write.instance, write.body),
    gcTime: 0,
    onSuccess: (saved) =>
      client.setQueryData<ConnectorInstance[]>(key, (list) =>
        list?.some((row) => sameInstance(row, saved))
          ? list.map((row) => (sameInstance(row, saved) ? saved : row))
          : [...(list ?? []), saved]
      ),
    onSettled: () =>
      void Promise.all([
        client.invalidateQueries({ queryKey: key }),
        client.invalidateQueries({ queryKey: HEALTH_KEY }),
      ]),
  });
}

export function useConnectorInstanceSaving(): boolean {
  return useIsMutating({ mutationKey: SAVE_KEY }) > 0;
}

export function useRemoveConnectorInstance() {
  const client = useQueryClient();
  const key = instancesKey(useScope());
  return useMutation({
    mutationFn: deleteConnectorInstance,
    onSuccess: async (_, removed) => {
      // INVARIANT: the health rows refresh first, so a removed connector never shows as a health-only row.
      await client.invalidateQueries({ queryKey: HEALTH_KEY });
      client.setQueryData<ConnectorInstance[]>(key, (list) =>
        list?.filter((row) => !sameInstance(row, removed))
      );
    },
    onSettled: () => void client.invalidateQueries({ queryKey: key }),
  });
}
