import { sortParam } from "@/lib/portal/portal-search";

export interface RowOrder {
  column: number;
  direction: "ascending" | "descending";
}

const COLUMN_POSITION = /^c(\d+)$/;

export function orderFromSort(
  sort: string | undefined,
  columns: readonly string[]
): RowOrder | undefined {
  if (!sort) return undefined;

  const descending = sort.startsWith("-");
  const key = descending ? sort.slice(1) : sort;
  const position = COLUMN_POSITION.exec(key);
  const column = position ? Number(position[1]) : columns.indexOf(key);
  if (columns[column] === undefined) return undefined;

  return { column, direction: descending ? "descending" : "ascending" };
}

export function sortFromOrder(
  order: RowOrder | undefined,
  columns: readonly string[]
): string | undefined {
  if (!order) return undefined;

  const key = columnKey(order.column, columns);
  return order.direction === "descending" ? `-${key}` : key;
}

function columnKey(column: number, columns: readonly string[]): string {
  const name = columns[column] ?? "";
  const readable =
    sortParam(name) === name && !name.startsWith("-") && !COLUMN_POSITION.test(name);

  return readable && columns.indexOf(name) === column ? name : `c${column}`;
}

export function nextOrder(
  held: RowOrder | undefined,
  column: number
): RowOrder | undefined {
  if (held?.column !== column) return { column, direction: "ascending" };
  if (held.direction === "ascending") return { column, direction: "descending" };

  return undefined;
}

export function orderedThenCapped(
  rows: readonly unknown[][],
  order: RowOrder | undefined,
  cap: number
): readonly unknown[][] {
  if (order === undefined) return rows.slice(0, cap);

  const sign = order.direction === "ascending" ? 1 : -1;
  const sorted = [...rows].sort((left, right) =>
    compare(left[order.column], right[order.column], sign)
  );

  return sorted.slice(0, cap);
}

function absent(value: unknown): boolean {
  return value === undefined || value === null || value === "";
}

function compare(left: unknown, right: unknown, sign: number): number {
  if (absent(left) || absent(right)) {
    if (absent(left) && absent(right)) return 0;
    return absent(left) ? 1 : -1;
  }
  if (typeof left === "number" && typeof right === "number") {
    return sign * (left - right);
  }

  return (
    sign *
    String(left).localeCompare(String(right), undefined, { numeric: true })
  );
}
