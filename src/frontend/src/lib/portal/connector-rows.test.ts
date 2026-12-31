import { expect, it } from "vitest";

import type { ConnectorHealth } from "@/api/connector-health-client";
import i18n from "@/i18n";

import {
  includedRows,
  mainRow,
  rowAfterRemoval,
  rowLabel,
  titleList,
} from "./connector-rows";

const row = (
  connector: string,
  source_id: string,
  rest: Partial<ConnectorHealth> = {}
): ConnectorHealth => ({
  connector,
  source_id,
  title: connector,
  configured: true,
  ...rest,
});
const joined = (source_id: string) =>
  row("zoom-joined", source_id, { included_with: "zoom" });

const ROWS = [
  row("github", "a"),
  row("zoom", "b"),
  joined("b"),
  row("zoom", "c"),
  joined("c"),
];

it.each([
  [{ display_name: "Example Lab" }, "github · Example Lab"],
  [{}, "github · a"],
  [{ source_id: null }, "github"],
])("labels a row with %j as %s", (rest, label) => {
  expect(rowLabel(row("github", "a", rest))).toBe(label);
});

it("ties an included row to the main row with the same source", () => {
  expect(includedRows(ROWS, ROWS[3])).toEqual([ROWS[4]]);
  expect(mainRow(ROWS, ROWS[4])).toBe(ROWS[3]);
});

it("picks the main row after a removed connector, or the row before the last", () => {
  expect(rowAfterRemoval(ROWS, ROWS[1])).toBe(ROWS[3]);
  expect(rowAfterRemoval(ROWS, ROWS[3])).toBe(ROWS[2]);
  expect(rowAfterRemoval([ROWS[0]], ROWS[0])).toBeUndefined();
});

it.each([
  [
    ["Zoom Joined Meetings"],
    "Also adds Zoom Joined Meetings.",
    "This also removes Zoom Joined Meetings. Their syncs stop, and their data no longer shows in analytics.",
  ],
  [
    ["Example Calls", "Example Rooms"],
    "Also adds Example Calls and Example Rooms.",
    "This also removes Example Calls and Example Rooms. Their syncs stop, and their data no longer shows in analytics.",
  ],
])(
  "names the bundled connectors %j in the form and in the remove dialog",
  (titles, adds, removes) => {
    const names = titleList(titles);

    expect(i18n.t("connectors.manage.includes", names)).toBe(adds);
    expect(i18n.t("connectors.manage.removes_too", names)).toBe(removes);
  }
);
