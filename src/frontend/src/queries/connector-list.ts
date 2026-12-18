import { useEffect, useMemo } from "react";

import { joinConnectorRows } from "@/lib/portal/connector-rows";
import { useConnectorHealth } from "@/queries/connector-health";
import {
  useConnectorCatalog,
  useConnectorInstances,
} from "@/queries/connector-instances";

export function useConnectorList() {
  const health = useConnectorHealth();
  const instances = useConnectorInstances();
  const { refetch: refetchInstances } = instances;
  // INVARIANT: a row's status comes from this list and its syncs from the summary, so the two are read together.
  useEffect(() => {
    if (health.dataUpdatedAt > 0) void refetchInstances({ cancelRefetch: false });
  }, [health.dataUpdatedAt, refetchInstances]);
  const catalog = useConnectorCatalog();
  const rows = useMemo(
    () =>
      health.data &&
      instances.data &&
      joinConnectorRows(
        instances.data,
        health.data.connectors,
        catalog.data ?? []
      ),
    [health.data, instances.data, catalog.data]
  );

  return {
    rows,
    summary: health.data,
    catalog,
    isPending: health.isPending || instances.isPending,
    isError: health.isError || instances.isError,
    retry: () => {
      void health.refetch();
      void instances.refetch();
    },
  };
}
