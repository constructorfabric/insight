import {
  useIsMutating,
  useMutation,
  useQuery,
  useQueryClient,
  type UseQueryResult,
} from "@tanstack/react-query";
import { useEffect } from "react";

import {
  createConnectorInstance,
  deleteConnectorInstance,
  getConnectorCatalog,
  getConnectorInstance,
  patchConnectorInstance,
  type CatalogEntry,
  type ConnectorInstance,
  type CreateInstanceBody,
  type InstanceKey,
  type InstanceRef,
  type PatchInstanceBody,
} from "@/api/connector-instances-client";
import { isNotFound } from "@/api/connectors-client";
import { sessionAuthorizationScope } from "@/auth/session-scope";
import { useAuth } from "@/auth/use-auth";

export const HEALTH_KEY = ["connector-health"] as const;
const SAVE_KEY = ["connector-instance-save"] as const;
const SUMMARY_KEY = [...HEALTH_KEY, "summary"] as const;

export type InstanceWrite =
  | { kind: "create"; body: CreateInstanceBody }
  | { kind: "change"; instance: InstanceRef; body: PatchInstanceBody };

function useScope() {
  const { session } = useAuth();
  return sessionAuthorizationScope(session);
}

export function useConnectorCatalog(): UseQueryResult<CatalogEntry[]> {
  const scope = useScope();
  return useQuery({
    queryKey: ["connector-catalog", scope],
    queryFn: getConnectorCatalog,
    staleTime: Number.POSITIVE_INFINITY,
  });
}

export function useConnectorInstance(
  { connector, source_id }: InstanceKey,
  onGone: () => void
): UseQueryResult<ConnectorInstance> {
  const scope = useScope();
  const query = useQuery({
    queryKey: ["connector-instance", scope, connector, source_id],
    queryFn: () => getConnectorInstance({ connector, source_id }),
    gcTime: 0,
  });
  const gone = isNotFound(query.error);

  useEffect(() => {
    if (gone) onGone();
  }, [gone, onGone]);

  return query;
}

export function useSaveConnectorInstance() {
  const client = useQueryClient();
  const readList = () => client.invalidateQueries({ queryKey: SUMMARY_KEY });
  return useMutation({
    mutationKey: SAVE_KEY,
    mutationFn: (write: InstanceWrite) =>
      write.kind === "create"
        ? createConnectorInstance(write.body)
        : patchConnectorInstance(write.instance, write.body),
    gcTime: 0,
    onSuccess: readList,
    onError: () => void readList(),
  });
}

export function useConnectorInstanceSaving(): boolean {
  return useIsMutating({ mutationKey: SAVE_KEY }) > 0;
}

export function useRemoveConnectorInstance() {
  const client = useQueryClient();
  const readList = () => client.invalidateQueries({ queryKey: HEALTH_KEY });
  return useMutation({
    mutationFn: deleteConnectorInstance,
    onSuccess: readList,
    onError: () => void readList(),
  });
}
