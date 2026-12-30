import type {
  ConnectorHealth,
  ConnectorInstanceRef,
} from "@/api/connector-health-client";
import { LOCALE } from "@/config/constants";

const TITLE_LIST = new Intl.ListFormat(LOCALE, { type: "conjunction" });

export const titleList = (titles: readonly string[]) => ({
  titles: TITLE_LIST.format(titles),
  count: titles.length,
});

export const rowName = ({
  display_name,
  source_id,
}: Pick<ConnectorHealth, "display_name" | "source_id">) =>
  display_name || source_id || "";

export function rowLabel(row: ConnectorHealth): string {
  const name = rowName(row);
  return name ? `${row.title} · ${name}` : row.title;
}

// INVARIANT: the tenant stays out. The answer to a save names no tenant, and it must find its row.
export const rowId = ({ connector, source_id }: ConnectorInstanceRef) =>
  `connector-row-${connector}/${source_id ?? ""}`;

export type EditableRow = ConnectorHealth & { source_id: string };

export const isEditable = (row: ConnectorHealth): row is EditableRow =>
  row.read_only === false && !row.included_with && row.source_id != null;

export const mainRow = (
  rows: readonly ConnectorHealth[],
  included: ConnectorHealth
) =>
  rows.find(
    (row) =>
      row.connector === included.included_with &&
      row.source_id === included.source_id
  );

export const includedRows = (
  rows: readonly ConnectorHealth[],
  main: ConnectorHealth
) =>
  rows.filter(
    (row) =>
      row.included_with === main.connector && row.source_id === main.source_id
  );

export function rowAfterRemoval(
  rows: readonly ConnectorHealth[],
  removed: ConnectorHealth
): ConnectorHealth | undefined {
  const index = rows.findIndex((row) => rowId(row) === rowId(removed));
  const next = rows.slice(index + 1).find((row) => !row.included_with);
  return next ?? rows[index - 1];
}
