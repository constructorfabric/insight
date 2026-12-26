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
import { rememberChoice } from "@/lib/portal/portal-choices";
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
const ENGINEER = "00000000-0000-4000-8000-0000000000a1";
const DEAD_ROLE = "00000000-0000-4000-8000-00000000dead";
const FOLDER = "f1";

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

function renderAt(path: string, queryClient?: QueryClient) {
  const history = createMemoryHistory({ initialEntries: [path] });
  const router = createRouter({
    routeTree,
    history,
  });
  const client =
    queryClient ??
    new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
  const view = render(
    <QueryClientProvider client={client}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  );
  return { ...view, router, history, queryClient: client };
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
  vi.mocked(scoringClient.fetchScoreList).mockImplementation(async (role) => scoreList(role));
  vi.mocked(scoringClient.fetchScoreDetail).mockResolvedValue(scoreDetail());
  vi.mocked(customClient.fetchFolders).mockResolvedValue({
    folders: [
      {
        id: FOLDER,
        name: "Platform",
        access: "viewer",
        owner_person_id: null,
        dashboards: 0,
      },
    ],
    unfiled: 0,
  } as never);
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

describe("round 5 review fixes", () => {
  it("keeps period when the org tree opens another team", async () => {
    signedInAs(ANN);
    const user = userEvent.setup();
    const { router } = renderAt(`/people/${ANN}/team?period=quarter`);

    const pane = await screen.findByRole("navigation", { name: "Section navigation" });
    await user.click(await within(pane).findByRole("link", { name: "Bob Lead" }));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe(`/people/${BOB}/team`);
    });
    expect(router.state.location.search).toMatchObject({ period: "quarter" });
  });

  it("keeps period when Roster opens a person", async () => {
    signedInAs(ANN);
    const user = userEvent.setup();
    const { router } = renderAt(`/people/${ANN}/team/roster?period=quarter`);

    await user.click(await screen.findByRole("link", { name: "Dev Report" }));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe(`/people/${DEV}`);
    });
    expect(router.state.location.search).toMatchObject({ period: "quarter" });
  });

  it("keeps dashboard search text when a folder opens", async () => {
    signedInAs(ANN);
    const user = userEvent.setup();
    const { router } = renderAt("/dashboards?q=alpha");

    const pane = await screen.findByRole("navigation", { name: "Section navigation" });
    await user.click(await within(pane).findByRole("link", { name: "Platform" }));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe(`/dashboards/folders/${FOLDER}`);
    });
    expect(router.state.location.search).toMatchObject({ q: "alpha" });
  });

  it("does not write a stale stored role when the menu opens Work profiles from a warm catalogue", async () => {
    signedInAs(ANN);
    const user = userEvent.setup();
    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    const first = renderAt("/people/work-profiles", queryClient);
    expect(await screen.findByText("Dev Report")).toBeInTheDocument();
    first.unmount();

    rememberChoice(ANN, "role", DEAD_ROLE, "work-profiles");
    const { router } = renderAt("/home", queryClient);
    await user.click(await screen.findByRole("button", { name: "People" }));
    await user.click(await screen.findByText("Work profiles"));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/people/work-profiles");
    });
    expect(scoringClient.fetchScoreList).not.toHaveBeenCalledWith(DEAD_ROLE);
    expect(router.state.location.search).not.toHaveProperty("role");
  });

  it("does not write a stale stored metric when the menu opens Metrics view from a warm catalogue", async () => {
    signedInAs(ANN);
    const user = userEvent.setup();
    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    const first = renderAt(`/people/${ANN}/team/metrics`, queryClient);
    expect(await screen.findByRole("heading", { name: "Metrics view" })).toBeInTheDocument();
    first.unmount();

    rememberChoice(ANN, "metrics", "git.not_a_real_metric", "metrics");
    const { router } = renderAt("/home", queryClient);
    await user.click(await screen.findByRole("button", { name: "People" }));
    await user.click(await screen.findByText("Metrics view"));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe(`/people/${ANN}/team/metrics`);
    });
    expect(router.state.location.search).not.toHaveProperty("metrics");
    expect(
      vi.mocked(metricResults.queryMetricResults).mock.calls.some(([body]) =>
        body.metrics.some((metric) => metric.metric_key === "git.not_a_real_metric"),
      ),
    ).toBe(false);
  });

  it("shows a retryable error when the roster read fails on a person page", async () => {
    signedInAs(ANN);
    vi.mocked(identityClient.listPeople).mockRejectedValue(new Error("roster"));
    renderAt(`/people/${DEV}`);

    expect(await screen.findByRole("button", { name: "Retry" })).toBeInTheDocument();
    expect(screen.queryByText("You cannot open this page.")).not.toBeInTheDocument();
  });

  it("shows a retryable error when the folder list fails", async () => {
    signedInAs(ANN);
    vi.mocked(customClient.fetchFolders).mockRejectedValue(new Error("folders"));
    renderAt(`/dashboards/folders/${FOLDER}`);

    expect(await screen.findByRole("button", { name: "Retry" })).toBeInTheDocument();
    expect(screen.queryByText("You cannot open this page.")).not.toBeInTheDocument();
  });

  it("waits for the roster, then opens Explore on the stored team", async () => {
    rememberChoice(ANN, "team", BOB);
    signedInAs(ANN);
    let release: (() => void) | undefined;
    const pending = new Promise<{ items: PeopleListItem[]; next_cursor: null }>((resolve) => {
      release = () => resolve({ items: ANN_ROSTER, next_cursor: null });
    });
    vi.mocked(identityClient.listPeople).mockImplementation(() => pending);
    const user = userEvent.setup();
    const { router } = renderAt("/home");

    await user.click(await screen.findByRole("button", { name: "Explore" }));
    expect(router.state.location.pathname).toBe("/home");
    expect(screen.queryByText("You cannot open this page.")).not.toBeInTheDocument();
    release?.();
    await waitFor(() => {
      expect(router.state.location.pathname.startsWith("/explore")).toBe(true);
    });
    expect(router.state.location.search).toMatchObject({ scope: BOB });
  });
});
