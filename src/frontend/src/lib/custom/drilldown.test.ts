import { describe, expect, it } from "vitest";

import type { DrilldownColumn, Widget } from "@/api/custom-client";
import {
  detailMetrics,
  drawable,
  leading,
  namedColumn,
  pointText,
} from "./drilldown";

const column = (
  key: string,
  type: DrilldownColumn["type"],
  { percent = false, exact = false } = {}
): DrilldownColumn => ({
  key,
  label: key,
  type,
  sortable: true,
  percent,
  exact,
});

describe("drawable", () => {
  it.each([
    ["an identifier", column("issue", "number"), 4385, 4385],
    ["a large count", column("lines", "number"), 1234567, 1234567],
    [
      "a 64-bit count sent as text",
      column("bytes", "number"),
      "18446744073709551615",
      "18446744073709551615",
    ],
    ["a missing number", column("lines", "number"), null, null],
    ["a list", column("assignees", "string"), ["a", "b"], ["a", "b"]],
    [
      "a fraction the metric marks exact",
      column("share", "number", { exact: true }),
      0.3333,
      0.3333,
    ],
    [
      "a percent the metric marks exact, marked as one",
      column("rate", "number", { percent: true, exact: true }),
      33.333333333333336,
      "33.333333333333336%",
    ],
  ])("keeps %s as the record holds it", (_case, col, value, shown) => {
    expect(
      drawable({ values: { [col.key]: value } }, [col]).values[col.key],
      _case
    ).toEqual(shown);
  });

  it.each([
    ["a fraction", column("share", "number"), 0.3333, "0.33"],
    ["a float sum", column("cost", "number"), 1234.5678901234999, "1234.57"],
    ["a sum that should be zero", column("cost", "number"), -2.1e-16, "0"],
    ["a short fraction", column("cost", "number"), 2.5, "2.5"],
    [
      "a percent",
      column("rate", "number", { percent: true }),
      11.111111111111112,
      "11.11%",
    ],
    ["a whole percent", column("rate", "number", { percent: true }), 50, "50%"],
  ])(
    "writes %s to at most two decimals unless exact",
    (_case, col, value, shown) => {
      expect(
        drawable({ values: { [col.key]: value } }, [col]).values[col.key],
        _case
      ).toEqual(shown);
    }
  );

  it.each<[string, DrilldownColumn, unknown, unknown]>([
    ["hours", { ...column("lead", "number"), unit: "h" }, 52.4, "52h 24m"],
    [
      "seconds past a day",
      { ...column("ci", "number"), unit: "s" },
      983_640,
      "273h 14m",
    ],
    ["milliseconds", { ...column("wait", "number"), unit: "ms" }, 120, "120ms"],
    [
      "a missing duration",
      { ...column("lead", "number"), unit: "h" },
      null,
      null,
    ],
    [
      "a number with no unit",
      { ...column("lead", "number"), unit: null },
      52,
      52,
    ],
  ])(
    "writes a duration column in %s as at most two parts",
    (_case, col, value, shown) => {
      expect(
        drawable({ values: { [col.key]: value } }, [col]).values[col.key],
        _case
      ).toEqual(shown);
    }
  );

  it("writes money with its currency, and leaves a column without one as a number", () => {
    const spend = { ...column("spend", "number"), currency: "USD" };
    const euros = { ...column("fee", "number"), currency: "EUR" };
    expect(
      drawable({ values: { spend: 7.228, fee: 1234.5, n: 3 } }, [
        spend,
        euros,
        column("n", "number"),
      ]).values
    ).toEqual({ spend: "$7.23", fee: "€1,234.50", n: 3 });
  });

  it("links a cell that is an absolute URL", () => {
    const url = "https://example.com/pull/1";
    expect(
      drawable({ values: { pr: url } }, [column("pr", "string")]).links
    ).toEqual({
      pr: url,
    });
  });

  it("puts the link of a record on the column that names it, before the person", () => {
    const link = "https://tracker.example.com/issue/EX-7";
    const row = {
      values: {
        time: "2026-09-02 10:00:00",
        issue: "EX-7",
        person: "Alice Example",
      },
      link,
    };

    expect(
      drawable(row, [
        column("time", "date"),
        column("issue", "string"),
        column("person", "string"),
      ]).links
    ).toEqual({ issue: link });
  });
});

describe("pointText", () => {
  it("names the column of each role in role order, a bucket start as its day and a null as empty", () => {
    expect(
      pointText(
        {
          series: null,
          x: "2026-10-01 00:00:00",
          label: "example-web",
        },
        {
          type: "scatter",
          metric: "m",
          x: "bucket",
          y: "runs",
          series: "team",
          label: "repo",
        }
      )
    ).toBe("Date is 2026-10-01 and Repo is example-web and Team is empty");
  });

  it("names a column by its field label when the widget's metric has one", () => {
    expect(
      pointText(
        { x: "2026-10-01", series: "fix" },
        { type: "bar", metric: "m", x: "bucket", y: "runs", series: "outcome" },
        { outcome: "Outcome of the fix", bucket: "Day" }
      )
    ).toBe("Day is 2026-10-01 and Outcome of the fix is fix");
  });
});

describe("namedColumn", () => {
  it("names a column the service left unlabelled as a chart names it, and keeps a field label", () => {
    expect(namedColumn(column("merged_at", "date")).label).toBe("Merged at");
    expect(namedColumn(column("bucket", "date")).label).toBe("Date");
    expect(
      namedColumn({ ...column("over", "number"), label: "Over the limit" })
        .label
    ).toBe("Over the limit");
  });
});

describe("leading", () => {
  const keys = (columns: { key: string }[]) => columns.map(({ key }) => key);
  const columns = ["title", "author", "repo", "hours"].map((key) => ({ key }));

  it("puts the column of the first sort second, after the column that names each row", () => {
    expect(keys(leading(columns, "hours"))).toEqual([
      "title",
      "hours",
      "author",
      "repo",
    ]);
  });

  it.each([["title"], ["author"], ["missing"], [undefined]])(
    "keeps the order for the sort column %s, which already shows or is not there",
    (key) => {
      expect(keys(leading(columns, key))).toEqual(keys(columns));
    }
  );
});

describe("detailMetrics", () => {
  const widget = (detail: Widget["detail"]): Widget => ({
    type: "table",
    metric: "per-team",
    columns: [],
    ...(detail === undefined ? {} : { detail }),
  });

  it.each<[string, Widget["detail"], string[]]>([
    ["no detail", undefined, []],
    ["a null detail", null, []],
    ["one metric", "passed", ["passed"]],
    ["a list", ["passed", "failed"], ["passed", "failed"]],
  ])("reads %s", (_, detail, expected) => {
    expect(detailMetrics(widget(detail))).toEqual(expected);
  });
});
