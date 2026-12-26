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
import type { MetricResultsRequest } from "@/api/metric-results-client";
import { headlineMetricKeys } from "@/lib/insight/groups";
import { DEFAULT_METRIC_KEYS } from "@/lib/portal/metrics-view";
import { PATH_PARAMS_ALLOWED_CHARACTERS } from "@/lib/portal/path-value";

vi.mock("@/api/identity-client");
vi.mock("@/api/metric-results-client");
vi.mock("@/api/metric-definitions-client");
vi.mock("@/api/personal-metrics-client", () => ({
  fetchPersonalMetrics: vi.fn(async () => []),
  fetchPersonalValues: vi.fn(async () => ({ values: [] })),
}));

const ANN = "aaaaaaaa-1111-4111-8111-111111111111";
const BOB = "bbbbbbbb-2222-4222-8222-222222222222";
const DEV = "cccccccc-3333-4333-8333-333333333333";
const ZOE = "dddddddd-4444-4444-8444-444444444444";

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
  roster: PeopleListItem[],
  policy: "org_chart" | "flat" = "org_chart",
) {
  vi.mocked(identityClient.getMe).mockResolvedValue({
    person_id: personId,
    insight_tenant_id: "00000000-0000-4000-8000-0000000000ff",
    roles: [],
    visibility_policy: policy,
  });
  vi.mocked(identityClient.listPeople).mockResolvedValue({ items: roster, next_cursor: null });
  vi.mocked(identityClient.getPerson).mockImplementation(async (id: string) => {
    const found = roster.find((entry) => entry.person_id === id) ?? roster[0]!;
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
  authStore.setAuthenticated(makeSession({ personId, email: "reader@example.com" }));
}

async function loadedPage(testId: string) {
  await waitFor(
    () => {
      const node = screen.getByTestId(testId);
      expect(within(node).queryByRole("status", { name: "Loading" })).not.toBeInTheDocument();
    },
    { timeout: 5000 },
  );
  return within(screen.getByTestId(testId));
}

function renderAt(path: string) {
  const history = createMemoryHistory({ initialEntries: [path] });
  const router = createRouter({ routeTree, history, pathParamsAllowedCharacters: PATH_PARAMS_ALLOWED_CHARACTERS });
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
  const keys = [...new Set([...headlineMetricKeys(), ...DEFAULT_METRIC_KEYS])];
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
      dimensions: [],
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
        {
          view: "peer" as const,
          values: (body.entity.type === "person" ? body.entity.ids : []).map((entity_id) => ({
            entity_id,
            target_value: 4,
            p25: 4,
            median: 4,
            p75: 4,
            min: 4,
            max: 4,
            n: 1,
          })),
        },
      ],
    })),
  }));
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

describe("Team paths", () => {
  it("reads Bob's team from the path on Metrics view", async () => {
    signedInAs(ANN, ANN_ROSTER);
    const { router } = renderAt(`/people/${BOB}/team/metrics`);

    expect(await screen.findByRole("heading", { name: "Metrics view" })).toBeInTheDocument();
    expect(router.state.location.pathname).toBe(`/people/${BOB}/team/metrics`);
    expect(router.state.location.search).not.toHaveProperty("scope");
    expect(await screen.findByText("Scoped:")).toBeInTheDocument();
    const metrics = await loadedPage("page-people-metrics");
    expect(await metrics.findByRole("button", { name: "Bob Lead" })).toBeInTheDocument();
    expect(metrics.getByRole("button", { name: "Dev Report" })).toBeInTheDocument();
    expect(metrics.queryByRole("button", { name: "Ann Lead" })).not.toBeInTheDocument();
  });

  it("returns to Ann's team when the Scoped chip closes", async () => {
    signedInAs(ANN, ANN_ROSTER);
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

  it("shows the no-access page when a lead opens a team outside the roster", async () => {
    signedInAs(ANN, ANN_ROSTER);
    const { router } = renderAt(`/people/${ZOE}/team`);

    expect(await screen.findByText("You cannot open this page.")).toBeInTheDocument();
    expect(router.state.location.pathname).toBe(`/people/${ZOE}/team`);
    expect(metricResults.queryMetricResults).not.toHaveBeenCalled();
  });

  it("shows the same Team over time weeks and change date to a second reader", async () => {
    signedInAs(ANN, ANN_ROSTER);
    const first = renderAt(`/people/${BOB}/team/over-time?weeks=2&change=2026-10-15`);
    expect(await screen.findByRole("heading", { name: "Metrics view" })).toBeInTheDocument();
    expect(await screen.findByRole("heading", { name: "Change date · 15 Oct" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "2 weeks" })).toHaveAttribute("aria-pressed", "true");
    expect(first.router.state.location.pathname).toBe(`/people/${BOB}/team/over-time`);
    expect(first.router.state.location.search).toMatchObject({ weeks: 2, change: "2026-10-15" });
    first.unmount();
    authStore.reset();

    signedInAs(BOB, ANN_ROSTER);
    const second = renderAt(`/people/${BOB}/team/over-time?weeks=2&change=2026-10-15`);
    expect(await screen.findByRole("heading", { name: "Metrics view" })).toBeInTheDocument();
    expect(await screen.findByRole("heading", { name: "Change date · 15 Oct" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "2 weeks" })).toHaveAttribute("aria-pressed", "true");
    expect(second.router.state.location.pathname).toBe(`/people/${BOB}/team/over-time`);
    expect(second.router.state.location.search).toMatchObject({ weeks: 2, change: "2026-10-15" });
  });

  it("opens Team over time from an old metrics link and keeps weeks and change", async () => {
    signedInAs(ANN, ANN_ROSTER);
    const { router, history } = renderAt(
      `/people/${ANN}/team/metrics?scope=${ANN}&team=${BOB}&weeks=2&change=2026-10-15`,
    );

    await waitFor(() => {
      expect(router.state.location.pathname).toBe(`/people/${BOB}/team/over-time`);
    });
    expect(router.state.location.search).toMatchObject({ weeks: 2, change: "2026-10-15" });
    expect(router.state.location.search).not.toHaveProperty("team");
    expect(history.length).toBe(1);
  });

  it("opens a flat Roster path with no person id", async () => {
    signedInAs(ANN, ANN_ROSTER, "flat");
    const { router } = renderAt("/people/team/roster");

    const roster = await loadedPage("page-people-employees");
    expect(router.state.location.pathname).toBe("/people/team/roster");
    expect(router.state.location.pathname).not.toContain(ANN);
    expect(await roster.findByRole("link", { name: "Ann Lead" })).toBeInTheDocument();
    expect(roster.getByRole("link", { name: "Bob Lead" })).toBeInTheDocument();
    expect(roster.getByRole("link", { name: "Dev Report" })).toBeInTheDocument();
  });

  it("sends an old flat team link to the path with no person", async () => {
    signedInAs(DEV, [person(DEV, "Dev Report", BOB), person(ANN, "Ann Lead", null)], "flat");
    const { router, history } = renderAt(`/people/${DEV}/team/roster?scope=${DEV}`);

    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/people/team/roster");
    });
    expect(history.length).toBe(1);
  });

  it("lists Bob and Dev on Bob's roster and not Ann", async () => {
    signedInAs(ANN, ANN_ROSTER);
    renderAt(`/people/${BOB}/team/roster`);

    const roster = await loadedPage("page-people-employees");
    expect(await roster.findByRole("link", { name: "Bob Lead" })).toBeInTheDocument();
    expect(roster.getByRole("link", { name: "Dev Report" })).toBeInTheDocument();
    expect(roster.queryByRole("link", { name: "Ann Lead" })).not.toBeInTheDocument();
  });

  it("lists Bob and Dev on Bob's team page and not Ann", async () => {
    signedInAs(ANN, ANN_ROSTER);
    renderAt(`/people/${BOB}/team`);

    const team = await loadedPage("page-people-roster");
    expect(await team.findByRole("link", { name: "Bob Lead" })).toBeInTheDocument();
    expect(team.getByRole("link", { name: "Dev Report" })).toBeInTheDocument();
    expect(team.queryByRole("link", { name: "Ann Lead" })).not.toBeInTheDocument();
  });

  it("lists Bob and Dev on Bob's Team over time and not Ann", async () => {
    signedInAs(ANN, ANN_ROSTER);
    const user = userEvent.setup();
    renderAt(`/people/${BOB}/team/over-time`);

    const metrics = await loadedPage("page-people-metrics");
    expect(await metrics.findByText(/Bob Lead's team · Current roster · 2 people/)).toBeInTheDocument();
    await user.click(await metrics.findByRole("button", { name: "Compare" }));
    await user.click(await screen.findByText("People and teams"));
    const picker = within(await screen.findByRole("dialog"));
    expect((await picker.findAllByText("Bob Lead")).length).toBeGreaterThan(0);
    expect(picker.getByText("Dev Report")).toBeInTheDocument();
    expect(picker.queryByText("Ann Lead")).not.toBeInTheDocument();
  });

  it("keeps the My team sort after Back and after the menu", async () => {
    signedInAs(ANN, ANN_ROSTER);
    const user = userEvent.setup();
    const { router, history } = renderAt(`/people/${ANN}/team`);

    const team = await loadedPage("page-people-roster");
    expect(await team.findByRole("link", { name: "Ann Lead" })).toBeInTheDocument();
    await user.click(team.getByRole("button", { name: "Person" }));
    await waitFor(() => {
      expect(router.state.location.search).toMatchObject({ sort: "name" });
    });

    await user.click(team.getByRole("link", { name: "Dev Report" }));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe(`/people/${DEV}`);
    });
    history.back();
    await waitFor(() => {
      expect(router.state.location.pathname).toBe(`/people/${ANN}/team`);
      expect(router.state.location.search).toMatchObject({ sort: "name" });
    });

    await user.click(screen.getByRole("button", { name: "Home" }));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/home");
    });
    await user.click(screen.getByRole("button", { name: "People" }));
    await user.click(await screen.findByText("My team"));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe(`/people/${ANN}/team`);
      expect(router.state.location.search).toMatchObject({ sort: "name" });
    });
  });
});
