import { useEffect, useMemo } from "react";

import type { ConnectorInstance } from "@/api/connector-instances-client";
import { joinConnectorRows } from "@/lib/portal/connector-rows";
import { useConnectorHealth } from "@/queries/connector-health";
import {
  useConnectorCatalog,
  useConnectorInstances,
} from "@/queries/connector-instances";

const NO_INSTANCES: ConnectorInstance[] = [];

export function useConnectorList() {
  const health = useConnectorHealth();
  const instances = useConnectorInstances();
  const { refetch: refetchInstances } = instances;
  useEffect(() => {
    if (health.dataUpdatedAt > 0)
      void refetchInstances({ cancelRefetch: false });
  }, [health.dataUpdatedAt, refetchInstances]);
  const catalog = useConnectorCatalog();
  const instancesUnread = instances.isFetched && instances.data === undefined;
  const rows = useMemo(() => {
    const known =
      instances.data ?? (instancesUnread ? NO_INSTANCES : undefined);
    if (!health.data || !known) return undefined;

    const joined = joinConnectorRows(
      known,
      health.data.connectors,
      catalog.data ?? []
    );
    return instancesUnread && joined.length === 0 ? undefined : joined;
  }, [health.data, instances.data, instancesUnread, catalog.data]);

  return {
    rows,
    summary: health.data,
    catalog,
    isPending: health.isPending || (instances.isPending && rows === undefined),
    isError: health.isError || instances.isError || instancesUnread,
    retry: () => {
      void health.refetch();
      void instances.refetch();
    },
  };
}
