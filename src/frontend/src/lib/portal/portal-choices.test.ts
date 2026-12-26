import { afterEach, describe, expect, it, vi } from "vitest";

import {
  readStoredChoices,
  readVisitSearch,
  rememberChoice,
  rememberTableVisitSearch,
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

  it("drops a stored foreign team while the visible set is still unknown", () => {
    rememberChoice(ANN, "team", BOB);
    expect(storedSearchForPath("/explore/dev/git-output", ANN, undefined).scope).toBeUndefined();
    expect(storedPeopleTeam(ANN, undefined)).toBeUndefined();
  });

  it("keeps each dashboard table sort as its own stored choice", () => {
    rememberChoice(ANN, "sort.w1", "author", "/dashboards/board-1");
    rememberChoice(ANN, "sort.w2", "-lines", "/dashboards/board-1");
    expect(storedSearchForPath("/dashboards/board-1", ANN)).toMatchObject({
      "sort.w1": "author",
      "sort.w2": "-lines",
    });
  });

  it("keeps dashboard table search for Back and the menu, but not for the next visit", () => {
    rememberTableVisitSearch(ANN, "/dashboards/board-1", "w1", "ada");
    rememberTableVisitSearch(ANN, "/dashboards/board-1", "w2", "web");
    expect(storedSearchForPath("/dashboards/board-1", ANN)).toMatchObject({
      "q.w1": "ada",
      "q.w2": "web",
    });
    window.sessionStorage.clear();
    expect(storedSearchForPath("/dashboards/board-1", ANN)["q.w1"]).toBeUndefined();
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
    expect(storedSearchForPath("/explore/dev/git-output", ANN, new Set([ANN, BOB]))).toMatchObject({
      scope: BOB,
    });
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

  it("restores stored Team over time weeks and change", () => {
    rememberChoice(ANN, "weeks", "4", "over-time");
    rememberChoice(ANN, "change", "2026-10-15", "over-time");
    expect(storedSearchForPath(`/people/${ANN}/team/over-time`, ANN)).toMatchObject({
      weeks: 4,
      change: "2026-10-15",
    });
  });

  it("restores a stored Metrics view compare list", () => {
    rememberChoice(ANN, "compare", `${ANN},${BOB}`, "metrics");
    expect(storedSearchForPath(`/people/${ANN}/team/metrics`, ANN).compare).toBe(`${ANN},${BOB}`);
  });

  it("restores a stored direct-reports choice on Explore", () => {
    rememberChoice(ANN, "direct", "true", "explore");
    expect(storedSearchForPath("/explore/dev/git-output", ANN).direct).toBe(true);
  });

  it("restores stored dashboard tags and ownership", () => {
    rememberChoice(ANN, "tag", JSON.stringify(["Ops", "2026"]), "dashboards");
    rememberChoice(ANN, "owned", "me", "dashboards");
    expect(storedSearchForPath("/dashboards", ANN)).toMatchObject({
      tag: ["Ops", "2026"],
      owned: "me",
    });
  });

  it("restores stored identities source and kind", () => {
    rememberChoice(ANN, "src", "github", "identities");
    rememberChoice(ANN, "kind", "confirm", "identities");
    expect(storedSearchForPath("/manage/identities", ANN)).toMatchObject({
      src: "github",
      kind: "confirm",
    });
  });
});
