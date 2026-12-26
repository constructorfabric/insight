import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import {
  RouterProvider,
  createMemoryHistory,
  createRouter,
} from "@tanstack/react-router";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import "@/i18n";
import { authStore } from "@/auth/auth-store";
import { makeSession } from "@/test/session";
import { routeTree } from "@/routeTree.gen";
import * as identityClient from "@/api/identity-client";
import type { PeopleListItem } from "@/api/identity-client";
import * as metricResults from "@/api/metric-results-client";
import * as metricDefinitions from "@/api/metric-definitions-client";
import * as personalMetrics from "@/api/personal-metrics-client";
import * as scoringClient from "@/api/scoring-client";
import * as customClient from "@/api/custom-client";
import type { ScoreDetail, ScoreList } from "@/api/scoring-client";
import { directionMetricKeys } from "@/lib/portal/lens-configs";
import type { MetricResultsRequest } from "@/api/metric-results-client";
import { readStoredChoices, rememberChoice } from "@/lib/portal/portal-choices";
import { ADMIN_ROLE_ID } from "@/queries/identity-me";
import { accountKey } from "@/lib/identities/account-key";
import { encodePathValue } from "@/lib/portal/path-value";

vi.mock("@/api/identity-client");
vi.mock("@/api/scoring-client");
vi.mock("@/api/custom-client");
vi.mock("@/api/metric-results-client");
vi.mock("@/api/metric-definitions-client", () => ({
  listMetricDefinitions: vi.fn(async () => ({ metrics: [] })),
}));
vi.mock("@/api/personal-metrics-client", () => ({
  fetchPersonalMetrics: vi.fn(async () => []),
  fetchPersonalValues: vi.fn(async () => ({ values: [] })),
}));

const ANN = "aaaaaaaa-1111-4111-8111-111111111111";
const BOB = "bbbbbbbb-2222-4222-8222-222222222222";
const DEV = "cccccccc-3333-4333-8333-333333333333";
const ZOE = "dddddddd-4444-4444-8444-444444444444";
const MISSING = "eeeeeeee-5555-4555-8555-555555555555";

function person(id: string, name: string, manager: string | null): PeopleListItem {
  return {
    person_id: id,
    display_name: name,
    first_name: name.split(" ")[0] ?? name,
    last_name: name.split(" ")[1] ?? null,
    username: name.toLowerCase().replace(" ", "."),
    email: `${name.toLowerCase().replace(" ", ".")}@example.com`,
    attributes: {},
    manager_person_id: manager,
    manager_name: manager === ANN ? "Ann Lead" : manager === BOB ? "Bob Lead" : null,
  };
}

const ANN_ROSTER = [
  person(ANN, "Ann Lead", null),
  person(BOB, "Bob Lead", ANN),
  person(DEV, "Dev Report", BOB),
];

function signedInAs(
  personId: string,
  roster: PeopleListItem[] = ANN_ROSTER,
  admin = false,
  policy: "org_chart" | "flat" = "org_chart",
) {
  vi.mocked(identityClient.getMe).mockResolvedValue({
    person_id: personId,
    insight_tenant_id: "00000000-0000-4000-8000-0000000000ff",
    roles: admin ? [{ role_id: ADMIN_ROLE_ID, name: "admin" }] : [],
    visibility_policy: policy,
  });
  vi.mocked(identityClient.listPeople).mockResolvedValue({ items: roster, next_cursor: null });
  vi.mocked(identityClient.getPerson).mockImplementation(async (id: string) => {
    const found = roster.find((entry) => entry.person_id === id);
    return {
      person_id: found?.person_id ?? id,
      email: found?.email ?? "reader@example.com",
      display_name: found?.display_name ?? id,
      first_name: found?.first_name ?? undefined,
      last_name: found?.last_name ?? undefined,
      username: found?.username ?? undefined,
      status: "active",
      supervisor_name: found?.manager_name,
      subordinates: [],
    };
  });
  authStore.setAuthenticated(
    makeSession({
      personId,
      email: "reader@example.com",
      roles: admin ? ["admin"] : ["user"],
    }),
  );
}

function scoreList(): ScoreList {
  return {
    run_id: "run-1",
    from: "2026-09-11",
    to: "2026-12-10",
    compare_from: null,
    compare_to: null,
    formula_version: "1.0",
    show_ranks: true,
    has_reports: true,
    scored: 1,
    median: 50,
    roles: [{ id: "00000000-0000-4000-8000-0000000000a1", name: "Engineer" }],
    role: null,
    pillars: [],
    people: [
      {
        person_id: DEV,
        name: "Dev Report",
        scored: true,
        score: 50,
        band: "Solid",
        rank: 1,
        delta: 0,
        main_role: null,
        is_additional: false,
        pillars: [],
      },
    ],
  };
}

function scoreDetail(): ScoreDetail {
  return {
    run_id: "run-1",
    from: "2026-09-11",
    to: "2026-12-10",
    compare_from: null,
    compare_to: null,
    formula_version: "1.0",
    show_ranks: true,
    has_reports: true,
    winsor_low: 1,
    winsor_high: 99,
    scored: 1,
    median: 50,
    bands: [],
    roles: [],
    role: null,
    main_role: null,
    additional_roles: [],
    is_additional: false,
    person: {
      person_id: DEV,
      name: "Dev Report",
      scored: true,
      score: 50,
      band: "Solid",
      rank: 1,
      main_role: null,
      is_additional: false,
      pillars: [],
      change: null,
    },
  };
}

function renderAt(path: string) {
  const history = createMemoryHistory({ initialEntries: [path] });
  const router = createRouter({ routeTree, history });
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  const view = render(
    <QueryClientProvider client={queryClient}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  );
  return { ...view, router, history };
}

beforeEach(() => {
  vi.resetAllMocks();
  window.localStorage.clear();
  window.sessionStorage.clear();
  const keys = directionMetricKeys("dev");
  vi.mocked(metricDefinitions.listMetricDefinitions).mockResolvedValue({
    metrics: keys.map((metric_key) => ({
      metric_key,
      entity_type: "person",
      label: metric_key,
      short_label: null,
      description: null,
      explanation: null,
      unit: null,
      format: "integer",
      direction: "higher_is_better",
      dimensions: ["repository"],
      is_enabled: true,
      schema_status: "ok",
      schema_error_code: null,
      first_observed_date: "2026-01-01",
      last_observed_date: "2026-12-01",
    })),
  });
  vi.mocked(metricResults.queryMetricResults).mockImplementation(async (body: MetricResultsRequest) => ({
    metrics: body.metrics.map((metric) => ({
      metric_key: metric.metric_key,
      label: metric.metric_key,
      unit: null,
      format: "integer" as const,
      direction: "higher_is_better" as const,
      computation: "sum" as const,
      views: [
        {
          view: "period" as const,
          values: (body.entity.type === "person" ? body.entity.ids : []).map((entity_id) => ({
            entity_id,
            value: 4,
          })),
        },
      ],
    })),
  }));
  vi.mocked(personalMetrics.fetchPersonalMetrics).mockResolvedValue([]);
  vi.mocked(personalMetrics.fetchPersonalValues).mockResolvedValue({ values: [] } as never);
  vi.mocked(scoringClient.fetchScoreList).mockResolvedValue(scoreList());
  vi.mocked(scoringClient.fetchScoreDetail).mockResolvedValue(scoreDetail());
  vi.mocked(customClient.fetchFolders).mockResolvedValue({
    folders: [{ id: "f1", name: "Platform", access: "viewer", owner_person_id: null }],
  } as never);
  vi.mocked(customClient.fetchDashboards).mockResolvedValue({ items: [], total: 0 } as never);
  vi.stubGlobal(
    "matchMedia",
    (query: string) =>
      ({
        matches: false,
        media: query,
        onchange: null,
        addEventListener: () => {},
        removeEventListener: () => {},
        addListener: () => {},
        removeListener: () => {},
        dispatchEvent: () => false,
      }) as unknown as MediaQueryList,
  );
});

afterEach(async () => {
  authStore.reset();
  vi.unstubAllGlobals();
  await Promise.resolve();
});

describe("review fixes", () => {
  it("opens Explore when scope comes before period", async () => {
    signedInAs(ANN);
    const { router } = renderAt(`/explore/dev/git-output?scope=${BOB}&period=quarter`);

    expect(await screen.findByRole("heading", { name: "Development · Git output" })).toBeInTheDocument();
    expect(router.state.location.pathname).toBe("/explore/dev/git-output");
    expect(router.state.location.search).toMatchObject({ scope: BOB, period: "quarter" });
  });

  it("opens Metrics view when metrics comes before period", async () => {
    signedInAs(ANN);
    const { router } = renderAt(`/people/${ANN}/team/metrics?metrics=git.default_branch_prs_merged&period=quarter`);

    expect(await screen.findByRole("heading", { name: "Metrics view" })).toBeInTheDocument();
    expect(router.state.location.search).toMatchObject({ metrics: "git.default_branch_prs_merged", period: "quarter" });
  });

  it("does not overwrite the stored team when a shared team link opens", async () => {
    rememberChoice(ANN, "team", ANN);
    signedInAs(ANN);
    renderAt(`/people/${BOB}/team`);

    expect(await screen.findByTestId("lens-rail")).toBeInTheDocument();
    expect(readStoredChoices(ANN).team).toBe(ANN);
  });

  it("stores Bob when Ann picks Bob in the org tree, then Explore uses that team", async () => {
    signedInAs(ANN);
    const user = userEvent.setup();
    const { router } = renderAt(`/people/${ANN}/team`);

    await user.click(await screen.findByRole("button", { name: "People" }));
    const pane = await screen.findByRole("navigation", { name: "Section navigation" });
    await user.click(within(pane).getByRole("link", { name: "Bob Lead" }));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe(`/people/${BOB}/team`);
    });
    expect(readStoredChoices(ANN).team).toBe(BOB);

    await user.click(screen.getByRole("button", { name: "Explore" }));
    await waitFor(() => {
      expect(router.state.location.pathname.startsWith("/explore")).toBe(true);
    });
    expect(router.state.location.search).toMatchObject({ scope: BOB });
  });

  it("shows the same no-access page for a missing person and for Zoe, with no metric request", async () => {
    signedInAs(ANN);
    const missing = renderAt(`/people/${MISSING}`);
    const missingText = (await screen.findByText("You cannot open this page.")).textContent;
    missing.unmount();

    renderAt(`/people/${ZOE}`);
    expect((await screen.findByText("You cannot open this page.")).textContent).toBe(missingText);
    expect(metricResults.queryMetricResults).not.toHaveBeenCalled();
    expect(identityClient.getPerson).not.toHaveBeenCalledWith(ZOE, expect.anything());
  });

  it("shows the no-access page for a malformed person id", async () => {
    signedInAs(ANN);
    const { router } = renderAt("/people/not-a-person");

    expect(await screen.findByText("You cannot open this page.")).toBeInTheDocument();
    expect(router.state.location.pathname).toBe("/people/not-a-person");
  });

  it("keeps metrics and period after the Scoped chip closes", async () => {
    signedInAs(ANN);
    const { router } = renderAt(
      `/people/${BOB}/team/metrics?metrics=git.default_branch_prs_merged&period=quarter`,
    );

    await userEvent.click(await screen.findByRole("button", { name: /Clear scope/ }));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe(`/people/${ANN}/team/metrics`);
    });
    expect(router.state.location.search).toMatchObject({
      metrics: "git.default_branch_prs_merged",
      period: "quarter",
    });
  });

  it("opens the own team on Explore when the stored team is not visible", async () => {
    rememberChoice(ANN, "team", ZOE);
    signedInAs(ANN);
    const user = userEvent.setup();
    const { router } = renderAt("/home");

    expect(await screen.findByTestId("lens-rail")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Explore" }));
    await waitFor(() => {
      expect(router.state.location.pathname.startsWith("/explore")).toBe(true);
    });
    expect(router.state.location.search).not.toHaveProperty("scope");
  });

  it("ignores a stored role that is not valid when the menu opens Work profiles", async () => {
    rememberChoice(ANN, "role", "not-a-role", "work-profiles");
    signedInAs(ANN);
    const user = userEvent.setup();
    const { router } = renderAt("/home");

    await user.click(await screen.findByRole("button", { name: "People" }));
    await user.click(await screen.findByText("Work profiles"));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/people/work-profiles");
    });
    expect(router.state.location.search).not.toHaveProperty("role");
  });

  it("ignores a stored metric that is not valid when the menu opens Metrics view", async () => {
    rememberChoice(ANN, "metrics", "not-a-metric", "metrics");
    signedInAs(ANN);
    const user = userEvent.setup();
    const { router } = renderAt("/home");

    await user.click(await screen.findByRole("button", { name: "People" }));
    await user.click(await screen.findByText("Metrics view"));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe(`/people/${ANN}/team/metrics`);
    });
    expect(router.state.location.search).not.toHaveProperty("metrics");
  });
});

describe("legacy links open the target with one history entry", () => {
  const ACCOUNT = { source: "github", source_id: "host", account_id: "acme/web" };

  it.each([
    {
      name: "Work profile list",
      from: `/people/${ANN}/team/score?scope=${ANN}&period=quarter`,
      to: "/people/work-profiles",
      search: {},
      admin: false,
      flat: false,
    },
    {
      name: "one Work profile",
      from: `/people/${ANN}/team/score?scope=${ANN}&focus=${DEV}`,
      to: `/people/${DEV}/work-profile`,
      search: {},
      admin: false,
      flat: false,
    },
    {
      name: "Team over time",
      from: `/people/${ANN}/team/metrics?scope=${ANN}&team=${BOB}&weeks=2&change=2026-10-15&direct=true`,
      to: `/people/${BOB}/team/over-time`,
      search: { weeks: 2, change: "2026-10-15", direct: true },
      admin: false,
      flat: false,
    },
    {
      name: "flat My team",
      from: `/people/${ANN}/team?scope=${ANN}&period=quarter&direct=true`,
      to: "/people/team",
      search: { period: "quarter", direct: true },
      admin: false,
      flat: true,
    },
    {
      name: "flat Roster",
      from: `/people/${ANN}/team/roster?scope=${ANN}&period=quarter`,
      to: "/people/team/roster",
      search: { period: "quarter" },
      admin: false,
      flat: true,
    },
    {
      name: "flat Metrics",
      from: `/people/${ANN}/team/metrics?scope=${ANN}&metrics=git.default_branch_prs_merged&direct=true`,
      to: "/people/team/metrics",
      search: { metrics: "git.default_branch_prs_merged", direct: true },
      admin: false,
      flat: true,
    },
    {
      name: "one repository",
      from: "/explore/dev/repositories?repo=acme/web.api&period=quarter",
      to: "/explore/dev/repositories/acme/web.api",
      search: { period: "quarter" },
      admin: false,
      flat: false,
    },
    {
      name: "one identity account",
      from: `/manage/identities/find?acct=${encodeURIComponent(accountKey(ACCOUNT))}&find=dev`,
      to: `/manage/identities/accounts/${encodePathValue(accountKey(ACCOUNT))}`,
      search: { find: "dev" },
      admin: true,
      flat: false,
    },
    {
      name: "one identity person",
      from: `/manage/identities/find?person=${DEV}`,
      to: `/manage/identities/people/${DEV}`,
      search: {},
      admin: true,
      flat: false,
    },
    {
      name: "one identity review row",
      from: `/manage/identities?acct=${encodeURIComponent(accountKey(ACCOUNT))}&kind=no_match`,
      to: `/manage/identities/review/${encodePathValue(accountKey(ACCOUNT))}`,
      search: { kind: "no_match" },
      admin: true,
      flat: false,
    },
    {
      name: "one dashboard folder",
      from: "/dashboards?folder=f1",
      to: "/dashboards/folders/f1",
      search: {},
      admin: false,
      flat: false,
    },
    {
      name: "identities accounts with no key",
      from: "/manage/identities/accounts",
      to: "/manage/identities/find",
      search: {},
      admin: true,
      flat: false,
    },
    {
      name: "identities people with no key",
      from: "/manage/identities/people",
      to: "/manage/identities/find",
      search: {},
      admin: true,
      flat: false,
    },
    {
      name: "identities review with no key",
      from: "/manage/identities/review",
      to: "/manage/identities",
      search: {},
      admin: true,
      flat: false,
    },
  ])("sends $name to the target", async ({ from, to, search, admin, flat }) => {
    signedInAs(ANN, ANN_ROSTER, admin, flat ? "flat" : "org_chart");
    const { router, history } = renderAt(from);

    await waitFor(() => {
      expect(router.state.location.pathname).toBe(to);
    });
    expect(router.state.location.search).toMatchObject(search);
    for (const key of ["repo", "acct", "person", "folder", "focus", "team"]) {
      expect(router.state.location.search).not.toHaveProperty(key);
    }
    expect(history.length).toBe(1);
    await waitFor(() => {
      expect(router.state.status).toBe("idle");
    });
  });

  it.each([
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
  ])("keeps $name on its path and drops scope", async ({ from, to, search }) => {
    signedInAs(ANN);
    const { router, history } = renderAt(from);

    await waitFor(() => {
      expect(router.state.location.pathname).toBe(to);
    });
    expect(router.state.location.search).toMatchObject(search);
    expect(router.state.location.search).not.toHaveProperty("scope");
    expect(history.length).toBe(1);
    await waitFor(() => {
      expect(router.state.status).toBe("idle");
    });
  });
});
