import { afterEach, describe, expect, it, vi } from "vitest";

import {
  readStoredChoices,
  readVisitSearch,
  rememberChoice,
  rememberVisitSearch,
  storedPeopleTeam,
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

  it("opens every page when the storage getter itself throws", () => {
    const local = Object.getOwnPropertyDescriptor(window, "localStorage");
    const session = Object.getOwnPropertyDescriptor(window, "sessionStorage");
    Object.defineProperty(window, "localStorage", {
      configurable: true,
      get() {
        throw new Error("blocked");
      },
    });
    Object.defineProperty(window, "sessionStorage", {
      configurable: true,
      get() {
        throw new Error("blocked");
      },
    });
    try {
      expect(() => rememberChoice(ANN, "period", "quarter")).not.toThrow();
      expect(readStoredChoices(ANN)).toEqual({});
      expect(storedSearchForPath("/home", ANN)).toEqual({});
    } finally {
      if (local) Object.defineProperty(window, "localStorage", local);
      if (session) Object.defineProperty(window, "sessionStorage", session);
    }
  });

  it("ignores a stored page value that is not a string", () => {
    window.localStorage.setItem(
      `insight.choices.${ANN}`,
      JSON.stringify({ pages: { "work-profiles": { sort: { bad: true }, role: ["x"] } } }),
    );
    expect(storedSearchForPath("/people/work-profiles", ANN)).toEqual({});
  });

  it("drops a stored team that the reader cannot see from Explore", () => {
    rememberChoice(ANN, "team", BOB);
    expect(storedSearchForPath("/explore/dev/git-output", ANN, new Set([ANN]))).toEqual({});
  });

  it("keeps a stored foreign team while the visible set is still unknown", () => {
    rememberChoice(ANN, "team", BOB);
    expect(storedSearchForPath("/explore/dev/git-output", ANN, undefined)).toMatchObject({
      scope: BOB,
    });
    expect(storedPeopleTeam(ANN, undefined)).toBe(BOB);
  });

  it("drops a stored foreign team once the settled roster does not list it", () => {
    rememberChoice(ANN, "team", BOB);
    expect(storedPeopleTeam(ANN, new Set([ANN]))).toBeUndefined();
  });

  it("drops a stored role that is not a role id", () => {
    rememberChoice(ANN, "role", "not-a-role", "work-profiles");
    expect(storedSearchForPath("/people/work-profiles", ANN).role).toBeUndefined();
  });

  it("drops a stored role UUID that the live roles do not offer", () => {
    rememberChoice(ANN, "role", "00000000-0000-4000-8000-00000000dead", "work-profiles");
    expect(
      storedSearchForPath("/people/work-profiles", ANN, undefined, {
        roles: new Set(["00000000-0000-4000-8000-0000000000a1"]),
      }).role,
    ).toBeUndefined();
  });

  it("drops a stored metric that is not a metric key", () => {
    rememberChoice(ANN, "metrics", "not-a-metric", "metrics");
    expect(storedSearchForPath(`/people/${ANN}/team/metrics`, ANN).metrics).toBeUndefined();
  });

  it("drops a stored metric key that the catalogue does not offer", () => {
    rememberChoice(ANN, "metrics", "git.not_a_real_metric", "metrics");
    expect(
      storedSearchForPath(`/people/${ANN}/team/metrics`, ANN, undefined, {
        metrics: new Set(["git.commits"]),
      }).metrics,
    ).toBeUndefined();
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
