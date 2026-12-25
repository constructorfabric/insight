import { afterEach, describe, expect, it, vi } from "vitest";

import {
  readStoredChoices,
  readVisitSearch,
  rememberChoice,
  rememberVisitSearch,
  storedSearchForPath,
} from "./portal-choices";

const ANN = "aaaaaaaa-1111-4111-8111-111111111111";
const BOB = "bbbbbbbb-2222-4222-8222-222222222222";

afterEach(() => {
  window.localStorage.clear();
  window.sessionStorage.clear();
  vi.restoreAllMocks();
});

describe("stored choices", () => {
  it("keeps each signed-in person on a separate key", () => {
    rememberChoice(ANN, "period", "quarter");
    rememberChoice(BOB, "period", "week");

    expect(readStoredChoices(ANN).period).toBe("quarter");
    expect(readStoredChoices(BOB).period).toBe("week");
  });

  it("opens every page when the browser blocks storage", () => {
    vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => {
      throw new Error("blocked");
    });
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new Error("blocked");
    });

    expect(() => rememberChoice(ANN, "period", "quarter")).not.toThrow();
    expect(readStoredChoices(ANN)).toEqual({});
    expect(storedSearchForPath("/home", ANN)).toEqual({});
  });

  it("does not keep search text for the next visit", () => {
    rememberVisitSearch(ANN, "/people/team/roster", "ann");
    expect(readVisitSearch(ANN, "/people/team/roster")).toBe("ann");
    expect(storedSearchForPath("/people/team/roster", ANN).q).toBe("ann");

    window.sessionStorage.clear();
    expect(storedSearchForPath("/people/team/roster", ANN).q).toBeUndefined();
  });

  it("puts the stored team on Explore as scope when it is not the reader", () => {
    rememberChoice(ANN, "team", BOB);
    expect(storedSearchForPath("/explore/dev/git-output", ANN)).toMatchObject({ scope: BOB });
  });

  it("leaves Explore without scope when the stored team is the reader", () => {
    rememberChoice(ANN, "team", ANN);
    expect(storedSearchForPath("/explore/dev/git-output", ANN).scope).toBeUndefined();
  });

  it("puts stored custom dates on the next visit", () => {
    rememberChoice(ANN, "from", "2026-07-01");
    rememberChoice(ANN, "to", "2026-07-15");
    expect(storedSearchForPath("/home", ANN)).toMatchObject({
      from: "2026-07-01",
      to: "2026-07-15",
    });
  });
});
