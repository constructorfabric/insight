import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import {
  RouterProvider,
  createMemoryHistory,
  createRouter,
} from "@tanstack/react-router";
import { render, screen, waitFor } from "@testing-library/react";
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
import type { ScoreDetail, ScoreList } from "@/api/scoring-client";
import { directionMetricKeys } from "@/lib/portal/lens-configs";
import type { MetricResultsRequest } from "@/api/metric-results-client";
import { readStoredChoices, rememberChoice } from "@/lib/portal/portal-choices";
import { PATH_PARAMS_ALLOWED_CHARACTERS, encodePathValue } from "@/lib/portal/path-value";
import { accountKey } from "@/lib/identities/account-key";
import { ADMIN_ROLE_ID } from "@/queries/identity-me";

vi.mock("@/api/identity-client");
vi.mock("@/api/scoring-client");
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
const ENGINEER = "00000000-0000-4000-8000-0000000000a1";
const UNMATCHED = "00000000-0000-4000-8000-0000000000ff";
const ACCOUNT = { source: "github", source_id: "host", account_id: "missing-acct" };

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

function signedInAs(personId: string, admin = false) {
  vi.mocked(identityClient.getMe).mockResolvedValue({
    person_id: personId,
    insight_tenant_id: "00000000-0000-4000-8000-0000000000ff",
    roles: admin ? [{ role_id: ADMIN_ROLE_ID, name: "admin" }] : [],
    visibility_policy: "org_chart",
  });
  vi.mocked(identityClient.listPeople).mockResolvedValue({ items: ANN_ROSTER, next_cursor: null });
  vi.mocked(identityClient.getPerson).mockImplementation(async (id: string) => {
    const found = ANN_ROSTER.find((entry) => entry.person_id === id) ?? ANN_ROSTER[0]!;
    return {
      person_id: found.person_id,
      email: found.email ?? "reader@example.com",
      display_name: found.display_name ?? found.person_id,
      first_name: found.first_name ?? undefined,
      last_name: found.last_name ?? undefined,
      username: found.username ?? undefined,
      status: "active",
      supervisor_name: found.manager_name,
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

function scoreList(role: string | undefined, people: ScoreList["people"]): ScoreList {
  return {
    run_id: "run-1",
    from: "2026-09-11",
    to: "2026-12-10",
    compare_from: null,
    compare_to: null,
    formula_version: "1.0",
    show_ranks: true,
    has_reports: true,
    scored: people.length,
    median: 50,
    roles: [
      { id: ENGINEER, name: "Engineer" },
      { id: "00000000-0000-4000-8000-0000000000a2", name: "Manager" },
    ],
    role: role === ENGINEER ? { id: ENGINEER, name: "Engineer" } : null,
    pillars: [],
    people,
  };
}

const DEV_ROW: ScoreList["people"][number] = {
  person_id: DEV,
  name: "Dev Report",
  scored: true,
  score: 50,
  band: "Solid",
  rank: 1,
  delta: 0,
  main_role: { id: ENGINEER, name: "Engineer" },
  is_additional: false,
  pillars: [],
};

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
  const router = createRouter({
    routeTree,
    history,
    pathParamsAllowedCharacters: PATH_PARAMS_ALLOWED_CHARACTERS,
  });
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
  vi.mocked(scoringClient.fetchScoreList).mockImplementation(async (role) => {
    if (role === UNMATCHED) return scoreList(role, []);
    if (role === ENGINEER) return scoreList(role, [DEV_ROW]);
    return scoreList(role, [
      DEV_ROW,
      {
        person_id: BOB,
        name: "Bob Lead",
        scored: true,
        score: 40,
        band: "Solid",
        rank: 2,
        delta: 0,
        main_role: { id: "00000000-0000-4000-8000-0000000000a2", name: "Manager" },
        is_additional: false,
        pillars: [],
      },
    ]);
  });
  vi.mocked(scoringClient.fetchScoreDetail).mockResolvedValue(scoreDetail());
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

afterEach(() => {
  authStore.reset();
  vi.unstubAllGlobals();
});

describe("round 2 review fixes", () => {
  it("opens My team on the stored team from the Work profiles list", async () => {
    rememberChoice(ANN, "team", BOB);
    signedInAs(ANN);
    const user = userEvent.setup();
    const { router } = renderAt("/people/work-profiles");

    expect(await screen.findByText("Dev Report")).toBeInTheDocument();
    await user.click(screen.getByText("My team"));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe(`/people/${BOB}/team`);
    });
  });

  it("opens My team on the stored team from a Work profile detail", async () => {
    rememberChoice(ANN, "team", BOB);
    signedInAs(ANN);
    const user = userEvent.setup();
    const { router } = renderAt(`/people/${DEV}/work-profile`);

    expect(await screen.findByText("My team")).toBeInTheDocument();
    await user.click(screen.getByText("My team"));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe(`/people/${BOB}/team`);
    });
  });

  it("does not overwrite the stored role when a shared link names a role that matches nobody", async () => {
    rememberChoice(ANN, "role", ENGINEER, "work-profiles");
    signedInAs(ANN);
    const { router } = renderAt(`/people/work-profiles?role=${UNMATCHED}`);

    expect(await screen.findByText("Dev Report")).toBeInTheDocument();
    expect(readStoredChoices(ANN).pages?.["work-profiles"]?.role).toBe(ENGINEER);
    expect(router.state.location.pathname).toBe("/people/work-profiles");
  });

  it("keeps Work profile role and sort when the pane opens Work profiles from a detail", async () => {
    signedInAs(ANN);
    const user = userEvent.setup();
    const { router } = renderAt("/people/work-profiles");

    expect(await screen.findByText("Dev Report")).toBeInTheDocument();
    await user.click(screen.getByRole("tab", { name: "Engineer" }));
    await user.click(screen.getByRole("button", { name: "Person" }));
    await waitFor(() => {
      expect(router.state.location.search).toMatchObject({ role: ENGINEER, sort: "name" });
    });

    await user.click(screen.getByRole("button", { name: "Dev Report" }));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe(`/people/${DEV}/work-profile`);
    });
    expect(router.state.location.search).not.toHaveProperty("sort");

    await user.click(screen.getByText("Work profiles"));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/people/work-profiles");
      expect(router.state.location.search).toMatchObject({ role: ENGINEER, sort: "name" });
    });
  });

  it("restores Roster search when the pane opens My team and then Roster", async () => {
    signedInAs(ANN);
    const user = userEvent.setup();
    const { router } = renderAt(`/people/${ANN}/team/roster`);

    const box = await screen.findByPlaceholderText(/Search name/);
    await user.type(box, "Dev");
    await waitFor(() => {
      expect(router.state.location.search).toMatchObject({ q: "Dev" });
    });

    await user.click(screen.getByText("My team"));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe(`/people/${ANN}/team`);
    });
    await user.click(screen.getByText("Roster · by role"));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe(`/people/${ANN}/team/roster`);
      expect(router.state.location.search).toMatchObject({ q: "Dev" });
    });
  });

  it("shows the no-access page when a lead who is not an administrator opens Manage", async () => {
    signedInAs(ANN);
    const { router } = renderAt("/manage/identities");

    expect(await screen.findByText("You cannot open this page.")).toBeInTheDocument();
    expect(router.state.location.pathname).toBe("/manage/identities");
  });

  it("shows the same no-access page for a missing identity account", async () => {
    signedInAs(ANN, true);
    vi.mocked(identityClient.getAttention).mockResolvedValue({
      items: [],
      rates: { observed: 0, bound: 0, pending: 0, no_source_id: 0, no_evidence: 0, excluded: 0 },
    });
    vi.mocked(identityClient.searchPersons).mockResolvedValue({ items: [], next_cursor: null });
    vi.mocked(identityClient.listSources).mockResolvedValue(["github"]);
    vi.mocked(identityClient.searchAccounts).mockResolvedValue({ items: [], next_cursor: null });
    const key = accountKey(ACCOUNT);
    renderAt(`/manage/identities/accounts/${encodePathValue(key)}`);

    expect(await screen.findByText("You cannot open this page.")).toBeInTheDocument();
    expect(screen.queryByText(/was not found/)).not.toBeInTheDocument();
  });
});
