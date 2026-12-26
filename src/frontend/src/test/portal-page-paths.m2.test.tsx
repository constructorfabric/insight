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
  vi.mocked(metricResults.queryMetricResults).mockResolvedValue({ results: [] } as never);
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
  });

  it("returns to Ann's team when the Scoped chip closes", async () => {
    signedInAs(ANN, ANN_ROSTER);
    const { router } = renderAt(
      `/people/${BOB}/team/metrics?metrics=git.commits&period=quarter`,
    );

    await userEvent.click(await screen.findByRole("button", { name: /Clear scope/ }));

    await waitFor(() => {
      expect(router.state.location.pathname).toBe(`/people/${ANN}/team/metrics`);
    });
    expect(router.state.location.search).toMatchObject({
      metrics: "git.commits",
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

    expect(await screen.findByTestId("page-people-employees")).toBeInTheDocument();
    expect(router.state.location.pathname).toBe("/people/team/roster");
    expect(router.state.location.pathname).not.toContain(ANN);
  });

  it("sends an old flat team link to the path with no person", async () => {
    signedInAs(DEV, [person(DEV, "Dev Report", BOB), person(ANN, "Ann Lead", null)], "flat");
    const { router, history } = renderAt(`/people/${DEV}/team/roster?scope=${DEV}`);

    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/people/team/roster");
    });
    expect(history.length).toBe(1);
  });
});
