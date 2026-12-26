export interface RowOrder {
  column: number;
  direction: "ascending" | "descending";
}

const SORT_KEY = /^[A-Za-z][A-Za-z0-9_.:-]{0,127}$/;

export function orderFromSort(
  raw: string | undefined,
  columns: readonly string[],
): RowOrder | undefined {
  if (!raw) return undefined;
  const descending = raw.startsWith("-");
  const key = descending ? raw.slice(1) : raw;
  const named = columns.indexOf(key);
  const indexed = /^c(\d+)$/.exec(key);
  const column = named >= 0 ? named : indexed ? Number(indexed[1]) : -1;
  if (column < 0 || column >= columns.length) return undefined;
  return { column, direction: descending ? "descending" : "ascending" };
}

export function sortFromOrder(
  order: RowOrder | undefined,
  columns: readonly string[],
): string | undefined {
  if (!order) return undefined;
  const name = columns[order.column];
  const key =
    name && SORT_KEY.test(name) && columns.indexOf(name) === order.column
      ? name
      : `c${order.column}`;
  return order.direction === "descending" ? `-${key}` : key;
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
