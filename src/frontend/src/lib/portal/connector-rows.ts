import type {
  ConnectorAction,
  ConnectorHealth,
  ConnectorInstanceRef,
} from "@/api/connector-health-client";
import type {
  CatalogEntry,
  ConnectorInstance,
} from "@/api/connector-instances-client";
import { LOCALE } from "@/config/constants";
import { pausedByOthers, settingsFailure } from "@/lib/portal/connector-health";
import {
  describeRun,
  projectRun,
  stageFailureReason,
  stepFailure,
} from "@/lib/portal/connector-runs";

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

// INVARIANT: the tenant stays out. A new connector has no tenant until the next status read, and its row must keep its identity.
export const rowKey = ({ connector, source_id }: ConnectorInstanceRef) =>
  keyOf(connector, source_id);

export const rowId = (ref: ConnectorInstanceRef) =>
  `connector-row-${rowKey(ref)}`;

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
        name: "",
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

const FAILED_SYNCS: ReadonlySet<string> = new Set(["failed", "incomplete"]);

export function failureReason({
  status,
  actions,
  latest_run,
  last_sync,
}: Pick<ConnectorHealth, "status" | "actions" | "latest_run" | "last_sync">):
  string | null {
  if (status?.state !== "failing") return null;
  // INVARIANT: the service names a bundled connector only when the last sync of the main one did not fail.
  const own = FAILED_SYNCS.has(last_sync?.status ?? "");
  if (settingsFailure({ status, actions }) || !own || !latest_run)
    return status.reason;

  const run = projectRun(latest_run);
  const failed =
    describeRun(run.status).kind === "failed" && stepFailure(run.stages);
  const step = failed ? stageFailureReason(failed) : null;
  return step ? `${status.reason} ${step}` : status.reason;
}

export function rowAfterRemoval(
  rows: readonly ConnectorRow[],
  removed: ConnectorInstance
): ConnectorRow | undefined {
  const index = rows.findIndex(
    (row) =>
      row.connector === removed.connector && row.source_id === removed.source_id
  );
  const next = rows.slice(index + 1).find((row) => row.includedWith === null);
  return next ?? rows[index - 1];
}

export interface OfferedActions {
  syncNow: boolean;
  suspension: "pause" | "resume" | null;
  edit: boolean;
  remove: boolean;
}

export function offeredActions(
  { status, actions, instance }: ConnectorRow,
  entry: CatalogEntry | undefined,
  isOwner: boolean
): OfferedActions {
  const accepts = (action: ConnectorAction) =>
    actions?.includes(action) === true;
  const editable = isOwner && instance !== null && !instance.read_only;

  return {
    syncNow: accepts("sync_now"),
    suspension: pausedByOthers(status)
      ? null
      : accepts("resume")
        ? "resume"
        : accepts("pause")
          ? "pause"
          : null,
    edit: editable && entry?.ui_supported === true,
    remove: editable,
  };
}
