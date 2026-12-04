import { describe, expect, it } from "vitest";

import type { Widget } from "@/api/custom-client";
import {
  chartChoices,
  chartKind,
  detailColumns,
  switchedTo,
  type ChartKind,
} from "@/lib/custom/chart-types";

const line: Widget = {
  type: "line",
  metric: "m",
  title: "Deploys",
  detail: "Per day",
  x: "day",
  y: "deploys",
  target: { value: 10 },
};
const stackedBar: Widget = {
  type: "bar",
  metric: "m",
  x: "day",
  y: "deploys",
  series: "team",
  labels: true,
  colors: { core: "info" },
};

const severalLines: Widget = {
  type: "line",
  metric: "m",
  x: "bucket",
  y: ["deploys", "reverts"],
};
const compared: Widget = {
  type: "line",
  metric: "m",
  x: "bucket",
  y: "deploys",
  compare: true,
};

const labelsOf = (widget: Widget, detail?: readonly string[]) =>
  chartChoices(widget, detail).map((choice) => choice.label);

describe("chartChoices", () => {
  it.each<[string, Widget, string[]]>([
    [
      "a line with no series",
      line,
      ["Line", "Area", "Bar", "Horizontal bar", "Pie"],
    ],
    [
      "a line over the bucket with no series",
      { type: "line", metric: "m", x: "bucket", y: "deploys" },
      ["Line", "Area", "Bar", "Horizontal bar", "Pie", "Calendar heatmap"],
    ],
    [
      "a line over the bucket with a series",
      { type: "line", metric: "m", x: "bucket", y: "deploys", series: "team" },
      [
        "Line",
        "Area",
        "Stacked bar",
        "Horizontal stacked bar",
        "100% stacked bar",
        "Horizontal 100% stacked bar",
        "Treemap",
        "Heatmap",
      ],
    ],
    [
      "a bar with a series",
      stackedBar,
      [
        "Line",
        "Area",
        "Stacked bar",
        "Horizontal stacked bar",
        "100% stacked bar",
        "Horizontal 100% stacked bar",
        "Treemap",
        "Heatmap",
      ],
    ],
    [
      "a pie",
      { type: "pie", metric: "m", label: "team", value: "deploys" },
      ["Line", "Area", "Bar", "Horizontal bar", "Pie"],
    ],
    [
      "a treemap with a group",
      {
        type: "treemap",
        metric: "m",
        label: "day",
        group: "team",
        value: "deploys",
      },
      [
        "Line",
        "Area",
        "Stacked bar",
        "Horizontal stacked bar",
        "100% stacked bar",
        "Horizontal 100% stacked bar",
        "Treemap",
        "Heatmap",
      ],
    ],
    [
      "a treemap with no group, its own kind among them",
      { type: "treemap", metric: "m", label: "team", value: "deploys" },
      ["Line", "Area", "Bar", "Horizontal bar", "Pie", "Treemap"],
    ],
    [
      "a calendar heatmap",
      { type: "heatmap", metric: "m", x: "bucket", value: "deploys" },
      ["Line", "Area", "Bar", "Horizontal bar", "Calendar heatmap"],
    ],
    [
      "a line of several y columns over the bucket",
      severalLines,
      ["Line", "Area", "Bar", "Horizontal bar"],
    ],
    ["a funnel", { type: "funnel", metric: "m", stages: ["a", "b"] }, []],
    ["a scatter", { type: "scatter", metric: "m", x: "a", y: "b" }, []],
    ["a stat", { type: "stat", metric: "m", value: "deploys" }, []],
    ["a table", { type: "table", metric: "m", columns: ["day"] }, []],
  ])("offers %s only the switches its columns fit", (_case, widget, labels) => {
    expect(labelsOf(widget)).toEqual(labels);
  });

  const drilled: Widget = {
    type: "bar",
    metric: "m",
    detail: "rows",
    x: "day",
    y: "deploys",
    series: "team",
  };

  it.each<[string, Widget, readonly string[] | undefined, string[]]>([
    [
      "a bar whose detail columns are not known yet, without the types that narrow by its series",
      drilled,
      undefined,
      [
        "Line",
        "Area",
        "Stacked bar",
        "Horizontal stacked bar",
        "100% stacked bar",
        "Horizontal 100% stacked bar",
      ],
    ],
    [
      "a bar whose detail lacks its series column, without the types that narrow by it",
      drilled,
      ["day", "id"],
      [
        "Line",
        "Area",
        "Stacked bar",
        "Horizontal stacked bar",
        "100% stacked bar",
        "Horizontal 100% stacked bar",
      ],
    ],
    [
      "a bar whose detail holds its series column, every type",
      drilled,
      ["day", "team", "id"],
      [
        "Line",
        "Area",
        "Stacked bar",
        "Horizontal stacked bar",
        "100% stacked bar",
        "Horizontal 100% stacked bar",
        "Treemap",
        "Heatmap",
      ],
    ],
    [
      "a heatmap with a detail, the treemap too, since the heatmap already narrows by both columns",
      {
        type: "heatmap",
        metric: "m",
        detail: "rows",
        x: "day",
        y: "team",
        value: "deploys",
      },
      undefined,
      [
        "Line",
        "Area",
        "Stacked bar",
        "Horizontal stacked bar",
        "100% stacked bar",
        "Horizontal 100% stacked bar",
        "Treemap",
        "Heatmap",
      ],
    ],
  ])("offers %s", (_case, widget, detail, labels) => {
    expect(labelsOf(widget, detail)).toEqual(labels);
  });

  it("reads a detail metric's columns as the backend does, with the bucket only when the metric has a clock", () => {
    const definition = {
      table: "t",
      fields: [
        { field: "team", type: "string", as_name: "team" },
        { field: "id", type: "string", as_name: "id" },
      ],
    };

    expect(detailColumns({ name: "Rows", definition })).toEqual(["team", "id"]);
    expect(
      detailColumns({
        name: "Rows",
        definition,
        clock: { field: "at", from: "metric" },
      })
    ).toEqual(["bucket", "team", "id"]);
  });

  it.each<[string, Widget, ChartKind, Widget]>([
    [
      "a line to a bar, keeping its title, detail and target",
      line,
      "bar",
      {
        type: "bar",
        metric: "m",
        title: "Deploys",
        detail: "Per day",
        x: "day",
        y: "deploys",
        target: { value: 10 },
      },
    ],
    [
      "a line to a horizontal bar",
      line,
      "horizontal-bar",
      {
        type: "bar",
        metric: "m",
        title: "Deploys",
        detail: "Per day",
        x: "day",
        y: "deploys",
        target: { value: 10 },
        horizontal: true,
      },
    ],
    [
      "a line with no series to a pie, label from x and value from y",
      line,
      "pie",
      {
        type: "pie",
        metric: "m",
        title: "Deploys",
        detail: "Per day",
        label: "day",
        value: "deploys",
      },
    ],
    [
      "a stacked bar to an area, dropping what only a bar draws",
      stackedBar,
      "area",
      { type: "area", metric: "m", x: "day", y: "deploys", series: "team" },
    ],
    [
      "a stacked bar to a 100% stacked bar, keeping its labels and colors",
      stackedBar,
      "percent-bar",
      {
        type: "bar",
        metric: "m",
        x: "day",
        y: "deploys",
        series: "team",
        labels: true,
        colors: { core: "info" },
        stack: "percent",
      },
    ],
    [
      "a bar with a series to a treemap, label from x, group from the series and value from y",
      stackedBar,
      "treemap",
      {
        type: "treemap",
        metric: "m",
        label: "day",
        group: "team",
        value: "deploys",
      },
    ],
    [
      "a bar with a series to a heatmap grid, y from the series",
      stackedBar,
      "heatmap",
      { type: "heatmap", metric: "m", x: "day", y: "team", value: "deploys" },
    ],
    [
      "a calendar heatmap to a line over its bucket",
      { type: "heatmap", metric: "m", x: "day", value: "deploys" },
      "line",
      { type: "line", metric: "m", x: "day", y: "deploys" },
    ],
    [
      "a line over the bucket to a calendar heatmap",
      { type: "line", metric: "m", x: "bucket", y: "deploys" },
      "calendar",
      { type: "heatmap", metric: "m", x: "bucket", value: "deploys" },
    ],
    [
      "a line of several y columns to a bar, keeping each column",
      severalLines,
      "bar",
      { type: "bar", metric: "m", x: "bucket", y: ["deploys", "reverts"] },
    ],
    [
      "a compared line to an area, keeping the comparison",
      compared,
      "area",
      { type: "area", metric: "m", x: "bucket", y: "deploys", compare: true },
    ],
    [
      "a compared line to a pie, dropping the comparison",
      compared,
      "pie",
      { type: "pie", metric: "m", label: "bucket", value: "deploys" },
    ],
  ])("switches %s", (_case, widget, kind, expected) => {
    expect(switchedTo(widget, kind)).toEqual(expected);
  });

  it.each<[string, Widget, ChartKind]>([
    ["a line with no series to a 100% stacked bar", line, "percent-bar"],
    ["a calendar heatmap by a column other than the bucket", line, "calendar"],
    ["a stat to a line", { type: "stat", metric: "m", value: "n" }, "line"],
    ["a line of several y columns to a pie", severalLines, "pie"],
    ["a line of several y columns to a calendar", severalLines, "calendar"],
  ])("refuses to switch %s", (_case, widget, kind) => {
    expect(switchedTo(widget, kind)).toBeUndefined();
  });

  const richBar: Widget = {
    type: "bar",
    metric: "m",
    title: "Deploys",
    detail: "rows",
    x: "bucket",
    y: "deploys",
    series: "team",
    labels: true,
    target: { value: 10, label: "Goal" },
    colors: { core: "info" },
  };
  const ACCEPTS: Record<string, readonly string[]> = {
    line: ["series", "target"],
    area: ["series", "target"],
    bar: ["series", "target", "labels", "colors"],
    pie: [],
    treemap: [],
    heatmap: [],
  };

  it.each(chartChoices(richBar, ["team"]).map((choice) => choice.kind))(
    "keeps through a switch to %s and back every field of a bar the other type accepts",
    (kind) => {
      const there = switchedTo(richBar, kind);
      const back = there && switchedTo(there, "bar");
      const kept = ACCEPTS[there?.type ?? ""] ?? [];

      expect(back).toMatchObject({
        type: "bar",
        metric: "m",
        title: "Deploys",
        detail: "rows",
        x: "bucket",
        y: "deploys",
      });
      for (const field of ["series", "target", "labels", "colors"] as const) {
        const value = (back as Record<string, unknown> | undefined)?.[field];
        expect(value, `${kind} keeps ${field}`).toEqual(
          kept.includes(field) || field === "series"
            ? richBar[field]
            : undefined
        );
      }
    }
  );
});

describe("chartKind", () => {
  it.each<[Widget, string | undefined]>([
    [line, "line"],
    [{ ...line, type: "area" }, "area"],
    [{ ...stackedBar, labels: undefined }, "bar"],
    [{ ...stackedBar, horizontal: true }, "horizontal-bar"],
    [{ ...stackedBar, stack: "percent" }, "percent-bar"],
    [
      { ...stackedBar, horizontal: true, stack: "percent" },
      "horizontal-percent-bar",
    ],
    [{ type: "pie", metric: "m", label: "a", value: "b" }, "pie"],
    [{ type: "heatmap", metric: "m", x: "a", value: "b" }, "calendar"],
    [{ type: "heatmap", metric: "m", x: "a", y: "c", value: "b" }, "heatmap"],
    [{ type: "stat", metric: "m", value: "b" }, undefined],
  ])("names the kind of %j as %s", (widget, kind) => {
    expect(chartKind(widget)).toBe(kind);
  });
});
