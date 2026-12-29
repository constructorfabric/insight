import { describe, expect, it } from "vitest";

import { sameSearch, searchKeptOnPath, searchOverStored } from "./portal-page-search";

const ANN = "aaaaaaaa-1111-4111-8111-111111111111";
const BOB = "bbbbbbbb-2222-4222-8222-222222222222";

describe("searchKeptOnPath", () => {
  it.each([
    ["/explore/dev/git-output", { scope: BOB, period: "quarter" }, { scope: BOB, period: "quarter" }],
    ["/explore/ai", { scope: BOB, direct: true, slice: "division" }, { scope: BOB, direct: true, slice: "division" }],
    ["/reports/builder", { scope: BOB, period: "week" }, { scope: BOB, period: "week" }],
    ["/home", { period: "quarter", scope: BOB, metrics: "git.commits" }, { period: "quarter" }],
    [`/people/${ANN}`, { period: "month", scope: BOB }, { period: "month" }],
    [`/people/${ANN}/team`, { period: "week", direct: true, scope: ANN, metrics: "git.commits", sort: "name" }, { period: "week", direct: true, sort: "name" }],
    [`/people/${ANN}/team/metrics`, { metrics: "git.commits", compare: BOB, period: "month", role: "x" }, { metrics: "git.commits", compare: BOB, period: "month" }],
    [`/people/${ANN}/team/over-time`, { weeks: 2, change: "2026-10-15", metrics: "git.commits" }, { weeks: 2, change: "2026-10-15", metrics: "git.commits" }],
    [`/people/${ANN}/team/over-time`, { weeks: 2, compare: BOB, sort: "git.commits", direct: true }, { weeks: 2 }],
    [`/people/${ANN}/team/metrics`, { direct: true, sort: "name" }, { sort: "name" }],
    [`/people/${ANN}/team/roster`, { direct: true, sort: "name", q: "bob" }, { q: "bob" }],
    ["/explore/ai", { sort: "-name" }, { sort: "-name" }],
    ["/explore/ai/funnel", { sort: "-name", scope: BOB }, { scope: BOB }],
    ["/people/work-profiles", { role: "00000000-0000-4000-8000-0000000000a1", period: "quarter", scope: ANN }, { role: "00000000-0000-4000-8000-0000000000a1" }],
    [`/people/${BOB}/work-profile`, { role: "00000000-0000-4000-8000-0000000000a1", sort: "name", period: "month" }, { role: "00000000-0000-4000-8000-0000000000a1" }],
    ["/people/work-profiles", { role: "00000000-0000-4000-8000-0000000000a1", sort: "name" }, { role: "00000000-0000-4000-8000-0000000000a1", sort: "name" }],
    ["/manage/usage", { q: "ann", sort: "last_seen", pages: "views", actions: "opens", feedback: "-ts", period: "week", slice: "division" }, { q: "ann", sort: "last_seen", pages: "views", actions: "opens", feedback: "-ts", period: "week" }],
    ["/manage/news", { period: "quarter", scope: BOB }, {}],
    ["/manage/identities/find", { src: "github", find: "dev", period: "month", acct: "github:1:dev" }, { src: "github", find: "dev", acct: "github:1:dev" }],
    ["/manage/identities/find", { src: "github", find: "dev", kind: "no_match" }, { src: "github", find: "dev" }],
    ["/manage/identities", { kind: "no_match", src: "gitlab", acct: "github:1:dev" }, { kind: "no_match", src: "gitlab", acct: "github:1:dev" }],
    ["/manage/identities/review/github:1:dev", { kind: "no_match", src: "gitlab" }, { kind: "no_match", src: "gitlab" }],
    [`/people/${ANN}/team`, { period: "week", q: "foo", members: BOB, sort: "name" }, { period: "week", members: BOB, sort: "name" }],
    ["/people/team", { period: "week", q: "foo", sort: "name" }, { period: "week", sort: "name" }],
    [`/people/${ANN}/team/roster`, { q: "foo", period: "week" }, { q: "foo", period: "week" }],
    ["/people/team/roster", { q: "foo", period: "week" }, { q: "foo", period: "week" }],
    ["/dashboards", { tag: ["Ops"], owned: "me", folder: "f1", period: "month" }, { tag: ["Ops"], owned: "me", folder: "f1" }],
    ["/dashboards/folders/f1", { tag: ["Ops"], q: "ops", owned: "shared", period: "week" }, { tag: ["Ops"], q: "ops" }],
    ["/dashboards/board-1", { range: "P30D", tag: ["Ops"], period: "month" }, { range: "P30D" }],
    ["/dashboards/metrics/lines", { range: "P30D", sort: "author", q: "x" }, { range: "P30D", sort: "author" }],
    ["/dashboards/widgets/table", { range: "P30D", sort: "-lines" }, { range: "P30D", sort: "-lines" }],
  ] as const)("keeps only the keys that %s reads", (path, raw, kept) => {
    expect(searchKeptOnPath(path, raw, ANN)).toEqual(kept);
  });

  it("drops scope when it names the reader on Explore", () => {
    expect(searchKeptOnPath("/explore/dev/git-output", { scope: ANN, direct: true }, ANN)).toEqual({
      direct: true,
    });
  });

  it("drops a date range that is not valid", () => {
    expect(
      searchKeptOnPath("/explore/dev/git-output", { from: "2026-07-30", to: "2026-01-01" }, ANN),
    ).toEqual({});
  });

  it("keeps an old repository key on the lens path so the redirect can read it", () => {
    expect(
      searchKeptOnPath("/explore/dev/repositories", { repo: "acme/web.api", period: "quarter" }, ANN),
    ).toEqual({ repo: "acme/web.api", period: "quarter" });
  });

  it("treats two search objects as equal when only the key order differs", () => {
    expect(sameSearch({ scope: BOB, period: "quarter" }, { period: "quarter", scope: BOB })).toBe(
      true,
    );
    expect(sameSearch({ metrics: "git.commits", period: "quarter" }, { period: "quarter" })).toBe(
      false,
    );
  });

  it("keeps weeks and change on an old Team over time link until the redirect", () => {
    expect(
      searchKeptOnPath(
        `/people/${ANN}/team/metrics`,
        { team: BOB, weeks: 2, change: "2026-10-15", scope: ANN },
        ANN,
      ),
    ).toEqual({ team: BOB, weeks: 2, change: "2026-10-15" });
  });
});

describe("searchOverStored", () => {
  const DATES = { from: "2026-10-01", to: "2026-10-15" };

  it.each([
    ["the stored choices when the link has none", { period: "quarter", scope: BOB }, {}, { period: "quarter", scope: BOB }],
    ["the period of the link and no stored dates", DATES, { period: "quarter" }, { period: "quarter" }],
    ["the dates of the link and no stored period", { period: "quarter" }, DATES, DATES],
    ["the team of the link and not the direct choice of the stored team", { scope: BOB, direct: true }, { scope: ANN }, { scope: ANN }],
    ["the stored team when the link has only a period", { scope: BOB, direct: true, period: "week" }, { period: "year" }, { scope: BOB, direct: true, period: "year" }],
  ])("gives %s", (_case, stored, link, expected) => {
    expect(searchOverStored(stored, link)).toStrictEqual(expected);
  });
});
