import { screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import type { PeopleListItem, VisibilityPolicy } from "@/api/identity-client";
import { accountKey } from "@/lib/identities/account-key";
import { encodePathValue } from "@/lib/portal/path-value";

import { ANN, BOB, DEV, FOLDER, rosterOf, ZOE } from "./fixtures";
import {
  installPortalPages,
  loadedPage,
  NO_ACCESS,
  renderAt,
  signedInAs,
  signedInWithNoReports,
  waitForPath,
} from "./harness";

vi.mock("@/api/custom-client", async (importOriginal) =>
  (await import("./api-mocks")).customClientMock(importOriginal),
);
vi.mock("@/api/identity-client");
vi.mock("@/api/metric-definitions-client");
vi.mock("@/api/metric-results-client");
vi.mock("@/api/personal-metrics-client");
vi.mock("@/api/scoring-client");

installPortalPages();

const ACCOUNT = accountKey({ source: "github", source_id: "host", account_id: "acme/web" });

interface OldLink {
  name: string;
  from: string;
  to: string;
  search: Record<string, unknown>;
  reader?: string;
  admin?: boolean;
  policy?: VisibilityPolicy;
  roster?: PeopleListItem[];
}

const MOVED_LINKS: OldLink[] = [
  {
    name: "the Work profiles list",
    from: `/people/${ANN}/team/score?scope=${ANN}&period=quarter`,
    to: "/people/work-profiles",
    search: {},
  },
  {
    name: "one Work profile",
    from: `/people/${ANN}/team/score?scope=${ANN}&focus=${DEV}`,
    to: `/people/${DEV}/work-profile`,
    search: {},
  },
  {
    name: "Metrics view of a team in scope",
    from: `/people/${ANN}/team/metrics?scope=${BOB}&period=week&direct=true`,
    to: `/people/${BOB}/team/metrics`,
    search: { period: "week" },
  },
  {
    name: "My team of a team in scope",
    from: `/people/${ANN}/team?scope=${BOB}&period=week&direct=true`,
    to: `/people/${BOB}/team`,
    search: { period: "week", direct: true },
  },
  {
    name: "Team over time with a different team in scope",
    from: `/people/${ANN}/team/metrics?scope=${DEV}&team=${BOB}&weeks=2`,
    to: `/people/${BOB}/team/over-time`,
    search: { weeks: 2 },
  },
  {
    name: "Team over time",
    from: `/people/${ANN}/team/metrics?scope=${ANN}&team=${BOB}&weeks=2&change=2026-10-15&direct=true`,
    to: `/people/${BOB}/team/over-time`,
    search: { weeks: 2, change: "2026-10-15" },
  },
  {
    name: "flat My team",
    from: `/people/${ANN}/team?scope=${ANN}&period=quarter&direct=true`,
    to: "/people/team",
    search: { period: "quarter", direct: true },
    policy: "flat",
  },
  {
    name: "flat Roster",
    from: `/people/${ANN}/team/roster?scope=${ANN}&period=quarter`,
    to: "/people/team/roster",
    search: { period: "quarter" },
    policy: "flat",
  },
  {
    name: "flat Roster, reader with no reports",
    from: `/people/${DEV}/team/roster?scope=${DEV}`,
    to: "/people/team/roster",
    search: {},
    reader: DEV,
    policy: "flat",
    roster: rosterOf(DEV, ANN),
  },
  {
    name: "flat Roster with a search text of digits",
    from: `/people/${ANN}/team/roster?scope=${ANN}&q=%222024%22`,
    to: "/people/team/roster",
    search: { q: "2024" },
    policy: "flat",
  },
  {
    name: "flat Metrics view",
    from: `/people/${ANN}/team/metrics?scope=${ANN}&metrics=git.default_branch_prs_merged&direct=true`,
    to: "/people/team/metrics",
    search: { metrics: "git.default_branch_prs_merged" },
    policy: "flat",
  },
  {
    name: "one repository",
    from: "/explore/dev/repositories?repo=acme/web.api&period=quarter",
    to: "/explore/dev/repositories/acme/web.api",
    search: { period: "quarter" },
  },
  {
    name: "one identity account",
    from: `/manage/identities/find?acct=${encodeURIComponent(ACCOUNT)}&find=dev`,
    to: `/manage/identities/accounts/${encodePathValue(ACCOUNT)}`,
    search: { find: "dev" },
    admin: true,
  },
  {
    name: "one identity person",
    from: `/manage/identities/find?person=${DEV}`,
    to: `/manage/identities/people/${DEV}`,
    search: {},
    admin: true,
  },
  ...["person", "people"].map((alias) => ({
    name: `one identity person from the old ${alias} list`,
    from: `/manage/identities/${alias}?person=${DEV}`,
    to: `/manage/identities/people/${DEV}`,
    search: {},
    admin: true,
  })),
  {
    name: "one identity account from the old accounts list",
    from: `/manage/identities/accounts?acct=${encodeURIComponent(ACCOUNT)}`,
    to: `/manage/identities/accounts/${encodePathValue(ACCOUNT)}`,
    search: {},
    admin: true,
  },
  ...["review", "queue"].map((alias) => ({
    name: `one row of the identity queue from the old ${alias} list`,
    from: `/manage/identities/${alias}?acct=${encodeURIComponent(ACCOUNT)}`,
    to: `/manage/identities/review/${encodePathValue(ACCOUNT)}`,
    search: {},
    admin: true,
  })),
  {
    name: "one row of the identity queue",
    from: `/manage/identities?acct=${encodeURIComponent(ACCOUNT)}&kind=no_match`,
    to: `/manage/identities/review/${encodePathValue(ACCOUNT)}`,
    search: { kind: "no_match" },
    admin: true,
  },
  {
    name: "one dashboard folder",
    from: `/dashboards?folder=${FOLDER}`,
    to: `/dashboards/folders/${FOLDER}`,
    search: {},
  },
  {
    name: "identity accounts with no key",
    from: "/manage/identities/accounts",
    to: "/manage/identities/find",
    search: {},
    admin: true,
  },
  {
    name: "identity people with no key",
    from: "/manage/identities/people",
    to: "/manage/identities/find",
    search: {},
    admin: true,
  },
  {
    name: "the identity queue with no key",
    from: "/manage/identities/review",
    to: "/manage/identities",
    search: {},
    admin: true,
  },
];

const LINKS_ON_THE_SAME_PATH: OldLink[] = [
  {
    name: "My team",
    from: `/people/${ANN}/team?scope=${ANN}&period=quarter&direct=true`,
    to: `/people/${ANN}/team`,
    search: { period: "quarter", direct: true },
  },
  {
    name: "Roster",
    from: `/people/${ANN}/team/roster?scope=${ANN}&period=month`,
    to: `/people/${ANN}/team/roster`,
    search: { period: "month" },
  },
  {
    name: "Metrics view",
    from: `/people/${ANN}/team/metrics?scope=${ANN}&metrics=git.default_branch_prs_merged`,
    to: `/people/${ANN}/team/metrics`,
    search: { metrics: "git.default_branch_prs_merged" },
  },
];

async function expectOneEntryAtTarget({ from, to, search, reader = ANN, ...access }: OldLink) {
  signedInAs(reader, access);
  const { router, history } = renderAt(from);

  await waitForPath(router, to);
  expect({ ...router.state.location.search }).toStrictEqual(search);
  expect(history.length).toBe(1);
}

describe("old links", () => {
  it("shows the team in scope and not the team in the path", async () => {
    signedInAs(ANN);
    renderAt(`/people/${ANN}/team/metrics?scope=${BOB}&period=week`);

    const metrics = await loadedPage("page-people-metrics");
    expect(await metrics.findByRole("button", { name: "Bob Lead" })).toBeInTheDocument();
    expect(metrics.getByRole("button", { name: "Dev Report" })).toBeInTheDocument();
    expect(metrics.queryByRole("button", { name: "Ann Lead" })).not.toBeInTheDocument();
  });

  it("shows the no-access page for a team in scope that the reader cannot see", async () => {
    signedInAs(ANN);
    const { router } = renderAt(`/people/${ANN}/team/metrics?scope=${ZOE}`);

    expect(await screen.findByText(NO_ACCESS)).toBeInTheDocument();
    expect(router.state.location.pathname).toBe(`/people/${ZOE}/team/metrics`);
  });

  it.each(MOVED_LINKS)(
    "opens the new path of $name and replaces the history entry",
    expectOneEntryAtTarget,
  );

  it.each(LINKS_ON_THE_SAME_PATH)("keeps $name on its path and drops scope", expectOneEntryAtTarget);

  it("opens the own profile of a reader with no reports from the old Work profiles list", async () => {
    signedInWithNoReports(DEV);
    const { router } = renderAt(`/people/${DEV}/team/score?scope=${DEV}`);

    await waitForPath(router, `/people/${DEV}/work-profile`);
  });
});
