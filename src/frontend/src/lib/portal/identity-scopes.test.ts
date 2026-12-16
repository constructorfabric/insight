import { describe, expect, it } from "vitest";

import { parseScope } from "./identity-scopes";

describe("parseScope", () => {
  it.each([
    [undefined, "review"],
    ["review", "review"],
    ["find", "find"],
    ["queue", "review"],
    ["person", "find"],
    ["people", "find"],
    ["accounts", "find"],
    ["nope", undefined],
    ["", undefined],
  ])("reads %j as the %s scope", (raw, scope) => {
    expect(parseScope(raw)).toBe(scope);
  });
});
