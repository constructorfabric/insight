import { describe, expect, it } from "vitest";

import { canSeePerson } from "./page-access";

const ANN = "aaaaaaaa-1111-4111-8111-111111111111";
const DEV = "bbbbbbbb-2222-4222-8222-222222222222";
const ZOE = "dddddddd-4444-4444-8444-444444444444";

describe("canSeePerson", () => {
  it("lets a reader open their own page", () => {
    expect(canSeePerson(ANN, ANN, [ANN, DEV])).toBe(true);
  });

  it("lets a reader open a person on the visible roster", () => {
    expect(canSeePerson(ANN, DEV, [ANN, DEV])).toBe(true);
  });

  it("hides a person who is not on the visible roster", () => {
    expect(canSeePerson(ANN, ZOE, [ANN, DEV])).toBe(false);
  });

  it("hides an id that does not exist", () => {
    expect(canSeePerson(ANN, "eeeeeeee-5555-4555-8555-555555555555", [ANN, DEV])).toBe(false);
  });
});
