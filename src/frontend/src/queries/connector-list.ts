import { useMemo } from "react";

import { joinConnectorRows } from "@/lib/portal/connector-rows";
import {
  healthPollInterval,
  useConnectorHealth,
} from "@/queries/connector-health";
import {
  useConnectorCatalog,
  useConnectorInstances,
} from "@/queries/connector-instances";

export function useConnectorList() {
  const health = useConnectorHealth();
  const instances = useConnectorInstances(healthPollInterval(health.data));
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
