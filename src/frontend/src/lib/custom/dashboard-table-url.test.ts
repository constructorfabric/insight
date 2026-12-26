import { describe, expect, it } from "vitest";

import {
  dashboardTableChoice,
  filterTableRows,
  setDashboardTableSearch,
  sortFromHeader,
  sortTableRows,
  tableChoicesIn,
  tableSearchKey,
  tableSortKey,
} from "./dashboard-table-url";

describe("dashboard table URL choices", () => {
  it("names each table sort and search with the widget id", () => {
    expect(tableSortKey("w1")).toBe("sort.w1");
    expect(tableSearchKey("w2")).toBe("q.w2");
  });

  it("keeps only the rows whose text holds the search", () => {
    expect(filterTableRows([["Ada"], ["Bob"]], "ad")).toEqual([["Ada"]]);
    expect(filterTableRows([["Ada"], ["Bob"]], undefined)).toEqual([["Ada"], ["Bob"]]);
  });

  it("sorts the rows by the named column", () => {
    expect(sortTableRows([["Bob"], ["Ada"]], ["author"], "author")).toEqual([["Ada"], ["Bob"]]);
    expect(sortTableRows([["Ada"], ["Bob"]], ["author"], "-author")).toEqual([["Bob"], ["Ada"]]);
  });

  it("reads the sort of a header from aria-sort", () => {
    expect(sortFromHeader(0, "ascending", ["author"])).toBe("author");
    expect(sortFromHeader(0, "descending", ["author"])).toBe("-author");
    expect(sortFromHeader(0, "none", ["author"])).toBeUndefined();
  });

  it("reads the sort and search of a table in a shadow root", () => {
    const host = document.createElement("div");
    const shadow = host.attachShadow({ mode: "open" });
    shadow.innerHTML =
      '<input value="ada" /><table><thead><tr><th>#</th><th aria-sort="ascending">author</th></tr></thead></table>';

    expect(tableChoicesIn(host)).toEqual([
      { title: "", sort: "author", q: "ada", columns: ["author"] },
    ]);
  });

  it("reads each table choice from the page search", () => {
    setDashboardTableSearch({ "sort.w1": "author", "q.w1": "ada" });
    expect(dashboardTableChoice("w1")).toEqual({ sort: "author", q: "ada" });
    setDashboardTableSearch({});
  });
});
