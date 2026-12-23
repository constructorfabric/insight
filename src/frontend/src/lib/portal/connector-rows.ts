import type {
  ConnectorAction,
  ConnectorHealth,
} from "@/api/connector-health-client";
import type {
  CatalogEntry,
  ConnectorInstance,
} from "@/api/connector-instances-client";
import { LOCALE } from "@/config/constants";
import { settingsFailure } from "@/lib/portal/connector-health";

export interface ConnectorRow extends ConnectorHealth {
  title: string;
  name: string;
  instance: ConnectorInstance | null;
  includedWith: string | null;
}

const TITLE_LIST = new Intl.ListFormat(LOCALE, { type: "conjunction" });

export function bundledTitles(entry: CatalogEntry | undefined) {
  const titles = entry?.bundled_connectors.map(({ title }) => title) ?? [];
  return { titles: TITLE_LIST.format(titles), count: titles.length };
}

const UNNAMED_SOURCE = "main";

const nameOf = ({ managed_by, display_name }: ConnectorInstance) =>
  managed_by === "operator" && display_name === UNNAMED_SOURCE
    ? ""
    : display_name;

export const rowLabel = ({ title, name }: ConnectorRow) =>
  name ? `${title} · ${name}` : title;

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
  const groups: ConnectorRow[][] = [];

  for (const instance of instances) {
    const key = keyOf(instance.connector, instance.source_id);
    joined.add(key);
    const rows: ConnectorRow[] = [];
    groups.push(rows);
    rows.push({
      configured: false,
      ...healthOf.get(key),
      connector: instance.connector,
      source_id: instance.source_id,
      status: instance.status,
      actions: instance.actions,
      title: titleOf(instance.connector),
      name: nameOf(instance),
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
        name: nameOf(instance),
        instance: null,
        includedWith: titleOf(instance.connector),
      });
    }
  }

  for (const row of health) {
    if (joined.has(keyOf(row.connector, row.source_id)) || !row.status)
      continue;
    groups.push([
      {
        ...row,
        title: titleOf(row.connector),
        name: row.source_id ?? "",
        instance: null,
        includedWith: null,
      },
    ]);
  }
  return groups.sort(([left], [right]) => byTitleThenName(left, right)).flat();
}

const collator = new Intl.Collator(undefined, {
  numeric: true,
  sensitivity: "base",
});

function byTitleThenName(left: ConnectorRow, right: ConnectorRow): number {
  return (
    collator.compare(left.title, right.title) ||
    collator.compare(left.name, right.name)
  );
}

export interface OfferedActions {
  syncNow: boolean;
  suspension: "pause" | "resume" | null;
  edit: boolean;
  remove: boolean;
  editAfterFailure: boolean;
}

export function offeredActions(
  { status, actions, instance }: ConnectorRow,
  entry: CatalogEntry | undefined
): OfferedActions {
  const accepts = (action: ConnectorAction) =>
    actions?.includes(action) === true;
  const pausedByOthers = status?.state === "paused" && status.cause !== "admin";
  const editable = instance !== null && !instance.read_only;
  const edit = editable && entry?.ui_supported === true;

  return {
    syncNow: accepts("sync_now"),
    suspension: pausedByOthers
      ? null
      : accepts("resume")
        ? "resume"
        : accepts("pause")
          ? "pause"
          : null,
    edit,
    remove: editable,
    editAfterFailure: edit && settingsFailure({ status, actions }) !== null,
  };
}
