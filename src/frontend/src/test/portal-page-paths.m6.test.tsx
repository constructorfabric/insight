import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import {
  RouterProvider,
  createMemoryHistory,
  createRouter,
} from "@tanstack/react-router";
import { render, screen, waitFor } from "@testing-library/react";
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
import type { ScoreList } from "@/api/scoring-client";
import { directionMetricKeys } from "@/lib/portal/lens-configs";
import type { MetricResultsRequest } from "@/api/metric-results-client";
import { PATH_PARAMS_ALLOWED_CHARACTERS } from "@/lib/portal/path-value";

vi.mock("@/api/identity-client");
vi.mock("@/api/metric-results-client");
vi.mock("@/api/scoring-client");
vi.mock("@/api/metric-definitions-client", () => ({
  listMetricDefinitions: vi.fn(async () => ({ metrics: [] })),
}));
vi.mock("@/api/personal-metrics-client", () => ({
  fetchPersonalMetrics: vi.fn(async () => []),
  fetchPersonalValues: vi.fn(async () => ({ values: [] })),
}));

const ANN = "aaaaaaaa-1111-4111-8111-111111111111";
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

const ANN_ROSTER = [person(ANN, "Ann Lead", null), person(DEV, "Dev Report", ANN)];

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

function signedInAs(personId: string) {
  vi.mocked(identityClient.getMe).mockResolvedValue({
    person_id: personId,
    insight_tenant_id: "00000000-0000-4000-8000-0000000000ff",
    roles: [{ role_id: "a4d11000-0000-4000-8000-000000000001", name: "admin" }],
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
    makeSession({ personId, email: "reader@example.com", roles: ["admin"] }),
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

function buttonFor(label: string) {
  return screen.getByRole("button", { name: label, hidden: true });
}

beforeEach(() => {
  vi.resetAllMocks();
  window.localStorage.clear();
  window.__INSIGHT_CONFIG__ = undefined;
  Element.prototype.scrollIntoView = function scrollIntoView() {};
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
  vi.mocked(identityClient.getAttention).mockResolvedValue({
    items: [],
    rates: { observed: 0, bound: 0, pending: 0, no_source_id: 0, no_evidence: 0, excluded: 0 },
  });
  vi.mocked(identityClient.searchPersons).mockResolvedValue({ items: [], next_cursor: null });
  vi.mocked(identityClient.searchAccounts).mockResolvedValue({ items: [], next_cursor: null });
  vi.mocked(identityClient.listSources).mockResolvedValue([]);
  vi.mocked(identityClient.getAccountBinding).mockResolvedValue({
    source: "github",
    source_id: "1",
    account_id: "dev",
    email: "dev@example.com",
    bound_by_operator: false,
    history: [],
  } as never);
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
  window.__INSIGHT_CONFIG__ = undefined;
});

describe("menu marks on the new paths", () => {
  it.each([
    ["/people/work-profiles", "Work profiles"],
    [`/people/${DEV}/work-profile`, "Work profiles"],
    [`/people/${ANN}/team`, "My team"],
    [`/people/${ANN}/team/roster`, "Roster · by role"],
    [`/people/${ANN}/team/metrics`, "Metrics view"],
    [`/people/${ANN}/team/over-time`, "Metrics view"],
    ["/people/team", "My team"],
    ["/people/team/roster", "Roster · by role"],
    ["/people/team/metrics", "Metrics view"],
    ["/explore/dev/repositories/acme/web.api", "Repositories"],
    ["/manage/identities/accounts/github:1:dev", "Identities · roles & taxonomy"],
    [`/manage/identities/people/${DEV}`, "Identities · roles & taxonomy"],
    ["/manage/identities/review/github:1:dev", "Identities · roles & taxonomy"],
    ["/dashboards/folders/f1", "Dashboards"],
  ])("marks %s as %s", async (path, label) => {
    signedInAs(ANN);
    renderAt(path);
    expect(await screen.findByTestId("lens-rail")).toBeInTheDocument();
    if (label === "Metrics view") {
      const { default: userEvent } = await import("@testing-library/user-event");
      await userEvent.click(screen.getByRole("button", { name: "People" }));
    }
    await waitFor(() => {
      expect(buttonFor(label)).toHaveAttribute("data-active");
    });
  });
});

describe("an install that hides Work profiles", () => {
  it("shows no Work profile entry and does not show a profile on the two paths", async () => {
    window.__INSIGHT_CONFIG__ = { nav: { hide: ["zone:people/item:scoring"] } };
    signedInAs(ANN);
    renderAt("/people/work-profiles");

    expect(await screen.findByTestId("lens-rail")).toBeInTheDocument();
    await userClickPeople();
    expect(screen.queryByText("Work profiles")).toBeNull();
    expect(screen.queryByRole("heading", { name: "Work profiles" })).toBeNull();
    expect(scoringClient.fetchScoreList).not.toHaveBeenCalled();
  });

  it("does not show a profile on the person path", async () => {
    window.__INSIGHT_CONFIG__ = { nav: { hide: ["zone:people/item:scoring"] } };
    signedInAs(ANN);
    renderAt(`/people/${DEV}/work-profile`);

    expect(await screen.findByTestId("lens-rail")).toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: /Work profile/ })).toBeNull();
    expect(scoringClient.fetchScoreDetail).not.toHaveBeenCalled();
    expect(scoringClient.fetchScoreList).not.toHaveBeenCalled();
  });
});

async function userClickPeople() {
  const { default: userEvent } = await import("@testing-library/user-event");
  await userEvent.click(screen.getByRole("button", { name: "People" }));
}
