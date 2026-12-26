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
    {
      name: "Team over time",
      path: `/people/${ANN}/team/metrics`,
      search: {
        scope: ANN,
        team: DEV,
        weeks: 2,
        change: "2026-10-15",
        metrics: "git.commits",
        direct: true,
      },
      viewer: { personId: ANN, hasReports: true },
      to: `/people/${DEV}/team/over-time`,
      searchOut: { weeks: 2, change: "2026-10-15", metrics: "git.commits", direct: true },
    },
    {
      name: "a flat My team link",
      path: `/people/${ANN}/team`,
      search: { scope: ANN, period: "quarter", direct: true },
      viewer: { personId: ANN, hasReports: true, isFlat: true },
      to: "/people/team",
      searchOut: { period: "quarter", direct: true },
    },
    {
      name: "a flat Roster link",
      path: `/people/${ANN}/team/roster`,
      search: { scope: ANN, period: "quarter" },
      viewer: { personId: ANN, hasReports: true, isFlat: true },
      to: "/people/team/roster",
      searchOut: { period: "quarter" },
    },
    {
      name: "a flat Metrics link",
      path: `/people/${ANN}/team/metrics`,
      search: { scope: ANN, metrics: "git.commits", direct: true },
      viewer: { personId: ANN, hasReports: true, isFlat: true },
      to: "/people/team/metrics",
      searchOut: { metrics: "git.commits", direct: true },
    },
    {
      name: "a repository link",
      path: "/explore/dev/repositories",
      search: { repo: "acme/web.api", period: "quarter" },
      viewer: { personId: ANN, hasReports: true },
      to: "/explore/dev/repositories/acme/web.api",
      searchOut: { period: "quarter" },
    },
    {
      name: "an identities account link",
      path: "/manage/identities/find",
      search: { acct: "github:1:dev-1", find: "dev" },
      viewer: { personId: ANN, hasReports: true },
      to: "/manage/identities/accounts/github%3A1%3Adev-1",
      searchOut: { find: "dev" },
    },
    {
      name: "an identities person link",
      path: "/manage/identities/find",
      search: { person: DEV },
      viewer: { personId: ANN, hasReports: true },
      to: `/manage/identities/people/${DEV}`,
      searchOut: {},
    },
    {
      name: "an identities review row link",
      path: "/manage/identities",
      search: { acct: "github:1:dev-1", kind: "no_match" },
      viewer: { personId: ANN, hasReports: true },
      to: "/manage/identities/review/github%3A1%3Adev-1",
      searchOut: { kind: "no_match" },
    },
    {
      name: "a dashboard folder link",
      path: "/dashboards",
      search: { folder: "f1", tag: ["Ops"] },
      viewer: { personId: ANN, hasReports: true },
      to: "/dashboards/folders/f1",
      searchOut: { tag: ["Ops"] },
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

  it.each([
    {
      name: "My team",
      path: `/people/${ANN}/team`,
      search: { scope: ANN, period: "quarter", direct: true },
    },
    {
      name: "Roster",
      path: `/people/${ANN}/team/roster`,
      search: { scope: ANN, period: "month" },
    },
    {
      name: "Metrics view",
      path: `/people/${ANN}/team/metrics`,
      search: { scope: ANN, metrics: "git.commits" },
    },
    {
      name: "identities accounts with no key",
      path: "/manage/identities/accounts",
      search: {},
    },
    {
      name: "identities people with no key",
      path: "/manage/identities/people",
      search: {},
    },
    {
      name: "identities review with no key",
      path: "/manage/identities/review",
      search: {},
    },
  ])("leaves $name when the path is already the target or has no key", ({ path, search }) => {
    expect(legacyRedirect(path, search, { personId: ANN, hasReports: true })).toBeNull();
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
