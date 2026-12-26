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
import type { AttentionItem, PeopleListItem } from "@/api/identity-client";
import * as customClient from "@/api/custom-client";
import * as metricResults from "@/api/metric-results-client";
import * as metricDefinitions from "@/api/metric-definitions-client";
import * as personalMetrics from "@/api/personal-metrics-client";
import { ADMIN_ROLE_ID } from "@/queries/identity-me";
import { accountKey } from "@/lib/identities/account-key";
import { directionMetricKeys } from "@/lib/portal/lens-configs";
import { rememberChoice } from "@/lib/portal/portal-choices";
import { decodePathValue, encodePathValue } from "@/lib/portal/path-value";
import type { MetricResultsRequest } from "@/api/metric-results-client";

vi.mock("@/api/identity-client");
vi.mock("@/api/custom-client");
vi.mock("@/api/metric-results-client");
vi.mock("@tanstack/react-virtual", async () =>
  (await import("@/test/identity-workbench")).virtualizerMock(),
);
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
const RATES = {
  observed: 0,
  bound: 0,
  pending: 0,
  no_source_id: 0,
  no_evidence: 0,
  excluded: 0,
};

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
    manager_name: manager ? "Ann Lead" : null,
  };
}

const ANN_ROSTER = [person(ANN, "Ann Lead", null), person(DEV, "Dev Report", ANN)];

function attentionItem(index: number): AttentionItem {
  return {
    kind: "no_source_id",
    source: "github",
    source_id: "host",
    account_id: `acct-${index}`,
    email: `user${index}@example.com`,
    username: null,
    candidates: [],
  };
}

function signedInAs(personId: string, admin = false, policy: "org_chart" | "flat" = "org_chart") {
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
        ...metric.views.flatMap((view) =>
          view.view === "rollup"
            ? [
                {
                  view: "rollup" as const,
                  dimensions: view.dimensions,
                  values: [
                    {
                      dimensions: [
                        { key: "repository", value: "acme/web.api", label: "acme/web.api" },
                      ],
                      value: 4,
                      contributing_entity_count: 1,
                    },
                    {
                      dimensions: [{ key: "repository", value: "acme/docs", label: "acme/docs" }],
                      value: 2,
                      contributing_entity_count: 1,
                    },
                  ],
                },
              ]
            : [],
        ),
      ],
    })),
  }));
  vi.mocked(personalMetrics.fetchPersonalMetrics).mockResolvedValue([]);
  vi.mocked(personalMetrics.fetchPersonalValues).mockResolvedValue({ values: [] } as never);
  vi.mocked(customClient.fetchFolders).mockResolvedValue({ folders: [] } as never);
  vi.mocked(customClient.fetchDashboards).mockResolvedValue({ items: [], total: 0 } as never);
  vi.mocked(customClient.fetchPins).mockResolvedValue([]);
  vi.mocked(customClient.fetchTags).mockResolvedValue({ tags: [] } as never);
  vi.mocked(customClient.fetchOrphanedDashboards).mockResolvedValue({ items: [], total: 0 } as never);
  vi.mocked(customClient.fetchOrphanedFolders).mockResolvedValue({ items: [], total: 0 } as never);
  vi.mocked(customClient.fetchMetrics).mockResolvedValue({ items: [], total: 0 } as never);
  vi.mocked(customClient.fetchWidgets).mockResolvedValue({ items: [], total: 0 } as never);
  vi.mocked(customClient.fetchDatasetNames).mockResolvedValue({
    items: [],
    names: [],
    total: 0,
  } as never);
  vi.mocked(identityClient.listSources).mockResolvedValue(["github"]);
  vi.mocked(identityClient.searchPersons).mockResolvedValue({ items: [], next_cursor: null });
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

describe("review findings on portal page paths", () => {
  it("opens a shared identity-review link for a row past the first queue page", async () => {
    signedInAs(ANN, true);
    const items = Array.from({ length: 201 }, (_, index) => attentionItem(index + 1));
    const target = items[200]!;
    vi.mocked(identityClient.getAttention).mockImplementation(async (limit = 200) => ({
      items: items.slice(0, limit),
      rates: RATES,
      items_truncated: items.length > limit,
    }));

    renderAt(`/manage/identities/review/${encodePathValue(accountKey(target))}`);

    expect(await screen.findByRole("heading", { name: "user201@example.com" })).toBeInTheDocument();
    expect(screen.queryByText("You cannot open this page.")).not.toBeInTheDocument();
  });

  it("shows the same no-access page for a missing review key and a key past the queue cap", async () => {
    signedInAs(ANN, true);
    const items = Array.from({ length: 201 }, (_, index) => attentionItem(index + 1));
    vi.mocked(identityClient.getAttention).mockImplementation(async (limit = 200) => ({
      items: items.slice(0, limit),
      rates: RATES,
      items_truncated: items.length > limit,
    }));

    const missing = renderAt(`/manage/identities/review/${encodePathValue("github:host:gone")}`);
    const missingText = (await screen.findByText("You cannot open this page.")).textContent;
    missing.unmount();

    vi.mocked(identityClient.getAttention).mockImplementation(async (limit = 200) => ({
      items: items.slice(0, Math.min(limit, 200)),
      rates: RATES,
      items_truncated: true,
    }));
    renderAt(`/manage/identities/review/${encodePathValue(accountKey(attentionItem(1001)))}`);
    expect((await screen.findByText("You cannot open this page.")).textContent).toBe(missingText);
  });

  it.each([
    "/dashboards/metrics",
    "/dashboards/widgets",
    "/dashboards/datasets",
    "/dashboards/alerts",
  ])("gives a Home link when a member opens %s", async (path) => {
    signedInAs(ANN);
    renderAt(path);

    expect(await screen.findByText("You cannot open this page.")).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Home" })).toHaveAttribute("href", "/home");
  });

  it("keeps a slash in a splat path without pathParamsAllowedCharacters", async () => {
    signedInAs(ANN);
    const repo = "acme/web:api.v1 100%";
    const repoPath = `/explore/dev/repositories/${encodePathValue(repo)}`;
    const first = renderAt(repoPath);

    expect(await screen.findByRole("heading", { name: repo })).toBeInTheDocument();
    expect(first.router.state.location.pathname.toLowerCase()).not.toContain("%2f");
    first.unmount();

    const reloaded = renderAt(repoPath);
    expect(await screen.findByRole("heading", { name: repo })).toBeInTheDocument();
    reloaded.history.push("/explore/dev/repositories");
    await waitFor(() => {
      expect(reloaded.router.state.location.pathname).toBe("/explore/dev/repositories");
    });
    reloaded.history.back();
    await waitFor(() => {
      expect(decodePathValue(reloaded.router.state.location.pathname)).toBe(
        `/explore/dev/repositories/${repo}`,
      );
    });
    expect(await screen.findByRole("heading", { name: repo })).toBeInTheDocument();

    const returnTo = encodeURIComponent(reloaded.router.state.location.pathname);
    expect(decodeURIComponent(returnTo).toLowerCase()).not.toContain("%2f");
  });

  it("opens a repository from the ranked list with a slash left in the path", async () => {
    signedInAs(ANN);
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
        ...metric.views.flatMap((view) =>
          view.view === "rollup"
            ? [
                {
                  view: "rollup" as const,
                  dimensions: view.dimensions,
                  values: [
                    {
                      dimensions: [
                        { key: "repository", value: "acme/web.api", label: "acme/web.api" },
                      ],
                      value: 4,
                      contributing_entity_count: 1,
                    },
                    {
                      dimensions: [{ key: "repository", value: "acme/docs", label: "acme/docs" }],
                      value: 2,
                      contributing_entity_count: 1,
                    },
                  ],
                },
              ]
            : [],
        ),
        ],
      })),
    }));
    const user = userEvent.setup();
    const { router } = renderAt("/explore/dev/repositories?period=quarter");

    await user.click(await screen.findByRole("button", { name: "acme/web.api" }));
    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/explore/dev/repositories/acme/web.api");
    });
    expect(router.state.location.pathname.toLowerCase()).not.toContain("%2f");
  });

  it("ignores a stored team while the roster is pending, then never opens no-access from the menu", async () => {
    rememberChoice(ANN, "team", BOB);
    signedInAs(ANN);
    let release: (value: { items: PeopleListItem[]; next_cursor: null }) => void = () => {};
    vi.mocked(identityClient.listPeople).mockImplementation(
      () =>
        new Promise((resolve) => {
          release = resolve;
        }),
    );
    const user = userEvent.setup();
    const { router } = renderAt("/home");

    expect(await screen.findByTestId("lens-rail")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Explore" }));
    release({ items: ANN_ROSTER, next_cursor: null });
    await waitFor(() => {
      expect(router.state.location.pathname.startsWith("/explore")).toBe(true);
    });
    expect(screen.queryByText("You cannot open this page.")).not.toBeInTheDocument();
    expect(router.state.location.search).not.toMatchObject({ scope: BOB });
  });

  it("ignores a stored team when the roster fails, and the menu does not open no-access", async () => {
    rememberChoice(ANN, "team", BOB);
    signedInAs(ANN);
    vi.mocked(identityClient.listPeople).mockRejectedValue(new Error("roster down"));
    const user = userEvent.setup();
    const { router } = renderAt("/home");

    expect(await screen.findByTestId("lens-rail")).toBeInTheDocument();
    await waitFor(() => {
      expect(identityClient.listPeople).toHaveBeenCalled();
    });
    await user.click(screen.getByRole("button", { name: "People" }));
    await waitFor(() => {
      expect(router.state.location.pathname.startsWith("/people")).toBe(true);
    });
    expect(screen.queryByText("You cannot open this page.")).not.toBeInTheDocument();
    expect(router.state.location.pathname).not.toContain(BOB);
    expect(router.state.location.search).not.toMatchObject({ scope: BOB });
  });

  it("puts metric page table sort in the URL and uses the default sort when the link has none", async () => {
    signedInAs(ANN, true);
    vi.mocked(customClient.fetchMetric).mockResolvedValue({
      name: "Lines by author",
      definition: {
        dataset: "commits",
        fields: [
          { field: "author", type: "string", as_name: "author" },
          { field: "lines", type: "int", agg: "sum", as_name: "lines" },
        ],
        group_by: ["author"],
      },
    } as never);
    vi.mocked(customClient.runMetric).mockResolvedValue({
      columns: ["author", "lines"],
      rows: [
        ["grace", 80],
        ["ada", 120],
      ],
    });
    vi.mocked(customClient.fetchDependents).mockResolvedValue({ holders: [], hidden: 0 });
    const user = userEvent.setup();
    const { router } = renderAt("/dashboards/metrics/lines");

    expect(await screen.findByText("grace")).toBeInTheDocument();
    const cells = () => screen.getAllByRole("cell").map((cell) => cell.textContent);
    expect(cells().indexOf("grace")).toBeLessThan(cells().indexOf("ada"));

    await user.click(screen.getByRole("button", { name: "Order by author" }));
    await waitFor(() => {
      expect(router.state.location.search).toMatchObject({ sort: "author" });
    });
    expect(cells().indexOf("ada")).toBeLessThan(cells().indexOf("grace"));
  });

  it("puts widget page table sort in the URL and uses the default sort when the link has none", async () => {
    signedInAs(ANN, true);
    vi.mocked(customClient.fetchWidget).mockResolvedValue({
      name: "Lines table",
      widget: { type: "table", metric: "lines", columns: ["author", "lines"] },
    } as never);
    vi.mocked(customClient.fetchMetric).mockResolvedValue({
      name: "Lines by author",
      definition: {
        dataset: "commits",
        fields: [
          { field: "author", type: "string", as_name: "author" },
          { field: "lines", type: "int", agg: "sum", as_name: "lines" },
        ],
        group_by: ["author"],
      },
    } as never);
    vi.mocked(customClient.runMetric).mockResolvedValue({
      columns: ["author", "lines"],
      rows: [
        ["grace", 80],
        ["ada", 120],
      ],
    });
    vi.mocked(customClient.fetchDependents).mockResolvedValue({ holders: [], hidden: 0 });
    const user = userEvent.setup();
    const { router } = renderAt("/dashboards/widgets/lines-table");

    expect(await screen.findByText("grace")).toBeInTheDocument();
    const cells = () => screen.getAllByRole("cell").map((cell) => cell.textContent);
    expect(cells().indexOf("grace")).toBeLessThan(cells().indexOf("ada"));

    await user.click(screen.getByRole("button", { name: "Order by author" }));
    await waitFor(() => {
      expect(router.state.location.search).toMatchObject({ sort: "author" });
    });
    expect(cells().indexOf("ada")).toBeLessThan(cells().indexOf("grace"));
  });

  it("shows a load error on Work profiles when the visibility policy cannot be read", async () => {
    signedInAs(DEV, false, "flat");
    vi.mocked(identityClient.getMe).mockRejectedValue(new Error("me down"));
    vi.mocked(identityClient.listPeople).mockResolvedValue({
      items: [person(DEV, "Dev Report", null)],
      next_cursor: null,
    });

    const user = userEvent.setup();
    renderAt("/people/work-profiles");

    const retry = await screen.findByRole("button", { name: /retry/i });
    expect(screen.queryByText("You cannot open this page.")).not.toBeInTheDocument();
    await user.click(retry);
    await waitFor(() => {
      expect(vi.mocked(identityClient.getMe).mock.calls.length).toBeGreaterThan(1);
    });
  });
});
