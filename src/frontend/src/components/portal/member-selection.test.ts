import { describe, expect, it } from "vitest";

import { paramFromSelection, selectionFromParam } from "./member-selection";

const members = ["a", "b", "c", "d"].map((entityId) => ({ entityId }));
const selected = (...ids: string[]) => ({ kind: "selected" as const, ids: new Set(ids) });

describe("the member filter in the URL", () => {
  it.each([
    ["all members", { kind: "all" as const }, undefined],
    ["nobody", selected(), "none"],
    ["a few members", selected("a"), "a"],
    ["half of the members", selected("a", "b"), "a,b"],
    ["all but one member", selected("a", "b", "c"), "-d"],
  ])("holds %s and reads the same choice again", (_case, selection, param) => {
    expect(paramFromSelection(selection, members)).toBe(param);
    expect(selectionFromParam(param, members)).toStrictEqual(selection);
  });

  it("has no value when each member is selected", () => {
    expect(paramFromSelection(selected("a", "b", "c", "d"), members)).toBeUndefined();
  });

  it.each(["x", "-x"])("shows all members when %s names no member of the team", (param) => {
    expect(selectionFromParam(param, members)).toStrictEqual({ kind: "all" });
  });

  it("stays short when the reader removes one of 250 people", () => {
    const team = Array.from({ length: 250 }, (_, i) => ({ entityId: `person-${i}` }));
    const rest = selected(...team.slice(1).map((member) => member.entityId));
    expect(paramFromSelection(rest, team)).toBe("-person-0");
  });
});
