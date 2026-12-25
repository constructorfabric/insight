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
      searchOut: {},
    },
    {
      name: "a Work profile of one person",
      path: `/people/${ANN}/team/score`,
      search: { scope: ANN, focus: DEV, role: "00000000-0000-4000-8000-0000000000a1" },
      viewer: { personId: ANN, hasReports: true },
      to: `/people/${DEV}/work-profile`,
      searchOut: { role: "00000000-0000-4000-8000-0000000000a1" },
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

  it.each([
    {
      name: "a repository link",
      path: "/explore/dev/repositories",
      search: { repo: "acme/web.api", period: "quarter" },
      to: "/explore/dev/repositories/acme/web.api",
      searchOut: { period: "quarter" },
    },
    {
      name: "an identities account link",
      path: "/manage/identities/find",
      search: { acct: "github:1:dev-1", find: "dev" },
      to: "/manage/identities/accounts/github%3A1%3Adev-1",
      searchOut: { find: "dev" },
    },
    {
      name: "an identities person link",
      path: "/manage/identities/find",
      search: { person: DEV },
      to: `/manage/identities/people/${DEV}`,
      searchOut: {},
    },
    {
      name: "an identities review row link",
      path: "/manage/identities",
      search: { acct: "github:1:dev-1" },
      to: "/manage/identities/review/github%3A1%3Adev-1",
      searchOut: {},
    },
    {
      name: "a dashboard folder link",
      path: "/dashboards",
      search: { folder: "f1", tag: ["Ops"] },
      to: "/dashboards/folders/f1",
      searchOut: { tag: ["Ops"] },
    },
  ])("sends $name to the target and drops keys the page does not read", ({
    path,
    search,
    to,
    searchOut,
  }) => {
    expect(legacyRedirect(path, search, { personId: ANN, hasReports: true })).toEqual({
      pathname: to,
      search: searchOut,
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
