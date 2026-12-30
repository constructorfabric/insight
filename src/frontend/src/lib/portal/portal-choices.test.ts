import { afterEach, describe, expect, it, vi } from "vitest";

import {
  readStoredChoices,
  readVisitSearch,
  rememberChoice,
  rememberPageChoice,
  rememberVisitSearch,
  storedPeopleTeam,
  storedSearchForPath,
} from "./portal-choices";

const ANN = "aaaaaaaa-1111-4111-8111-111111111111";
const BOB = "bbbbbbbb-2222-4222-8222-222222222222";
const CY = "cccccccc-3333-4333-8333-333333333333";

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

  it.each([
    ["from", undefined, "2026-07-01"],
    ["to", undefined, "2026-07-15"],
    ["from", "platform-usage", "2026-07-01"],
    ["to", "platform-usage", "2026-07-15"],
    ["change", "over-time", "2026-10-15"],
    ["members", "my-team", BOB],
    ["compare", "metrics", `${ANN},${BOB}`],
    ["tag", "dashboards", JSON.stringify(["Ops"])],
    ["src", "identities", "github"],
    ["kind", "identities", "confirm"],
  ])("keeps %s of page %s only until the tab closes", (key, page, value) => {
    const saved = () => {
      const choices = readStoredChoices(ANN);
      return page ? choices.pages?.[page]?.[key] : choices[key as "from" | "to"];
    };
    rememberChoice(ANN, key, value, page);
    expect(saved()).toBe(value);

    window.sessionStorage.clear();
    expect(saved()).toBeUndefined();
  });

  it.each([
    ["period", undefined, "quarter"],
    ["slice", undefined, "role"],
    ["team", undefined, BOB],
    ["direct", undefined, BOB],
    ["role", "work-profiles", "00000000-0000-4000-8000-0000000000a1"],
    ["sort", "my-team", "name"],
    ["metrics", "metrics", "git.commits"],
    ["weeks", "over-time", "4"],
    ["grain", "reports", "week"],
    ["owned", "dashboards", "me"],
    ["range", "metric-page", "30d"],
  ])("keeps %s of page %s after the tab closes", (key, page, value) => {
    rememberChoice(ANN, key, value, page);
    window.sessionStorage.clear();

    const choices = readStoredChoices(ANN);
    expect(page ? choices.pages?.[page]?.[key] : choices[key as "period"]).toBe(value);
  });

  it("keeps the other choices of a page when one choice changes", () => {
    rememberChoice(ANN, "sort", "name", "my-team");
    rememberChoice(ANN, "members", BOB, "my-team");
    rememberChoice(ANN, "members", undefined, "my-team");
    expect(readStoredChoices(ANN).pages?.["my-team"]).toEqual({ sort: "name" });

    rememberChoice(ANN, "members", CY, "my-team");
    rememberChoice(ANN, "sort", undefined, "my-team");
    expect(readStoredChoices(ANN).pages?.["my-team"]).toEqual({ members: CY });
  });

  it("puts the stored team on Explore as scope when it is not the reader", () => {
    rememberChoice(ANN, "team", BOB);
    expect(storedSearchForPath("/explore/dev/git-output", ANN)).toMatchObject({ scope: BOB });
  });

  it("leaves Explore without scope when the stored team is the reader", () => {
    rememberChoice(ANN, "team", ANN);
    expect(storedSearchForPath("/explore/dev/git-output", ANN).scope).toBeUndefined();
  });

  it("restores stored custom dates", () => {
    rememberChoice(ANN, "from", "2026-07-01");
    rememberChoice(ANN, "to", "2026-07-15");
    expect(storedSearchForPath("/home", ANN)).toMatchObject({
      from: "2026-07-01",
      to: "2026-07-15",
    });
  });

  it("restores stored Team over time weeks and change", () => {
    rememberPageChoice(ANN, `/people/${BOB}/team/over-time`, "weeks", "4");
    rememberPageChoice(ANN, `/people/${BOB}/team/over-time`, "change", "2026-10-15");
    expect(storedSearchForPath(`/people/${ANN}/team/over-time`, ANN)).toMatchObject({
      weeks: 4,
      change: "2026-10-15",
    });
  });

  it("restores a stored Metrics view compare list", () => {
    rememberPageChoice(ANN, `/people/${ANN}/team/metrics`, "compare", `${ANN},${BOB}`);
    expect(storedSearchForPath(`/people/${ANN}/team/metrics`, ANN).compare).toBe(`${ANN},${BOB}`);
  });

  it.each([
    { stored: `${ANN},${BOB},${CY}`, kept: `${ANN},${BOB}`, reason: "drops the person who is not in the team" },
    { stored: `${ANN},${CY}`, kept: undefined, reason: "drops a list with fewer than two people of the team" },
  ])("$reason from the stored compare list", ({ stored, kept }) => {
    rememberPageChoice(ANN, `/people/${ANN}/team/metrics`, "compare", stored);

    expect(
      storedSearchForPath(`/people/${ANN}/team/metrics`, ANN, undefined, {
        people: new Set([ANN, BOB]),
      }).compare,
    ).toBe(kept);
  });

  it("drops a stored member who left the team from My team, and keeps an empty choice", () => {
    const people = new Set([ANN, BOB]);
    const team = `/people/${ANN}/team`;
    rememberPageChoice(ANN, team, "members", CY);
    expect(
      storedSearchForPath(`/people/${ANN}/team`, ANN, undefined, { people }).members,
    ).toBeUndefined();

    rememberPageChoice(ANN, team, "members", `-${BOB},${CY}`);
    expect(storedSearchForPath(`/people/${ANN}/team`, ANN, undefined, { people }).members).toBe(
      `-${BOB}`,
    );

    rememberPageChoice(ANN, team, "members", "none");
    expect(storedSearchForPath(`/people/${ANN}/team`, ANN, undefined, { people }).members).toBe(
      "none",
    );
  });

  it.each([
    { key: "members", page: "team", value: "none" },
    { key: "compare", page: "team/metrics", value: `${ANN},${BOB}` },
  ])("keeps $key for its own team only", ({ key, page, value }) => {
    rememberPageChoice(ANN, `/people/${ANN}/${page}`, key, value);

    expect(storedSearchForPath(`/people/${ANN}/${page}`, ANN)).toEqual({ [key]: value });
    expect(storedSearchForPath(`/people/${BOB}/${page}`, ANN)).toEqual({});
  });

  it("keeps the range and the sort of a dashboard, metric or widget for that one only", () => {
    rememberPageChoice(ANN, "/dashboards/board-1", "range", "P7D");
    rememberPageChoice(ANN, "/dashboards/metrics/lines", "sort", "-author");

    expect(storedSearchForPath("/dashboards/board-1", ANN)).toEqual({ range: "P7D" });
    expect(storedSearchForPath("/dashboards/board-2", ANN)).toEqual({});
    expect(storedSearchForPath("/dashboards/metrics/lines", ANN)).toEqual({ sort: "-author" });
    expect(storedSearchForPath("/dashboards/widgets/lines", ANN)).toEqual({});
  });

  it("keeps custom dates of a dashboard until the tab closes, and then its last preset", () => {
    rememberPageChoice(ANN, "/dashboards/board-1", "range", "P7D");
    rememberPageChoice(ANN, "/dashboards/board-1", "range", "2026-12-01/2026-12-08");
    expect(storedSearchForPath("/dashboards/board-1", ANN)).toEqual({
      range: "2026-12-01/2026-12-08",
    });

    window.sessionStorage.clear();
    expect(storedSearchForPath("/dashboards/board-1", ANN)).toEqual({ range: "P7D" });
  });

  it.each([
    ["P30D", { range: "P30D" }],
    [undefined, {}],
  ])("replaces custom dates of a dashboard with %s", (range, search) => {
    rememberPageChoice(ANN, "/dashboards/board-1", "range", "2026-12-01/2026-12-08");
    rememberPageChoice(ANN, "/dashboards/board-1", "range", range);

    expect(storedSearchForPath("/dashboards/board-1", ANN)).toEqual(search);
  });

  it("restores the direct-reports choice of a team on My team and on the sections that follow the team", () => {
    rememberChoice(ANN, "team", BOB);
    rememberChoice(ANN, "direct", BOB);

    expect(storedSearchForPath(`/people/${BOB}/team`, ANN).direct).toBe(true);
    expect(storedSearchForPath("/explore/dev/git-output", ANN)).toMatchObject({
      scope: BOB,
      direct: true,
    });
    expect(storedSearchForPath("/explore/ai", ANN).direct).toBe(true);
    expect(storedSearchForPath("/reports/builder", ANN).direct).toBe(true);
  });

  it("does not put the direct-reports choice of one team on a different team", () => {
    rememberChoice(ANN, "direct", BOB);

    expect(storedSearchForPath(`/people/${ANN}/team`, ANN).direct).toBeUndefined();
    expect(storedSearchForPath("/explore/dev/git-output", ANN).direct).toBeUndefined();
  });

  it("does not put the direct-reports choice of a team that the reader cannot see any more on Explore", () => {
    rememberChoice(ANN, "team", BOB);
    rememberChoice(ANN, "direct", BOB);

    expect(storedSearchForPath("/explore/dev/git-output", ANN, new Set([ANN]))).toEqual({});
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
