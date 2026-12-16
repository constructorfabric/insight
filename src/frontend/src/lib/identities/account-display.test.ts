import { describe, expect, it } from "vitest";

import { accountLabel, isInactive } from "./account-display";

describe("accountLabel", () => {
  it("never labels an account with blank padding", () => {
    expect(accountLabel({ account_id: "42", email: " ", username: "\t" })).toBe("42");
  });
});

describe("isInactive", () => {
  it.each([
    [null, false],
    ["", false],
    ["Active", false],
    [" active ", false],
    ["Inactive", true],
    ["terminated", true],
  ])("reads status %j as inactive: %s", (status, inactive) => {
    expect(isInactive({ status })).toBe(inactive);
  });
});
