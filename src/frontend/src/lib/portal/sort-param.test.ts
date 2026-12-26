import { describe, expect, it } from "vitest";

import { formatSortParam, parseSortParam } from "./sort-param";

describe("the sort in the URL", () => {
  it.each([
    { raw: "name", sort: { key: "name", descending: false } },
    { raw: "-last_seen", sort: { key: "last_seen", descending: true } },
    { raw: "pillar:delivery", sort: { key: "pillar:delivery", descending: false } },
  ])("reads $raw and writes the same text", ({ raw, sort }) => {
    expect(parseSortParam(raw)).toEqual(sort);
    expect(formatSortParam(sort)).toBe(raw);
  });

  it.each([undefined, "", "-"])("reads no sort from %s", (raw) => {
    expect(parseSortParam(raw)).toBeNull();
  });
});
