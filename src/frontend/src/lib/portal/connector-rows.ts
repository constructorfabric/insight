import type { ConnectorHealth } from "@/api/connector-health-client";
import type {
  CatalogEntry,
  ConnectorInstance,
} from "@/api/connector-instances-client";

export interface ConnectorRow extends ConnectorHealth {
  title: string;
  name: string;
  instance: ConnectorInstance | null;
  includedWith: string | null;
}

const keyOf = (connector: string, sourceId: string | null | undefined) =>
  `${connector}/${sourceId ?? ""}`;

function titles(catalog: readonly CatalogEntry[]): Map<string, string> {
  const named = new Map<string, string>();
  for (const entry of catalog) {
    named.set(entry.name, entry.title);
    for (const bundled of entry.bundled_connectors)
      named.set(bundled.name, bundled.title);
  }
  return named;
}

export function joinConnectorRows(
  instances: readonly ConnectorInstance[],
  health: readonly ConnectorHealth[],
  catalog: readonly CatalogEntry[]
): ConnectorRow[] {
  const named = titles(catalog);
  const titleOf = (connector: string) => named.get(connector) ?? connector;
  const healthOf = new Map(
    health.map((row) => [keyOf(row.connector, row.source_id), row])
  );
  const joined = new Set<string>();
  const rows: ConnectorRow[] = [];

  for (const instance of instances) {
    const key = keyOf(instance.connector, instance.source_id);
    joined.add(key);
    rows.push({
      configured: false,
      ...healthOf.get(key),
      connector: instance.connector,
      source_id: instance.source_id,
      status: instance.status,
      actions: instance.actions,
      title: titleOf(instance.connector),
      name: instance.display_name,
      instance,
      includedWith: null,
    });

    for (const bundled of instance.bundled) {
      const bundledKey = keyOf(bundled, instance.source_id);
      const row = healthOf.get(bundledKey);
      if (!row) continue;
      joined.add(bundledKey);
      rows.push({
        ...row,
        title: titleOf(bundled),
        name: instance.display_name,
        instance: null,
        includedWith: titleOf(instance.connector),
      });
    }
  }

  for (const row of health) {
    if (joined.has(keyOf(row.connector, row.source_id)) || !row.status)
      continue;
    rows.push({
      ...row,
      title: titleOf(row.connector),
      name: row.source_id ?? "",
      instance: null,
      includedWith: null,
    });
  }
  return rows;
}
