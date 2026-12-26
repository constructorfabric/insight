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
import type { ScoreList } from "@/api/scoring-client";
import { directionMetricKeys } from "@/lib/portal/lens-configs";
import type { MetricResultsRequest } from "@/api/metric-results-client";
import { rememberChoice } from "@/lib/portal/portal-choices";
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
    manager_name: manager === ANN ? "Ann Lead" : manager === BOB ? "Bob Lead" : null,
  };
}

const ANN_ROSTER = [
  person(ANN, "Ann Lead", null),
  person(BOB, "Bob Lead", ANN),
  person(DEV, "Dev Report", BOB),
];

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
    roles: [],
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

describe("choices that stay", () => {
  it("opens Explore on the team Ann last selected in People", async () => {
    signedInAs(ANN);
    const user = userEvent.setup();
    const { router } = renderAt(`/people/${ANN}/team`);

    await user.click(await screen.findByRole("button", { name: "People" }));
    const pane = await screen.findByRole("navigation", { name: "Section navigation" });
    await user.click(within(pane).getByRole("link", { name: "Bob Lead" }));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe(`/people/${BOB}/team`);
    });
    await user.click(screen.getByRole("button", { name: "Explore" }));

    await waitFor(() => {
      expect(router.state.location.pathname.startsWith("/explore")).toBe(true);
    });
    expect(router.state.location.search).toMatchObject({ scope: BOB });
  });

  it("keeps the Work profile sort after Back and after the menu", async () => {
    signedInAs(ANN);
    const user = userEvent.setup();
    const { router, history } = renderAt("/people/work-profiles");

    expect(await screen.findByText("Dev Report")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: /Person|Name/i }));
    await waitFor(() => {
      expect(router.state.location.search).toMatchObject({ sort: "name" });
    });

    await user.click(screen.getByText("Dev Report"));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe(`/people/${DEV}/work-profile`);
    });
    history.back();
    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/people/work-profiles");
      expect(router.state.location.search).toMatchObject({ sort: "name" });
    });

    await user.click(screen.getByRole("button", { name: "Home" }));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/home");
    });
    await user.click(screen.getByRole("button", { name: "People" }));
    await user.click(await screen.findByText("Work profiles"));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/people/work-profiles");
      expect(router.state.location.search).toMatchObject({ sort: "name" });
    });
  });

  it("restores Work profile role and sort from a detail through the pane", async () => {
    signedInAs(ANN);
    vi.mocked(scoringClient.fetchScoreList).mockResolvedValue({
      ...scoreList(),
      roles: [
        { id: "00000000-0000-4000-8000-0000000000a1", name: "Engineer" },
        { id: "00000000-0000-4000-8000-0000000000a2", name: "Manager" },
      ],
      people: [
        {
          ...scoreList().people[0]!,
          main_role: { id: "00000000-0000-4000-8000-0000000000a1", name: "Engineer" },
        },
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
      ],
    });
    const user = userEvent.setup();
    const { router } = renderAt("/people/work-profiles");

    expect(await screen.findByText("Dev Report")).toBeInTheDocument();
    await user.click(screen.getByRole("tab", { name: "Engineer" }));
    await user.click(screen.getByRole("button", { name: "Person" }));
    await user.click(screen.getByText("Dev Report"));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe(`/people/${DEV}/work-profile`);
    });
    await user.click(screen.getByText("Work profiles"));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/people/work-profiles");
      expect(router.state.location.search).toMatchObject({
        role: "00000000-0000-4000-8000-0000000000a1",
        sort: "name",
      });
    });
  });

  it("uses the month on a link with no period, then the stored quarter from the menu", async () => {
    signedInAs(ANN);
    const user = userEvent.setup();
    const first = renderAt("/home");

    expect(await screen.findByTestId("lens-rail")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: /Quarter/ }));
    await waitFor(() => {
      expect(first.router.state.location.search).toMatchObject({ period: "quarter" });
    });

    first.unmount();

    const opened = renderAt("/explore/dev/git-output");
    expect(await screen.findByRole("heading", { name: "Development · Git output" })).toBeInTheDocument();
    expect(opened.router.state.location.search).not.toHaveProperty("period");
    expect(screen.getByRole("button", { name: /Month/ })).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Home" }));
    await waitFor(() => {
      expect(opened.router.state.location.pathname).toBe("/home");
      expect(opened.router.state.location.search).toMatchObject({ period: "quarter" });
    });
  });

  it("shows the same page state to two readers who open one link", async () => {
    rememberChoice(ANN, "period", "week");
    rememberChoice(ANN, "team", ANN);
    rememberChoice(BOB, "period", "month");
    rememberChoice(BOB, "team", BOB);
    const link = `/explore/dev/git-output?scope=${DEV}&period=quarter`;
    signedInAs(ANN);
    const first = renderAt(link);
    expect(await screen.findByRole("heading", { name: "Development · Git output" })).toBeInTheDocument();
    expect(first.router.state.location.pathname).toBe("/explore/dev/git-output");
    expect(first.router.state.location.search).toMatchObject({ scope: DEV, period: "quarter" });
    first.unmount();
    authStore.reset();

    signedInAs(BOB);
    const second = renderAt(link);
    expect(await screen.findByRole("heading", { name: "Development · Git output" })).toBeInTheDocument();
    expect(second.router.state.location.pathname).toBe("/explore/dev/git-output");
    expect(second.router.state.location.search).toMatchObject({ scope: DEV, period: "quarter" });
  });

  it("keeps the Work profile sort on the next visit from the menu", async () => {
    signedInAs(ANN);
    const user = userEvent.setup();
    const { router } = renderAt("/people/work-profiles");

    expect(await screen.findByText("Dev Report")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Person" }));
    await waitFor(() => {
      expect(router.state.location.search).toMatchObject({ sort: "name" });
    });

    window.sessionStorage.clear();
    await user.click(screen.getByRole("button", { name: "Home" }));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/home");
    });
    await user.click(screen.getByRole("button", { name: "People" }));
    await user.click(await screen.findByText("Work profiles"));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/people/work-profiles");
      expect(router.state.location.search).toMatchObject({ sort: "name" });
    });
  });

  it("keeps Roster search on Back and the menu, but not on the next visit", async () => {
    signedInAs(ANN);
    const user = userEvent.setup();
    const { router, history } = renderAt(`/people/${ANN}/team/roster`);

    const box = await screen.findByPlaceholderText(/Search name/);
    await user.type(box, "Dev");
    await waitFor(() => {
      expect(router.state.location.search).toMatchObject({ q: "Dev" });
    });

    await user.click(screen.getByRole("button", { name: "Home" }));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/home");
    });
    history.back();
    await waitFor(() => {
      expect(router.state.location.pathname).toBe(`/people/${ANN}/team/roster`);
      expect(router.state.location.search).toMatchObject({ q: "Dev" });
    });

    await user.click(screen.getByRole("button", { name: "Home" }));
    await user.click(screen.getByRole("button", { name: "People" }));
    await user.click(await screen.findByText("Roster · by role"));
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

    window.sessionStorage.clear();
    await user.click(screen.getByRole("button", { name: "Home" }));
    await user.click(screen.getByRole("button", { name: "People" }));
    await user.click(await screen.findByText("Roster · by role"));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe(`/people/${ANN}/team/roster`);
    });
    expect(router.state.location.search).not.toHaveProperty("q");
  });

  it("opens the own team when the stored team is no longer visible", async () => {
    rememberChoice(ANN, "team", "dddddddd-4444-4444-8444-444444444444");
    signedInAs(ANN);
    const user = userEvent.setup();
    const { router } = renderAt("/home");

    expect(await screen.findByTestId("lens-rail")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "People" }));
    await user.click(await screen.findByText("My team"));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe(`/people/${ANN}/team`);
    });
  });

  it("returns to the page before Roster after five search letters and one Back", async () => {
    signedInAs(ANN);
    const user = userEvent.setup();
    const { router, history } = renderAt("/home");

    expect(await screen.findByTestId("lens-rail")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "People" }));
    await user.click(await screen.findByText("Roster · by role"));
    const box = await screen.findByPlaceholderText(/Search name/);
    await user.type(box, "Dev R");
    await waitFor(() => {
      expect(router.state.location.search).toMatchObject({ q: "Dev R" });
    });

    history.back();
    await waitFor(() => {
      expect(router.state.location.pathname).not.toBe(`/people/${ANN}/team/roster`);
    });
  });

  it("keeps the Work profile role and sort after Back", async () => {
    signedInAs(ANN);
    vi.mocked(scoringClient.fetchScoreList).mockResolvedValue({
      ...scoreList(),
      roles: [
        { id: "00000000-0000-4000-8000-0000000000a1", name: "Engineer" },
        { id: "00000000-0000-4000-8000-0000000000a2", name: "Manager" },
      ],
      people: [
        {
          ...scoreList().people[0]!,
          main_role: { id: "00000000-0000-4000-8000-0000000000a1", name: "Engineer" },
        },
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
      ],
    });
    const user = userEvent.setup();
    const { router, history } = renderAt("/people/work-profiles");

    expect(await screen.findByText("Dev Report")).toBeInTheDocument();
    await user.click(screen.getByRole("tab", { name: "Engineer" }));
    await user.click(screen.getByRole("button", { name: "Person" }));
    await waitFor(() => {
      expect(router.state.location.search).toMatchObject({
        role: "00000000-0000-4000-8000-0000000000a1",
        sort: "name",
      });
    });

    await user.click(screen.getByText("Dev Report"));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe(`/people/${DEV}/work-profile`);
    });
    history.back();
    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/people/work-profiles");
      expect(router.state.location.search).toMatchObject({
        role: "00000000-0000-4000-8000-0000000000a1",
        sort: "name",
      });
    });
  });

  it("keeps the Work profile role and sort on the next visit from the menu", async () => {
    signedInAs(ANN);
    vi.mocked(scoringClient.fetchScoreList).mockResolvedValue({
      ...scoreList(),
      roles: [
        { id: "00000000-0000-4000-8000-0000000000a1", name: "Engineer" },
        { id: "00000000-0000-4000-8000-0000000000a2", name: "Manager" },
      ],
      people: [
        {
          ...scoreList().people[0]!,
          main_role: { id: "00000000-0000-4000-8000-0000000000a1", name: "Engineer" },
        },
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
      ],
    });
    const user = userEvent.setup();
    const { router } = renderAt("/people/work-profiles");

    expect(await screen.findByText("Dev Report")).toBeInTheDocument();
    await user.click(screen.getByRole("tab", { name: "Engineer" }));
    await user.click(screen.getByRole("button", { name: "Person" }));
    await waitFor(() => {
      expect(router.state.location.search).toMatchObject({
        role: "00000000-0000-4000-8000-0000000000a1",
        sort: "name",
      });
    });

    window.sessionStorage.clear();
    await user.click(screen.getByRole("button", { name: "Home" }));
    await user.click(screen.getByRole("button", { name: "People" }));
    await user.click(await screen.findByText("Work profiles"));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/people/work-profiles");
      expect(router.state.location.search).toMatchObject({
        role: "00000000-0000-4000-8000-0000000000a1",
        sort: "name",
      });
    });
  });

  it("keeps custom dates on the next visit", async () => {
    signedInAs(ANN);
    const user = userEvent.setup();
    const first = renderAt("/home?from=2026-07-01&to=2026-07-15");

    expect(await screen.findByText("1 Jul – 15 Jul")).toBeInTheDocument();
    await user.click(screen.getByText("1 Jul – 15 Jul"));
    await user.click(await screen.findByRole("button", { name: "Apply" }));
    first.unmount();

    const { router } = renderAt("/");
    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/home");
      expect(router.state.location.search).toMatchObject({
        from: "2026-07-01",
        to: "2026-07-15",
      });
    });
  });

  it("keeps Report builder metrics and grain after the menu, and a copied link shows the same choice", async () => {
    signedInAs(ANN);
    vi.mocked(metricDefinitions.listMetricDefinitions).mockResolvedValue({
      metrics: [
        {
          metric_key: "git.default_branch_commits",
          entity_type: "person",
          label: "Commits",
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
        },
      ],
    });
    const user = userEvent.setup();
    const { router } = renderAt("/reports/report-builder");

    expect(await screen.findByRole("checkbox", { name: "Commits" })).toBeInTheDocument();
    await user.click(screen.getByRole("checkbox", { name: "Commits" }));
    await user.click(screen.getByRole("button", { name: "Weekly" }));
    await waitFor(() => {
      expect(router.state.location.search).toMatchObject({
        metrics: "git.default_branch_commits",
        grain: "week",
      });
    });

    await user.click(screen.getByRole("button", { name: "Home" }));
    await user.click(screen.getByRole("button", { name: "Reports" }));
    await waitFor(() => {
      expect(router.state.location.pathname.startsWith("/reports")).toBe(true);
      expect(router.state.location.search).toMatchObject({
        metrics: "git.default_branch_commits",
        grain: "week",
      });
    });

    const copied = `${router.state.location.pathname}?metrics=git.default_branch_commits&grain=week`;
    renderAt(copied);
    expect(await screen.findByRole("checkbox", { name: "Commits" })).toBeChecked();
    expect(screen.getByRole("button", { name: "Weekly" })).toHaveAttribute("aria-pressed", "true");
  });
});
