// @vitest-environment jsdom
vi.mock("@tanstack/react-router", async () => {
  const { portalRouterMock, portalRouter, matchesFor } = await import("@/test/portal-router");
  const { defaultStringifySearch } =
    await vi.importActual<typeof import("@tanstack/react-router")>("@tanstack/react-router");
  return {
    ...portalRouterMock(),
    defaultStringifySearch,
    redirect: (options: unknown) => ({ redirect: options }),
    createFileRoute: () => (options: Record<string, unknown>) => ({
      ...options,
      useParams: () => matchesFor(portalRouter.pathname)[0]?.params ?? {},
    }),
  };
});
vi.mock("@/components/portal/overview-view", () => ({
  OverviewView: (props: object) => <output>{JSON.stringify(["overview", props])}</output>,
}));
vi.mock("@/components/portal/direction-view", () => ({
  DirectionView: (props: object) => <output>{JSON.stringify(["directions", props])}</output>,
}));
vi.mock("@/components/portal/ai-cost-view", () => ({
  AiCostView: (props: object) => <output>{JSON.stringify(["aicost", props])}</output>,
}));
vi.mock("@/components/portal/person-view", () => ({
  PersonView: (props: object) => <output>{JSON.stringify(["person", props])}</output>,
}));
vi.mock("@/components/portal/people-view", () => ({
  PeopleView: (props: object) => <output>{JSON.stringify(["people", props])}</output>,
}));
vi.mock("@/components/portal/team-page", () => ({
  TeamPage: (props: object) => <output>{JSON.stringify(["people", props])}</output>,
}));
vi.mock("@/components/portal/reports-view", () => ({
  ReportsView: (props: object) => <output>{JSON.stringify(["reports", props])}</output>,
}));
vi.mock("@/components/portal/manage-view", () => ({
  ManageView: (props: object) => <output>{JSON.stringify(["manage", props])}</output>,
}));
vi.mock("@/components/portal/work-profiles-page", () => ({
  WorkProfilesPage: () => <output>{JSON.stringify(["people", { item: "scoring" }])}</output>,
}));
vi.mock("@/components/portal/work-profile-page", () => ({
  WorkProfilePage: (props: object) => <output>{JSON.stringify(["people", props])}</output>,
}));
vi.mock("@/components/custom/dashboards-index", () => ({
  DashboardsIndex: () => <output>{JSON.stringify(["custom", { folder: true }])}</output>,
}));

import { act, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import { portalRouter } from "@/test/portal-router";

const sources = import.meta.glob("./*.tsx", {
  query: "?raw",
  import: "default",
  eager: true,
}) as Record<string, string>;

const routeSources = Object.entries(sources).filter(
  ([path]) => !path.includes(".test.") && !path.endsWith("__root.tsx"),
);

const routes = import.meta.glob(
  ["./_shell.{home,explore,people,reports,manage,dashboards}.*.tsx", "!./*.test.tsx"],
  { import: "Route", eager: true },
) as Record<
  string,
  { component?: () => React.ReactNode }
>;

function paintedByItsLayout(path: string): boolean {
  return routeSources.some(
    ([layout, source]) =>
      path.startsWith(layout.replace(/tsx$/, "")) &&
      source.includes("component:") &&
      !source.includes("Outlet"),
  );
}

describe("every route", () => {
  it.each(routeSources)("%s paints something or sends the reader on", (path, source) => {
    expect(
      source.includes("component:") || source.includes("redirect(") || paintedByItsLayout(path),
    ).toBe(true);
  });
});

const PERSON = "aaaaaaaa-1111-4111-8111-111111111111";

describe.each([
  ["/home", "./_shell.home.index.tsx", ["overview", { item: "at-a-glance" }]],
  ["/home/attention", "./_shell.home.$view.tsx", ["overview", { item: "attention" }]],
  ["/home/directions", "./_shell.home.$view.tsx", ["overview", { item: "by-direction" }]],
  ["/explore", "./_shell.explore.index.tsx", ["directions", { dir: "", lens: "" }]],
  [
    "/explore/dev/git-output",
    "./_shell.explore.$dir.$lens.index.tsx",
    ["directions", { dir: "dev", lens: "Git output" }],
  ],
  ["/explore/ai", "./_shell.explore.ai.index.tsx", ["aicost", { item: "overview" }]],
  ["/explore/ai/seats", "./_shell.explore.ai.$view.tsx", ["aicost", { item: "idle-seats" }]],
  [`/people/${PERSON}`, "./_shell.people.$person.index.tsx", ["person", { person: PERSON, section: null }]],
  [
    `/people/${PERSON}/git-output`,
    "./_shell.people.$person.$section.tsx",
    ["person", { person: PERSON, section: "git_output" }],
  ],
  [`/people/${PERSON}/team`, "./_shell.people.$person.team.index.tsx", ["people", { person: PERSON, item: "roster" }]],
  [
    `/people/${PERSON}/team/roster`,
    "./_shell.people.$person.team.$view.tsx",
    ["people", { person: PERSON, item: "employees" }],
  ],
  [
    `/people/${PERSON}/team/metrics`,
    "./_shell.people.$person.team.$view.tsx",
    ["people", { person: PERSON, item: "metrics" }],
  ],
  ["/reports/builder", "./_shell.reports.$view.tsx", ["reports", { item: "report-builder" }]],
  ["/manage/news", "./_shell.manage.$surface.tsx", ["manage", { item: "whats-new" }]],
  ["/manage/identities", "./_shell.manage.identities.tsx", ["manage", { item: "identities", mode: "review" }]],
  [
    "/manage/identities/find",
    "./_shell.manage.identities.tsx",
    ["manage", { item: "identities", mode: "find" }],
  ],
  ["/people/work-profiles", "./_shell.people.work-profiles.tsx", ["people", { item: "scoring" }]],
  [
    `/people/${PERSON}/work-profile`,
    "./_shell.people.$person.work-profile.tsx",
    ["people", { person: PERSON }],
  ],
  [
    `/people/${PERSON}/team/over-time`,
    "./_shell.people.$person.team.$view.tsx",
    ["people", { person: PERSON, item: "over-time" }],
  ],
  ["/people/team", "./_shell.people.team.index.tsx", ["people", { item: "roster" }]],
  ["/people/team/roster", "./_shell.people.team.$view.tsx", ["people", { item: "employees" }]],
  ["/people/team/metrics", "./_shell.people.team.$view.tsx", ["people", { item: "metrics" }]],
  [
    "/explore/dev/repositories/acme/web.api",
    "./_shell.explore.$dir.$lens.$.tsx",
    ["directions", { dir: "dev", lens: "Repositories" }],
  ],
  [
    "/manage/identities/accounts/github:1:dev",
    "./_shell.manage.identities.tsx",
    ["manage", { item: "identities", mode: "find" }],
  ],
  [
    `/manage/identities/people/${PERSON}`,
    "./_shell.manage.identities.tsx",
    ["manage", { item: "identities", mode: "find" }],
  ],
  [
    "/manage/identities/review/github:1:dev",
    "./_shell.manage.identities.tsx",
    ["manage", { item: "identities", mode: "review" }],
  ],
  ["/dashboards/folders/f1", "./_shell.dashboards.folders.$folder.tsx", ["custom", { folder: true }]],
])("%s", (path, file, expected) => {
  it("renders the page its path names", () => {
    act(() => portalRouter.reset(path));
    const Page = routes[file]?.component;
    if (!Page) throw new Error(`${file} paints nothing`);

    render(<Page />);

    expect(JSON.parse(screen.getByRole("status").textContent ?? "null"), path).toEqual(expected);
  });
});

describe("an identities scope in the path", () => {
  const route = routes["./_shell.manage.identities.$mode.tsx"] as {
    beforeLoad: (context: {
      params: { mode: string };
      search: object;
      location: { pathname: string };
    }) => void;
  };
  const search = { acct: "github:1:dev-1" };
  const redirectOf = (mode: string, nextSearch: object = search) => {
    try {
      route.beforeLoad({
        params: { mode },
        search: nextSearch,
        location: { pathname: `/manage/identities/${mode}` },
      });
    } catch (thrown) {
      return (thrown as { redirect: unknown }).redirect;
    }
    return null;
  };

  it("opens the find scope where it stands", () => {
    expect(redirectOf("find", {})).toBeNull();
  });

  it("sends an old find link with an account key to the account path", () => {
    expect(redirectOf("find")).toEqual({
      href: "/manage/identities/accounts/github%3A1%3Adev-1",
      replace: true,
    });
  });

  it.each(["review", "queue", "nope"])("sends %s to the review list and keeps the search", (mode) => {
    expect(redirectOf(mode)).toEqual({ to: "/manage/identities", search, replace: true });
  });

  it.each(["accounts", "people", "person"])("sends the old %s path to find and keeps the search", (mode) => {
    expect(redirectOf(mode)).toEqual({
      to: "/manage/identities/$mode",
      params: { mode: "find" },
      search,
      replace: true,
    });
  });
});
