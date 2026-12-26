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
import * as customClient from "@/api/custom-client";
import { CustomApiError } from "@/api/custom-client";
import type { ScoreDetail, ScoreList } from "@/api/scoring-client";
import { directionMetricKeys } from "@/lib/portal/lens-configs";
import type { MetricResultsRequest } from "@/api/metric-results-client";
import { readStoredChoices, rememberChoice } from "@/lib/portal/portal-choices";
import { PATH_PARAMS_ALLOWED_CHARACTERS } from "@/lib/portal/path-value";
import { ADMIN_ROLE_ID } from "@/queries/identity-me";

vi.mock("@/api/identity-client");
vi.mock("@/api/scoring-client");
vi.mock("@/api/custom-client", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/api/custom-client")>();
  return {
    ...actual,
    fetchFolders: vi.fn(),
    fetchDashboards: vi.fn(),
    fetchPins: vi.fn(),
    fetchTags: vi.fn(),
    fetchDashboardRead: vi.fn(),
  };
});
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
const MISSING = "eeeeeeee-5555-4555-8555-555555555555";
const ENGINEER = "00000000-0000-4000-8000-0000000000a1";
const DEAD_ROLE = "00000000-0000-4000-8000-00000000dead";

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
  admin = false,
  policy: "org_chart" | "flat" = "org_chart",
) {
  vi.mocked(identityClient.getMe).mockResolvedValue({
    person_id: personId,
    insight_tenant_id: "00000000-0000-4000-8000-0000000000ff",
    roles: admin ? [{ role_id: ADMIN_ROLE_ID, name: "admin" }] : [],
    visibility_policy: policy,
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

function scoreList(role?: string): ScoreList {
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
    roles: [{ id: ENGINEER, name: "Engineer" }],
    role: role === ENGINEER ? { id: ENGINEER, name: "Engineer" } : null,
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
        main_role: { id: ENGINEER, name: "Engineer" },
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
    if (role === DEAD_ROLE) throw new CustomApiError(404, { error: "not_found" });
    return scoreList(role);
  });
  vi.mocked(scoringClient.fetchScoreDetail).mockResolvedValue(scoreDetail());
  vi.mocked(customClient.fetchFolders).mockResolvedValue({ folders: [], unfiled: 0 } as never);
  vi.mocked(customClient.fetchDashboards).mockResolvedValue({ items: [], total: 0 } as never);
  vi.mocked(customClient.fetchPins).mockResolvedValue([]);
  vi.mocked(customClient.fetchTags).mockResolvedValue({ tags: [] } as never);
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

describe("round 4 review fixes", () => {
  it.each([
    ["/explore/dev/git-output", "Development · Git output"],
    ["/explore/ai", "AI & Cost"],
    ["/reports/builder", "Report builder"],
  ] as const)("shows the no-access page for a missing scope on %s and asks for no metrics", async (path, heading) => {
    signedInAs(ANN);
    const { router } = renderAt(`${path}?scope=${MISSING}`);

    expect(await screen.findByText("You cannot open this page.")).toBeInTheDocument();
    expect(router.state.location.pathname).toBe(path);
    expect(screen.queryByRole("heading", { name: heading })).not.toBeInTheDocument();
    expect(metricResults.queryMetricResults).not.toHaveBeenCalled();
  });

  it("keeps a visible other team in scope on Explore", async () => {
    signedInAs(ANN);
    const { router } = renderAt(`/explore/dev/git-output?scope=${BOB}`);

    expect(await screen.findByRole("heading", { name: "Development · Git output" })).toBeInTheDocument();
    expect(router.state.location.search).toMatchObject({ scope: BOB });
    expect(screen.queryByText("You cannot open this page.")).not.toBeInTheDocument();
  });

  it("ignores a stored role UUID that does not exist when the menu opens Work profiles", async () => {
    rememberChoice(ANN, "role", DEAD_ROLE, "work-profiles");
    signedInAs(ANN);
    const user = userEvent.setup();
    const { router } = renderAt("/home");

    await user.click(await screen.findByRole("button", { name: "People" }));
    await user.click(await screen.findByText("Work profiles"));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/people/work-profiles");
    });
    expect(await screen.findByText("Dev Report")).toBeInTheDocument();
    expect(screen.queryByText("This role was not found.")).not.toBeInTheDocument();
    expect(router.state.location.search).not.toHaveProperty("role");
  });

  it("does not overwrite the stored role when a shared link names a role that does not exist", async () => {
    rememberChoice(ANN, "role", ENGINEER, "work-profiles");
    signedInAs(ANN);
    renderAt(`/people/work-profiles?role=${DEAD_ROLE}`);

    expect(await screen.findByText("Dev Report")).toBeInTheDocument();
    expect(readStoredChoices(ANN).pages?.["work-profiles"]?.role).toBe(ENGINEER);
  });

  it("ignores a stored metric key that the catalogue does not offer", async () => {
    rememberChoice(ANN, "metrics", "git.not_a_real_metric", "metrics");
    signedInAs(ANN);
    const user = userEvent.setup();
    const { router } = renderAt("/home");

    await user.click(await screen.findByRole("button", { name: "People" }));
    await user.click(await screen.findByText("Metrics view"));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe(`/people/${ANN}/team/metrics`);
    });
    expect(await screen.findByRole("heading", { name: "Metrics view" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Metrics: 0 of/ })).not.toBeInTheDocument();
    expect(router.state.location.search).not.toHaveProperty("metrics");
  });

  it("strips kind from the identities find path", async () => {
    signedInAs(ANN, true);
    vi.mocked(identityClient.getAttention).mockResolvedValue({
      items: [],
      rates: { observed: 0, bound: 0, pending: 0, no_source_id: 0, no_evidence: 0, excluded: 0 },
    });
    vi.mocked(identityClient.searchPersons).mockResolvedValue({ items: [], next_cursor: null });
    vi.mocked(identityClient.listSources).mockResolvedValue(["github"]);
    vi.mocked(identityClient.searchAccounts).mockResolvedValue({ items: [], next_cursor: null });
    const { router } = renderAt("/manage/identities/find?kind=no_match");

    expect(await screen.findByTestId("page-manage-identities")).toBeInTheDocument();
    await waitFor(() => {
      expect(router.state.location.search).not.toHaveProperty("kind");
    });
  });

  it("strips q from My team", async () => {
    signedInAs(ANN);
    const { router } = renderAt(`/people/${ANN}/team?q=foo`);

    expect(await screen.findByTestId("lens-rail")).toBeInTheDocument();
    await waitFor(() => {
      expect(router.state.location.pathname).toBe(`/people/${ANN}/team`);
    });
    expect(router.state.location.search).not.toHaveProperty("q");
  });

  it("strips q from the flat My team path", async () => {
    signedInAs(ANN, false, "flat");
    const { router } = renderAt("/people/team?q=foo");

    expect(await screen.findByTestId("lens-rail")).toBeInTheDocument();
    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/people/team");
    });
    expect(router.state.location.search).not.toHaveProperty("q");
  });

  it("sends bare /dashboards/folders to the dashboards list", async () => {
    signedInAs(ANN);
    const { router } = renderAt("/dashboards/folders");

    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/dashboards");
    });
    expect(screen.queryByText("That dashboard is not there.")).not.toBeInTheDocument();
    expect(customClient.fetchDashboardRead).not.toHaveBeenCalled();
  });

  it("shows the same no-access page when a work profile score is denied or missing", async () => {
    signedInAs(ANN);
    vi.mocked(scoringClient.fetchScoreDetail).mockRejectedValue(new CustomApiError(403, {}));
    const denied = renderAt(`/people/${DEV}/work-profile`);
    const deniedText = (await screen.findByText("You cannot open this page.")).textContent;
    denied.unmount();

    vi.mocked(scoringClient.fetchScoreDetail).mockRejectedValue(new CustomApiError(404, {}));
    renderAt(`/people/${DEV}/work-profile`);
    expect((await screen.findByText("You cannot open this page.")).textContent).toBe(deniedText);
    expect(screen.queryByText("You cannot see this person's score.")).not.toBeInTheDocument();
    expect(screen.queryByText("This score was not found.")).not.toBeInTheDocument();
  });
});
