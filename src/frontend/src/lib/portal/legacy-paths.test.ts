import { describe, expect, it } from "vitest";

import { legacyRedirect } from "./legacy-paths";

const ANN = "aaaaaaaa-1111-4111-8111-111111111111";
const DEV = "bbbbbbbb-2222-4222-8222-222222222222";
const MISSING = "cccccccc-3333-4333-8333-333333333333";

describe("legacyRedirect", () => {
  it.each([
    {
      name: "a Work profile list of a lead",
      path: `/people/${ANN}/team/score`,
      search: { scope: ANN, period: "quarter" },
      viewer: { personId: ANN, hasReports: true },
      to: "/people/work-profiles",
      searchOut: { period: "quarter" },
    },
    {
      name: "a Work profile of one person",
      path: `/people/${ANN}/team/score`,
      search: { scope: ANN, focus: DEV, role: "role-1" },
      viewer: { personId: ANN, hasReports: true },
      to: `/people/${DEV}/work-profile`,
      searchOut: { role: "role-1" },
    },
    {
      name: "a list link of a reader with no reports",
      path: `/people/${DEV}/team/score`,
      search: { scope: DEV },
      viewer: { personId: DEV, hasReports: false },
      to: `/people/${DEV}/work-profile`,
      searchOut: {},
    },
  ])("sends $name to the target and drops keys the page does not read", ({
    path,
    search,
    viewer,
    to,
    searchOut,
  }) => {
    expect(legacyRedirect(path, search, viewer)).toEqual({
      pathname: to,
      search: searchOut,
      replace: true,
    });
  });

  it("sends an old Team over time link to the team in the query", () => {
    expect(
      legacyRedirect(
        `/people/${ANN}/team/metrics`,
        { scope: ANN, team: DEV, weeks: 2, change: "2026-10-15", metrics: "git.commits" },
        { personId: ANN, hasReports: true },
      ),
    ).toEqual({
      pathname: `/people/${DEV}/team/over-time`,
      search: { weeks: 2, change: "2026-10-15", metrics: "git.commits" },
      replace: true,
    });
  });

  it("sends an old team link of a flat install to a path with no person", () => {
    expect(
      legacyRedirect(
        `/people/${ANN}/team/roster`,
        { scope: ANN, period: "quarter" },
        { personId: ANN, hasReports: true, isFlat: true },
      ),
    ).toEqual({
      pathname: "/people/team/roster",
      search: { period: "quarter" },
      replace: true,
    });
  });

  it("leaves a path that is already a target", () => {
    expect(
      legacyRedirect("/people/work-profiles", { period: "month" }, { personId: ANN, hasReports: true }),
    ).toBeNull();
    expect(
      legacyRedirect(`/people/${MISSING}/work-profile`, {}, { personId: ANN, hasReports: true }),
    ).toBeNull();
  });
});
