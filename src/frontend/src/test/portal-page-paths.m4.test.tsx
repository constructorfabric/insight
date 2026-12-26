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
import { directionMetricKeys } from "@/lib/portal/lens-configs";
import type { MetricResultsRequest } from "@/api/metric-results-client";
import { ADMIN_ROLE_ID } from "@/queries/identity-me";
import { PATH_PARAMS_ALLOWED_CHARACTERS } from "@/lib/portal/path-value";

vi.mock("@/api/identity-client");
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
    manager_name: manager === ANN ? "Ann Lead" : null,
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

describe("query keys that stay on a page", () => {
  it("drops scope when Ann leaves Bob's team for What's new", async () => {
    signedInAs(ANN, true);
    const user = userEvent.setup();
    const { router } = renderAt(`/people/${BOB}/team`);

    expect(await screen.findByTestId("lens-rail")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Manage" }));
    await user.click(await screen.findByText("What's new"));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/manage/news");
    });
    expect(router.state.location.search).not.toHaveProperty("scope");
    expect(router.state.location.search).not.toHaveProperty("period");
  });

  it("keeps no scope on Explore for Ann's own team", async () => {
    signedInAs(ANN);
    const { router } = renderAt("/explore/dev/git-output");

    expect(await screen.findByRole("heading", { name: "Development · Git output" })).toBeInTheDocument();
    expect(router.state.location.search).not.toHaveProperty("scope");
  });

  it("drops scope when the Explore link names Ann's own team", async () => {
    signedInAs(ANN);
    const { router } = renderAt(`/explore/dev/git-output?scope=${ANN}&period=quarter`);

    expect(await screen.findByRole("heading", { name: "Development · Git output" })).toBeInTheDocument();
    await waitFor(() => {
      expect(router.state.location.search).not.toHaveProperty("scope");
    });
    expect(router.state.location.search).toMatchObject({ period: "quarter" });
  });

  it("keeps scope on Explore for a team that is not Ann's", async () => {
    signedInAs(ANN);
    const { router } = renderAt(`/explore/dev/git-output?scope=${BOB}`);

    expect(await screen.findByRole("heading", { name: "Development · Git output" })).toBeInTheDocument();
    expect(router.state.location.search).toMatchObject({ scope: BOB });
  });

  it("opens Explore with the default period when the date range is not valid", async () => {
    signedInAs(ANN);
    const { router } = renderAt("/explore/dev/git-output?from=2026-07-30&to=2026-01-01");

    expect(await screen.findByRole("heading", { name: "Development · Git output" })).toBeInTheDocument();
    expect(router.state.location.search).not.toHaveProperty("from");
    expect(router.state.location.search).not.toHaveProperty("to");
  });

  it("drops period from a Manage page that does not read it", async () => {
    signedInAs(ANN, true);
    const { router } = renderAt("/manage/news?period=quarter&scope=" + BOB);

    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/manage/news");
    });
    expect(router.state.location.search).not.toHaveProperty("period");
    expect(router.state.location.search).not.toHaveProperty("scope");
  });
});
