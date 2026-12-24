import type { ConnectorRow } from "@/lib/portal/connector-rows";
import { useConnectorHealth } from "@/queries/connector-health";

export function useConnectorList() {
  const health = useConnectorHealth();
  const rows = health.data?.connectors.map((row): ConnectorRow => ({
    title: row.connector,
    name: row.source_id ?? "",
    instance: null,
    includedWith: null,
    ...row,
  }));
  return {
    rows,
    summary: health.data,
    catalog: { data: [], isSuccess: true, isError: false },
    isPending: health.isPending,
    isError: health.isError,
    retry: () => void health.refetch(),
  };
}
