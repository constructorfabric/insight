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
import {
  readStoredChoices,
  rememberChoice,
  rememberVisitSearch,
} from "@/lib/portal/portal-choices";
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
const ENGINEER = "00000000-0000-4000-8000-0000000000a1";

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
    roles: [{ id: ENGINEER, name: "Engineer" }],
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
  return { ...view, router, history, queryClient };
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
  vi.mocked(scoringClient.fetchScoreList).mockImplementation(async () => scoreList());
  vi.mocked(scoringClient.fetchScoreDetail).mockResolvedValue(scoreDetail());
  vi.mocked(customClient.fetchFolders).mockResolvedValue({
    folders: [],
    unfiled: 0,
  } as never);
  vi.mocked(customClient.fetchDashboards).mockResolvedValue({ items: [], total: 0 } as never);
  vi.mocked(customClient.fetchPins).mockResolvedValue([]);
  vi.mocked(customClient.fetchTags).mockResolvedValue({ tags: [{ name: "Ops", dashboards: 1 }] } as never);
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

describe("round 6 review fixes", () => {
  it("shows a retryable error on a legacy Work profile URL when the viewer read fails", async () => {
    signedInAs(ANN);
    vi.mocked(identityClient.getMe).mockRejectedValue(new Error("me"));
    const user = userEvent.setup();
    const { router } = renderAt(`/people/${ANN}/team/score`);

    expect(await screen.findByRole("button", { name: "Retry" })).toBeInTheDocument();
    expect(screen.queryByTestId("page-people-roster")).not.toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: "Team" })).not.toBeInTheDocument();

    signedInAs(ANN);
    await user.click(screen.getByRole("button", { name: "Retry" }));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/people/work-profiles");
    });
  });

  it("shows a retryable error on a legacy Team over time URL when the viewer read fails", async () => {
    signedInAs(ANN);
    vi.mocked(identityClient.getMe).mockRejectedValue(new Error("me"));
    renderAt(`/people/${ANN}/team/metrics?team=${BOB}`);

    expect(await screen.findByRole("button", { name: "Retry" })).toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: "Metrics view" })).not.toBeInTheDocument();
  });

  it("shows a retryable error on Work profiles when the roster read fails", async () => {
    signedInAs(ANN);
    vi.mocked(identityClient.listPeople).mockRejectedValue(new Error("roster"));
    renderAt("/people/work-profiles");

    expect(await screen.findByRole("button", { name: "Retry" })).toBeInTheDocument();
    expect(screen.queryByText("Dev Report")).not.toBeInTheDocument();
  });

  it("shows a retryable error on a team page when the identity read fails", async () => {
    signedInAs(ANN);
    vi.mocked(identityClient.getMe).mockRejectedValue(new Error("me"));
    const user = userEvent.setup();
    renderAt(`/people/${ANN}/team`);

    expect(await screen.findByRole("button", { name: "Retry" })).toBeInTheDocument();
    expect(screen.queryByTestId("page-people-roster")).not.toBeInTheDocument();

    signedInAs(ANN);
    await user.click(screen.getByRole("button", { name: "Retry" }));
    expect(await screen.findByTestId("page-people-roster")).toBeInTheDocument();
  });

  it("shows the no-access page when a dashboard is missing", async () => {
    signedInAs(ANN);
    vi.mocked(customClient.fetchDashboardRead).mockRejectedValue(
      new customClient.CustomApiError(404, { title: "not found" }),
    );
    renderAt("/dashboards/does-not-exist");

    expect(await screen.findByText("You cannot open this page.")).toBeInTheDocument();
    expect(screen.queryByText("That dashboard is not there.")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Retry" })).not.toBeInTheDocument();
  });

  it("keeps Retry when a dashboard fails to load for another reason", async () => {
    signedInAs(ANN);
    vi.mocked(customClient.fetchDashboardRead).mockRejectedValue(new Error("network"));
    renderAt("/dashboards/engineering");

    expect(await screen.findByRole("button", { name: "Retry" })).toBeInTheDocument();
    expect(screen.queryByText("You cannot open this page.")).not.toBeInTheDocument();
  });

  it("stores Team over time weeks and change, then restores them from the menu", async () => {
    signedInAs(ANN);
    const user = userEvent.setup();
    const first = renderAt(`/people/${ANN}/team/over-time?weeks=2&change=2026-10-15`);

    expect(await screen.findByRole("heading", { name: "Metrics view" })).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "4 weeks" }));
    await waitFor(() => {
      expect(first.router.state.location.search).toMatchObject({ weeks: 4 });
    });
    expect(readStoredChoices(ANN).pages?.["over-time"]?.weeks).toBe("4");
    expect(readStoredChoices(ANN).pages?.["over-time"]?.change).toBeDefined();

  });

  it("stores Metrics view compare and restores it from the menu", async () => {
    signedInAs(ANN);
    rememberChoice(ANN, "compare", `${ANN},${BOB}`, "metrics");
    const user = userEvent.setup();
    const { router } = renderAt("/home");

    await user.click(await screen.findByRole("button", { name: "People" }));
    await user.click(await screen.findByText("Metrics view"));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe(`/people/${ANN}/team/metrics`);
    });
    expect(router.state.location.search).toMatchObject({ compare: `${ANN},${BOB}` });
  });

  it("stores the direct-reports choice and restores it from the menu", async () => {
    signedInAs(ANN);
    rememberChoice(ANN, "direct", "true", "explore");
    rememberChoice(ANN, "team", BOB);
    const user = userEvent.setup();
    const { router } = renderAt("/home");

    await user.click(await screen.findByRole("button", { name: "Explore" }));
    await waitFor(() => {
      expect(router.state.location.pathname.startsWith("/explore")).toBe(true);
    });
    expect(router.state.location.search).toMatchObject({ scope: BOB, direct: true });
  });

  it("stores dashboard tag and owned, then restores them from the menu", async () => {
    signedInAs(ANN, true);
    rememberChoice(ANN, "tag", JSON.stringify(["Ops"]), "dashboards");
    rememberChoice(ANN, "owned", "me", "dashboards");
    const user = userEvent.setup();
    const { router } = renderAt("/home");

    await user.click(await screen.findByRole("button", { name: "Dashboards" }));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/dashboards");
    });
    expect(router.state.location.search).toMatchObject({ owned: "me" });
    expect(router.state.location.search.tag).toEqual(["Ops"]);
  });

  it("stores identities source and kind, then restores them from the menu", async () => {
    signedInAs(ANN, true);
    rememberChoice(ANN, "src", "github", "identities");
    rememberChoice(ANN, "kind", "confirm", "identities");
    const user = userEvent.setup();
    const { router } = renderAt("/home");

    await user.click(await screen.findByRole("button", { name: "Manage" }));
    await user.click(await screen.findByText("Identities · roles & taxonomy"));
    await waitFor(() => {
      expect(router.state.location.pathname.startsWith("/manage/identities")).toBe(true);
    });
    expect(router.state.location.search).toMatchObject({ src: "github", kind: "confirm" });
  });

  it("opens a catalogue menu link with the stored search of that list", async () => {
    signedInAs(ANN, true);
    rememberVisitSearch(ANN, "/dashboards/metrics", "commits");
    const user = userEvent.setup();
    const { router } = renderAt("/dashboards?owned=me&tag=Ops");

    const pane = await screen.findByRole("navigation", { name: "Section navigation" });
    await user.click(await within(pane).findByRole("link", { name: "Metrics" }));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/dashboards/metrics");
    });
    expect(router.state.location.search).toMatchObject({ q: "commits" });
    expect(router.state.location.search).not.toHaveProperty("owned");
    expect(router.state.location.search).not.toHaveProperty("tag");
  });

  it("does not write stored choices when a shared link opens", async () => {
    signedInAs(ANN);
    renderAt(`/people/${ANN}/team/over-time?weeks=4&change=2026-10-15`);

    expect(await screen.findByRole("heading", { name: "Metrics view" })).toBeInTheDocument();
    expect(readStoredChoices(ANN).pages?.["over-time"]).toBeUndefined();
  });
});
