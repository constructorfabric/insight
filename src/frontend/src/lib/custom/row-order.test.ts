import { describe, expect, it } from "vitest";

import {
  nextOrder,
  orderFromSort,
  orderedThenCapped,
  sortFromOrder,
  type RowOrder,
} from "./row-order";

describe("nextOrder", () => {
  it("cycles one column through up, down and back as it came", () => {
    const first = nextOrder(undefined, 1);
    expect(first).toEqual({ column: 1, direction: "ascending" });

    const second = nextOrder(first, 1);
    expect(second).toEqual({ column: 1, direction: "descending" });

    expect(nextOrder(second, 1)).toBeUndefined();
  });

  it("starts the cycle over when another column is clicked", () => {
    const held: RowOrder = { column: 0, direction: "descending" };

    expect(nextOrder(held, 2)).toEqual({ column: 2, direction: "ascending" });
  });
});

describe("orderedThenCapped", () => {
  const rows = [["b", 2], ["a", 10], ["c", 9]];
  const ordered = (given: unknown[][], order: RowOrder | undefined) =>
    orderedThenCapped(given, order, Infinity);

  it("returns the rows as they came when nothing is ordered by", () => {
    expect(ordered(rows, undefined)).toEqual(rows);
  });

  it("compares numbers as numbers, not as text", () => {
    const up = ordered(rows, { column: 1, direction: "ascending" });

    expect(up.map((row) => row[1])).toEqual([2, 9, 10]);
  });

  it("orders text both ways without disturbing the given rows", () => {
    expect(
      ordered(rows, { column: 0, direction: "ascending" }).map((row) => row[0])
    ).toEqual(["a", "b", "c"]);
    expect(
      ordered(rows, { column: 0, direction: "descending" }).map((row) => row[0])
    ).toEqual(["c", "b", "a"]);
    expect(rows.map((row) => row[0])).toEqual(["b", "a", "c"]);
  });

  it("keeps rows with no value in that column last, whichever way it points", () => {
    const sparse = [[1], [null], [3]];

    expect(
      ordered(sparse, { column: 0, direction: "ascending" }).map((row) => row[0])
    ).toEqual([1, 3, null]);
    expect(
      ordered(sparse, { column: 0, direction: "descending" }).map(
        (row) => row[0]
      )
    ).toEqual([3, 1, null]);
  });

  it("orders every row before it keeps the first ones", () => {
    const down: RowOrder = { column: 1, direction: "descending" };
    const kept = orderedThenCapped(rows, down, 2);

    expect(kept.map((row) => row[1])).toEqual([10, 9]);
  });

  it("keeps the first rows as they came when nothing is ordered by", () => {
    const kept = orderedThenCapped(rows, undefined, 2);

    expect(kept.map((row) => row[1])).toEqual([2, 10]);
  });
});

describe("a table sort in the URL", () => {
  const columns = ["author", "lines", "odd name"];

  it("uses the default order when the link has no sort", () => {
    expect(orderFromSort(undefined, columns)).toBeUndefined();
    expect(sortFromOrder(undefined, columns)).toBeUndefined();
  });

  it("reads a column name and a leading minus as the direction", () => {
    expect(orderFromSort("author", columns)).toEqual({
      column: 0,
      direction: "ascending",
    });
    expect(orderFromSort("-lines", columns)).toEqual({
      column: 1,
      direction: "descending",
    });
  });

  it("falls back to a column index when the name cannot sit in the query", () => {
    expect(sortFromOrder({ column: 2, direction: "ascending" }, columns)).toBe("c2");
    expect(orderFromSort("-c2", columns)).toEqual({
      column: 2,
      direction: "descending",
    });
  });
});
